//! Processus sous Silex.
//!
//! Une commande externe est lancée par `std::process::Command` et attendue
//! sur un fil à part (`spawn_blocking`), le moteur tokio n'ayant qu'un fil.
//! Silex n'a pas d'`exec` : il est simulé (le shell lance la commande,
//! l'attend, puis sort avec son code).
//!
//! Les groupes vivent au terminal (`std::os::silex::tty`), en espace
//! utilisateur ; le shell, meneur de la session, y attribue les places, et
//! le terminal les numéros :
//!
//! - une commande de premier plan reste dans le groupe du shell, quelles
//!   que soient ses redirections : le shell entend donc `^C` avec elle ;
//!   un enfant qui n'entend pas les signaux (sans terminal) est tué passé
//!   [`INTERRUPT_GRACE`], et un second `^C` dans ce délai tue tout enfant
//!   de premier plan, même celui qui ignore `SIGINT` exprès (un shell
//!   imbriqué), en le disant ;
//! - un travail d'arrière-plan (`&`) a un numéro du shell (`FIRST_GROUP`
//!   et suivants, donné dès sa création, avant tout processus) ; son
//!   premier processus reçoit au terminal un groupe neuf
//!   (`CommandExt::tty_new_group`), les suivants le rejoignent
//!   (`CommandExt::tty_group`), et `kill %n` comme `fg` passent par la
//!   correspondance entre les deux ; `^C` ne l'atteint pas, `fg` le met au
//!   premier plan (`tcsetpgrp`), sans la mise à mort de repli, le shell
//!   n'entendant plus `^C` (limite).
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
    match group.map(|job| (job, terminal_group(job))) {
        Some((_, Some(tty))) => {
            cmd.tty_group(tty);
        }
        Some((_, None)) => {
            cmd.tty_new_group();
        }
        None => {}
    }
    let mut child = match cmd.spawn() {
        // Le groupe du travail n'a plus de processus au terminal (`(a; b) &`
        // : `a` a fini avant que `b` parte) : le terminal l'a oublié, un
        // groupe neuf le remplace.
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied && group.is_some_and(|job| terminal_group(job).is_some()) => {
            // Au premier plan, le travail y reste avec son nouveau groupe.
            if let Some(job) = group
                && std::os::silex::tty::foreground().ok().flatten() == terminal_group(job)
            {
                let _ = job_to_foreground_later(job);
            }
            cmd.tty_new_group();
            cmd.spawn()?
        }
        spawned => spawned?,
    };
    let pid = ProcessId::try_from(child.id()).ok();
    // Le groupe que le terminal a donné au premier processus du travail.
    if let (Some(job), Some(tty)) = (group, child.tty_group()) {
        remember(job, tty);
    }
    // Un enfant sans terminal n'entend pas les signaux : seul `kill` l'atteint.
    let hears = child.tty_group().is_some();
    if let (Some(pid), Ok(signaller)) = (pid, child.signaller()) {
        let tracked = Tracked {
            pid,
            group,
            hears,
            signaller,
        };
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
        // Tué (`kill`, second `^C`, repli) : pas de code sous Silex ; le
        // shell rend 137, comme un `SIGKILL` ailleurs.
        if status.code().is_none() {
            return Ok(ExecutionResult::new(128 + 9));
        }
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
    /// Son travail (numéro du shell) ; `None` : le groupe du shell.
    group: Option<ProcessId>,
    /// Inscrit au terminal : il entend les signaux (le fil de veille de sa
    /// std).
    hears: bool,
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

/// Les numéros de travail du shell : au-dessus des identifiants de
/// processus que le noyau donne aujourd'hui, sous `i32::MAX`. Les groupes
/// que le terminal attribue sont des numéros à part, montés de 1 : ils ne
/// rejoignent ceux-ci qu'après un milliard de groupes (limite connue).
pub(crate) const FIRST_GROUP: ProcessId = 0x4000_0000;
static NEXT_GROUP: AtomicI32 = AtomicI32::new(FIRST_GROUP);

/// Un travail vivant du shell.
struct Job {
    /// Son numéro (`FIRST_GROUP` et suivants).
    number: ProcessId,
    /// Le groupe du terminal, une fois son premier processus lancé.
    tty: Option<u32>,
    /// Mis au premier plan (`fg`) avant d'avoir un groupe : son premier
    /// processus le prendra.
    wants_foreground: bool,
}

fn jobs() -> std::sync::MutexGuard<'static, Vec<Job>> {
    static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Un numéro neuf, pour un travail d'arrière-plan.
pub(crate) fn new_group() -> ProcessId {
    let number = NEXT_GROUP.fetch_add(1, Ordering::Relaxed);
    jobs().push(Job {
        number,
        tty: None,
        wants_foreground: false,
    });
    number
}

/// `job` est un travail vivant du shell.
pub(crate) fn is_live_job(job: ProcessId) -> bool {
    jobs().iter().any(|j| j.number == job)
}

/// Le groupe du terminal du travail `job`, si un processus l'a déjà reçu.
pub(crate) fn terminal_group(job: ProcessId) -> Option<u32> {
    jobs().iter().find(|j| j.number == job).and_then(|j| j.tty)
}

/// Met le travail `job` au premier plan : son groupe s'il en a un, sinon
/// celui que son premier processus recevra (`fg` tapé avant qu'il parte).
pub(crate) fn job_to_foreground(job: ProcessId) -> std::io::Result<()> {
    let group = {
        let mut jobs = jobs();
        let Some(entry) = jobs.iter_mut().find(|j| j.number == job) else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "pas de tel travail"));
        };
        entry.wants_foreground = entry.tty.is_none();
        let tty = entry.tty;
        drop(jobs);
        tty
    };
    match group {
        Some(group) => std::os::silex::tty::set_foreground(group),
        None => Ok(()),
    }
}

