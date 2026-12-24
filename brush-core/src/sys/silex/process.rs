//! Processus sous Silex.
//!
//! Une commande externe est lancée par `std::process::Command` et attendue
//! sur un fil à part (`spawn_blocking`), le moteur tokio n'ayant qu'un fil.
//! Silex n'a pas d'`exec` : il est simulé (le shell lance la commande,
//! l'attend, puis sort avec son code).
//!
//! Les groupes vivent au terminal (`std::os::silex::tty`), en espace
//! utilisateur ; le shell, premier inscrit, le mène :
//!
//! - une commande de premier plan reste dans le groupe du shell, qui entend
//!   donc `^C` avec elle et peut la tuer passé [`INTERRUPT_GRACE`] ;
//! - un travail d'arrière-plan (`&`) reçoit un groupe neuf, que `^C`
//!   n'atteint pas, et `kill %n` si ; `fg` le met au premier plan (`tcsetpgrp`), sans la mise
//!   à mort de repli, le shell n'entendant plus `^C` (limite) ;
//! - un groupe à rejoindre (les étapes d'un même travail) est donné tel
//!   quel.
//!
//! De chaque enfant, le shell garde de quoi le signaler et le tuer
//! (`ChildExt::signaller`), jusqu'à sa fin.
//!
//! Les tuyaux du shell vivent en mémoire, dans son processus : en donner un
//! bout à une commande externe attend les tuyaux du noyau.

#![allow(
    clippy::incompatible_msrv,
    reason = "API de Silex, dans la std de Pyrite (1.96) seulement"
)]

use std::io::Write as _;
use std::os::silex::process::{ChildExt as _, CommandExt as _, Signaller};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Mutex, PoisonError};

use super::signal::{INTERRUPT_GRACE, Signal};

use crate::{
    ExecutionResult, ShellFd,
    openfiles::{OpenFile, OpenFiles},
    processes::{ChildProcess, LaunchRequest, ProcessGroup},
};

pub(crate) type ProcessId = i32;

/// Ce que rend une commande externe à qui l'on donne un tuyau du shell.
pub(crate) const PIPES_AWAIT_KERNEL: &str = "tuyaux : attend le noyau";

/// Rend l'identifiant du processus courant.
#[must_use]
pub fn id() -> u32 {
    std::process::id()
}

/// Lance une commande externe.
///
/// # Arguments
///
/// * `command` - La commande à lancer.
pub(crate) fn spawn(command: LaunchRequest) -> std::io::Result<ChildProcess> {
    // `kill_on_drop` (faux pour un shell ordinaire) n'est pas tenu : la
    // commande survit au shell qui l'abandonne.
    let group = group_for(command.process_group);
    let mut cmd = compose_std_command(command)?;
    if let Some(group) = group {
        cmd.tty_group(group.unsigned_abs());
    }
    let mut child = cmd.spawn()?;
    let pid = ProcessId::try_from(child.id()).ok();
    // Sans terminal, rien à signaler : l'enfant n'est pas suivi.
    if let (Some(pid), Ok(signaller)) = (pid, child.signaller()) {
        let tracked = Tracked { pid, group, signaller };
        // Un signal levé sur son travail avant qu'il ne parte (`cmd & kill %1`).
        if let Some(group) = group {
            for number in take_pending(group) {
                let _ = deliver(&tracked, number);
            }
        }
        children().push(tracked);
    }

    let exited = async move {
        let status = tokio::task::spawn_blocking(move || child.wait())
            .await
            .map_err(std::io::Error::other);
        if let Some(pid) = pid {
            forget(pid);
        }
        let status = status??;
        Ok(ExecutionResult::from(std::process::Output {
            status,
            stdout: vec![],
            stderr: vec![],
        }))
    };
    Ok(ChildProcess::from_future(exited).native_child(pid, group))
}

/// Un enfant du shell, suivi jusqu'à sa fin.
struct Tracked {
    pid: ProcessId,
    /// Son groupe au terminal ; `None` : celui du shell.
    group: Option<ProcessId>,
    signaller: Signaller,
}