/// Le prochain groupe du travail `job` prendra le premier plan.
fn job_to_foreground_later(job: ProcessId) -> bool {
    jobs().iter_mut().find(|j| j.number == job).map(|j| j.wants_foreground = true).is_some()
}

/// Le premier plan revient au shell : aucun travail ne l'attend plus.
pub(crate) fn no_job_wants_foreground() {
    for job in jobs().iter_mut() {
        job.wants_foreground = false;
    }
}

fn remember(job: ProcessId, tty: u32) {
    let wanted = {
        let mut jobs = jobs();
        let Some(entry) = jobs.iter_mut().find(|j| j.number == job) else {
            return;
        };
        entry.tty = Some(tty);
        let wanted = std::mem::take(&mut entry.wants_foreground);
        drop(jobs);
        wanted
    };
    if wanted {
        let _ = std::os::silex::tty::set_foreground(tty);
    }
}

/// Le travail `job` a fini : ni signal en attente, ni correspondance.
fn finish_job(job: ProcessId) {
    jobs().retain(|j| j.number != job);
    pending().retain(|(g, _)| *g != job);
}

tokio::task_local! {
    /// Le groupe du travail d'arrière-plan qui lance la commande.
    static JOB_GROUP: ProcessId;
}

/// `job`, dont les commandes sont lancées dans le groupe `group` ; le
/// travail fini, son numéro n'est plus valable.
pub(crate) async fn in_job_group<F: Future>(group: ProcessId, job: F) -> F::Output {
    let output = JOB_GROUP.scope(group, job).await;
    finish_job(group);
    output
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
        // Au premier plan : avec le shell, qui entend ^C (voir le module),
        // que l'entrée soit le terminal ou non (`cmd < fichier` demande
        // un groupe sans le premier plan : il reste avec le shell).
        ProcessGroup::New { .. } | ProcessGroup::Inherit | ProcessGroup::NewSession => None,
        ProcessGroup::Join(pgid) if is_live_job(pgid) => Some(pgid),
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

/// Le dernier `^C` tapé et les enfants de premier plan qu'il visait, pour
/// reconnaître le second : même délai, mêmes enfants (un `^C` sur une
/// commande suivante, même tapé vite, est un premier).
fn last_interrupt() -> std::sync::MutexGuard<'static, Option<(std::time::Instant, Vec<ProcessId>)>> {
    static LAST: Mutex<Option<(std::time::Instant, Vec<ProcessId>)>> = Mutex::new(None);
    LAST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `^C` tapé : les enfants de premier plan (ceux du groupe du shell) qui
/// entendent les signaux ont reçu `SIGINT` avec lui, et en font ce qu'ils
/// veulent (l'ignorer est leur droit) ; ceux qui ne l'entendent pas sont
/// tués passé [`INTERRUPT_GRACE`]. Un second `^C` dans ce délai tue tout
/// enfant de premier plan, en le disant. Appelée sur le fil des actions de
/// la std pour un `SIGINT` reçu : le `^C` du terminal, ou celui d'un
/// parent (que la std ne distingue pas) ; pas pour `kill -INT $$`.
pub(crate) fn interrupt_foreground() {
    let now = std::time::Instant::now();
    let foreground: Vec<(ProcessId, bool)> = children()
        .iter()
        .filter(|c| c.group.is_none())
        .map(|c| (c.pid, c.hears))
        .collect();
    if foreground.is_empty() {
        *last_interrupt() = None;
        return;
    }
    let second = {
        let mut last = last_interrupt();
        let second = last.as_ref().is_some_and(|(t, pids)| {
            now.duration_since(*t) < INTERRUPT_GRACE && foreground.iter().any(|(pid, _)| pids.contains(pid))
        });
        *last = if second {
            None
        } else {
            Some((now, foreground.iter().map(|(pid, _)| *pid).collect()))
        };
        second
    };
    if second {
        let _ = writeln!(
            std::io::stderr(),
            "brush: second ^C, the foreground command is killed"
        );
        for (pid, _) in foreground {
            let _ = signal_child(pid, None);
        }
        return;
    }
    let deaf: Vec<ProcessId> = foreground.into_iter().filter(|(_, hears)| !hears).map(|(pid, _)| pid).collect();
    if deaf.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("interruption".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            std::thread::sleep(INTERRUPT_GRACE);
            for pid in deaf {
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