/// Les enfants suivis.
fn children() -> std::sync::MutexGuard<'static, Vec<Tracked>> {
    static CHILDREN: Mutex<Vec<Tracked>> = Mutex::new(Vec::new());
    CHILDREN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// L'enfant `pid` a fini : il n'est plus suivi.
fn forget(pid: ProcessId) {
    children().retain(|c| c.pid != pid);
}

/// Les groupes neufs : au-dessus des identifiants de processus que le
/// noyau donne aujourd'hui, sous `i32::MAX`.
pub(crate) const FIRST_GROUP: ProcessId = 0x4000_0000;
static NEXT_GROUP: AtomicI32 = AtomicI32::new(FIRST_GROUP);

/// Un groupe neuf, pour un travail d'arrière-plan.
pub(crate) fn new_group() -> ProcessId {
    NEXT_GROUP.fetch_add(1, Ordering::Relaxed)
}

tokio::task_local! {
    /// Le groupe du travail d'arrière-plan qui lance la commande.
    static JOB_GROUP: ProcessId;
}

/// `job`, dont les commandes sont lancées dans le groupe `group`.
pub(crate) fn in_job_group<F: Future>(group: ProcessId, job: F) -> impl Future<Output = F::Output> {
    JOB_GROUP.scope(group, job)
}

/// La commande en cours vient d'un travail d'arrière-plan.
pub(crate) fn in_background_job() -> bool {
    JOB_GROUP.try_with(|_| ()).is_ok()
}

/// Le groupe au terminal d'une commande ; `None` : celui du shell.
fn group_for(group: ProcessGroup) -> Option<ProcessId> {
    let job = JOB_GROUP.try_with(|g| *g).ok();
    match group {
        // Dans un travail d'arrière-plan : son groupe, toujours.
        _ if job.is_some() => job,
        // Au premier plan : avec le shell, qui entend ^C (voir le module).
        ProcessGroup::New { take_foreground: true } | ProcessGroup::Inherit | ProcessGroup::NewSession => None,
        ProcessGroup::New { take_foreground: false } => Some(new_group()),
        ProcessGroup::Join(pgid) if pgid > 0 => Some(pgid),
        ProcessGroup::Join(_) => None,
        _ => None,
    }
}

/// `pid` est ce processus.
pub(crate) fn is_own(pid: ProcessId) -> bool {
    u32::try_from(pid).is_ok_and(|pid| pid == id())
}

/// `pid` est un enfant suivi.
pub(crate) fn is_tracked(pid: ProcessId) -> bool {
    children().iter().any(|c| c.pid == pid)
}

/// Le groupe `pgid` a un enfant suivi.
pub(crate) fn group_has_children(pgid: ProcessId) -> bool {
    children().iter().any(|c| c.group == Some(pgid))
}

/// Lève le signal `number` (`None` : tue) chez `child`.
fn deliver(child: &Tracked, number: Option<u32>) -> bool {
    match number {
        Some(number) => child.signaller.signal(number).is_ok(),
        None => child.signaller.kill().is_ok(),
    }
}

/// Lève le signal `number` (`None` : tue) chez l'enfant `pid`.
pub(crate) fn signal_child(pid: ProcessId, number: Option<u32>) -> bool {
    children().iter().find(|c| c.pid == pid).is_some_and(|c| deliver(c, number))
}

/// Les signaux levés sur un travail qui n'a pas encore lancé de processus.
fn pending() -> std::sync::MutexGuard<'static, Vec<(ProcessId, Option<u32>)>> {
    static PENDING: Mutex<Vec<(ProcessId, Option<u32>)>> = Mutex::new(Vec::new());
    PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Les signaux en attente pour le groupe `group`, retirés.
fn take_pending(group: ProcessId) -> Vec<Option<u32>> {
    let mut pending = pending();
    let taken = pending.iter().filter(|(g, _)| *g == group).map(|(_, n)| *n).collect();
    pending.retain(|(g, _)| *g != group);
    taken
}

/// Lève le signal `number` (`None` : tue) chez les enfants du groupe `pgid`
/// ; un travail du shell qui n'en a pas encore les recevra en partant
/// (`job` : le groupe est celui d'un travail).
pub(crate) fn signal_group(pgid: ProcessId, number: Option<u32>, job: bool) -> bool {
    let mut any = false;
    for child in children().iter().filter(|c| c.group == Some(pgid)) {
        any |= deliver(child, number);
    }
    if !any && job {
        pending().push((pgid, number));
        return true;
    }
    any
}

/// Lève `signal` chez tous les enfants suivis.
pub(crate) fn signal_all(signal: Signal) {
    for child in children().iter() {
        let _ = child.signaller.signal(signal as u32);
    }
}

/// `^C` : les enfants de premier plan (ceux du groupe du shell) ont reçu
/// `SIGINT` avec lui ; ceux qui vivent encore passé [`INTERRUPT_GRACE`] sont
/// tués. Appelée sur le fil de veille de la std.
pub(crate) fn interrupt_foreground() {
    let pids: Vec<ProcessId> = children().iter().filter(|c| c.group.is_none()).map(|c| c.pid).collect();
    if pids.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("interruption".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            std::thread::sleep(INTERRUPT_GRACE);
            for pid in pids {
                let _ = signal_child(pid, None);
            }
        });
}

/// Remplace le shell par la commande, simulé : la lance, l'attend et sort avec
/// son code. Ne rend la main qu'en cas d'échec du lancement, avec la raison.
///
/// # Arguments
///
/// * `command` - La commande qui remplace le shell.
pub(crate) fn exec(command: LaunchRequest) -> std::io::Error {
    match compose_std_command(command).and_then(|mut command| command.status()) {
        Ok(status) => {
            // `exit` ne vide pas les tampons : ce que le shell a écrit avant
            // doit sortir.
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            std::process::exit(status.code().unwrap_or(1))
        }
        Err(err) => err,
    }
}

/// Compose la commande de `std::process` qui lance le processus.
fn compose_std_command(command: LaunchRequest) -> std::io::Result<Command> {
    let mut cmd = Command::new(command.program);
    // Le premier argument (`exec -a`) : Pyrite 0027.
    std::os::silex::process::CommandExt::arg0(&mut cmd, command.argv0);
    cmd.args(command.args);
    cmd.current_dir(command.working_dir);
    cmd.env_clear();
    cmd.envs(command.env);

    let mut open_files = command.open_files;
    cmd.stdin(take_stdio(&mut open_files, OpenFiles::STDIN_FD)?);
    cmd.stdout(take_stdio(&mut open_files, OpenFiles::STDOUT_FD)?);
    cmd.stderr(take_stdio(&mut open_files, OpenFiles::STDERR_FD)?);

    // Un processus Silex n'a que ses trois flux standard.
    if let Some((fd, _)) = open_files.iter_fds().next() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("descripteur {fd} : un processus Silex n'a que 0, 1 et 2"),
        ));
    }

    Ok(cmd)
}

/// Sort de `open_files` le fichier du flux standard `fd`, pour que le
/// processus l'ait comme ce flux : rien s'il est fermé.
fn take_stdio(open_files: &mut OpenFiles, fd: ShellFd) -> std::io::Result<Stdio> {
    match open_files.remove_fd(fd) {
        Some(file) => stdio_for(file),
        None => Ok(Stdio::null()),
    }
}

/// Rend le flux standard qu'aura un processus pour `file`.
fn stdio_for(file: OpenFile) -> std::io::Result<Stdio> {
    match file {
        // Comme sur les autres plateformes : l'entrée du shell est héritée, ses
        // sorties vont au flux du processus qui les reçoit (`>&2`).
        OpenFile::Stdin(_) => Ok(Stdio::inherit()),
        OpenFile::Stdout(s) => Ok(s.into()),
        OpenFile::Stderr(s) => Ok(s.into()),
        OpenFile::File(f) => Ok(f.try_clone()?.into()),
        // `/dev/null`, émulé par le shell : le flux nul de Silex.
        OpenFile::Stream(s) if s.is_null() => Ok(Stdio::null()),
        // Les tuyaux et flux du shell sont en mémoire : rien à donner au
        // processus avant les tuyaux du noyau.
        OpenFile::PipeReader(_) | OpenFile::PipeWriter(_) | OpenFile::Stream(_) => Err(
            std::io::Error::new(std::io::ErrorKind::Unsupported, PIPES_AWAIT_KERNEL),
        ),
    }
}
