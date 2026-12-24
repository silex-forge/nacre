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
//! - le groupe du shell n'a que lui (le terminal y veille). Un pipeline
//!   de plus haut niveau, hors de tout travail, ouvre un **premier plan**
//!   ([`in_foreground`]) que ses étages, ses pipelines imbriqués et leurs
//!   tâches partagent ([`Context`], porté par `sys::tasks::spawn`) : la
//!   première commande externe y reçoit un groupe neuf, mis au premier
//!   plan avant qu'elle démarre (`CommandExt::tty_foreground`), les
//!   suivantes le rejoignent tant qu'un de ses membres vit ; quand le
//!   dernier finit, le shell reprend le premier plan (il peut lire : `while
//!   read l; do cmd; done`), et une commande suivante ouvre un groupe neuf ;
//!   à la fin du pipeline, sur tout chemin (garde), le shell reprend le
//!   premier plan et le terminal rend les places de ses groupes
//!   (`tty::end_job`). `^C` va à ce groupe seul, qui en décide (un shell
//!   imbriqué l'ignore, comme sous POSIX). Un enfant qui n'entend pas les
//!   signaux (sans terminal) laisse le shell au premier plan : il est tué
//!   passé [`INTERRUPT_GRACE`] après `^C` ;
//! - un travail d'arrière-plan (`&`) a un numéro du shell (`FIRST_GROUP`
//!   et suivants, donné dès sa création, avant tout processus) ; son
//!   premier processus reçoit au terminal un groupe neuf
//!   (`CommandExt::tty_new_group`), les suivants le rejoignent, et
//!   `kill %n` comme `fg` passent par la correspondance entre les deux ;
//!   `fg` avant le premier processus met celui-ci au premier plan avant
//!   qu'il démarre ; le travail fini, ses places sont rendues
//!   (`tty::end_job`) ;
//! - un groupe de travail que le terminal a oublié (tous ses membres
//!   partis) est remplacé par un neuf (`CommandExt::tty_group_or_new`), et
//!   la correspondance suit ; un travail ne prend ni ne rend jamais le
//!   premier plan, sauf par `fg` ;
//! - un shell qui ne mène pas la session (lancé par un autre programme)
//!   laisse ses enfants dans son groupe, comme sous POSIX.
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
use std::sync::{Arc, Mutex, PoisonError};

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
    let placement = placement_for(command.process_group);
    let mut cmd = compose_std_command(command)?;
    match &placement {
        Placement::Shell => {}
        Placement::Front(front) => {
            // Le groupe vivant du premier plan, ou un neuf ; dans les deux
            // cas au premier plan avant de démarrer (rejoindre le groupe qui
            // l'a déjà ne change rien, un groupe oublié entre-temps est
            // remplacé et doit le prendre).
            match front.reserve() {
                Some(group) => cmd.tty_group_or_new(group),
                None => cmd.tty_new_group(),
            };
            cmd.tty_foreground();
        }
        Placement::Job(job) => {
            let tty = terminal_group(*job);
            match tty {
                Some(group) => cmd.tty_group_or_new(group),
                None => cmd.tty_new_group(),
            };
            // `fg` tapé avant le premier processus, ou un groupe remplacé
            // alors qu'il était au premier plan.
            let front = takes_foreground(*job)
                || (tty.is_some() && std::os::silex::tty::foreground().ok().flatten() == tty);
            if front {
                cmd.tty_foreground();
            }
        }
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            if let Placement::Front(front) = &placement {
                front.left();
            }
            return Err(err);
        }
    };
    let pid = ProcessId::try_from(child.id()).ok();
    let tty = child.tty_group();
    match &placement {
        // Le groupe que le terminal a donné au travail (le premier, ou un
        // remplaçant).
        Placement::Job(job) => {
            if let Some(tty) = tty {
                remember(*job, tty);
            }
        }
        Placement::Front(front) => front.joined(tty),
        Placement::Shell => {}
    }
    let group = match &placement {
        Placement::Job(job) => Some(*job),
        _ => None,
    };
    // Un enfant sans terminal n'entend pas les signaux : seul `kill` l'atteint.
    let hears = tty.is_some();
    if let (Some(pid), Ok(signaller)) = (pid, child.signaller()) {
        let tracked = Tracked {
            pid,
            group,
            hears,
            signaller,
        };
        // Suivi et signaux en attente sous le même verrou : un `kill %n`
        // venu entre les deux trouve l'enfant, ou le laisse en attente
        // pour lui (`cmd & kill %1`).
        let mut children = children();
        if let Some(group) = group {
            for number in take_pending(group) {
                let _ = deliver(&tracked, number);
            }
        }
        children.push(tracked);
    }
    // Le pgid que brush voit : le numéro du travail, ou le groupe au
    // terminal d'une commande de premier plan (les étapes suivantes
    // rejoignent de toute façon le premier plan partagé).
    let pgid = match &placement {
        Placement::Job(job) => Some(*job),
        Placement::Front(_) => tty.and_then(|g| ProcessId::try_from(g).ok()),
        Placement::Shell => None,
    };
    let front = match placement {
        Placement::Front(front) => Some(front),
        _ => None,
    };

    let exited = async move {
        let status = tokio::task::spawn_blocking(move || child.wait())
            .await
            .map_err(std::io::Error::other);
        if let Some(pid) = pid {
            forget(pid);
        }
        // Le dernier membre vivant du premier plan : le shell le reprend.
        if let Some(front) = front {
            front.left();
        }
        let status = status??;
        // Tué (`kill`, repli après `^C`) : pas de code sous Silex ; le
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
    Ok(ChildProcess::from_future(exited).native_child(pid, pgid))
}

/// Un enfant du shell, suivi jusqu'à sa fin.
struct Tracked {
    pid: ProcessId,
    /// Son travail (numéro du shell) ; `None` : au premier plan.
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
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "pas de tel travail",
            ));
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

/// Le prochain processus du travail `job` prend le premier plan avant de
/// démarrer (`fg` tapé avant lui) : une fois.
fn takes_foreground(job: ProcessId) -> bool {
    jobs()
        .iter_mut()
        .find(|j| j.number == job)
        .is_some_and(|j| std::mem::take(&mut j.wants_foreground))
}

/// Le premier plan revient au shell : aucun travail ne l'attend plus.
pub(crate) fn no_job_wants_foreground() {
    for job in jobs().iter_mut() {
        job.wants_foreground = false;
    }
}

fn remember(job: ProcessId, tty: u32) {
    if let Some(entry) = jobs().iter_mut().find(|j| j.number == job) {
        entry.tty = Some(tty);
    }
}

/// Le travail `job` a fini : ni signal en attente, ni correspondance, et
/// ce qui en restait au terminal (des processus partis sans être attendus,
/// ce qu'ils avaient inscrit) rend ses places.
fn finish_job(job: ProcessId) {
    let tty = {
        let mut jobs = jobs();
        let tty = jobs.iter().find(|j| j.number == job).and_then(|j| j.tty);
        jobs.retain(|j| j.number != job);
        tty
    };
    pending().retain(|(g, _)| *g != job);
    if let Some(tty) = tty {
        let _ = std::os::silex::tty::end_job(tty);
    }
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

/// Où une commande va au terminal.
enum Placement {
    /// Dans le groupe du shell (un shell qui ne mène pas la session).
    Shell,
    /// Au premier plan partagé du pipeline en cours.
    Front(Arc<Foreground>),
    /// Dans un travail d'arrière-plan (son numéro).
    Job(ProcessId),
}

fn placement_for(group: ProcessGroup) -> Placement {
    if let Ok(job) = JOB_GROUP.try_with(|g| *g) {
        return Placement::Job(job);
    }
    // Une étape d'un travail lancée hors de sa tâche : son numéro le dit.
    if let ProcessGroup::Join(pgid) = group
        && is_live_job(pgid)
    {
        return Placement::Job(pgid);
    }
    if !std::os::silex::tty::is_leader() {
        return Placement::Shell;
    }
    // Hors de tout pipeline de plus haut niveau (une commande lancée par un
    // autre chemin) : un premier plan à elle seule, rendu à sa fin.
    Placement::Front(FOREGROUND.try_with(Arc::clone).unwrap_or_default())
}

/// Le premier plan d'un pipeline de plus haut niveau du shell meneur,
/// partagé par ses étages, ses pipelines imbriqués et leurs tâches.
#[derive(Default)]
pub(crate) struct Foreground {
    state: Mutex<ForegroundState>,
}

#[derive(Default)]
struct ForegroundState {
    /// Le groupe au terminal de ses commandes vivantes.
    group: Option<u32>,
    /// Ses commandes vivantes, et celles en train de partir.
    live: usize,
    /// Tous les groupes qu'il a eus, rendus à sa fin.
    given: Vec<u32>,
}

impl Foreground {
    fn state(&self) -> std::sync::MutexGuard<'_, ForegroundState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Une commande part : le groupe à rejoindre, s'il en reste un vivant.
    fn reserve(&self) -> Option<u32> {
        let mut state = self.state();
        state.live += 1;
        state.group
    }

    /// Elle est partie, dans le groupe `tty`.
    fn joined(&self, tty: Option<u32>) {
        let mut state = self.state();
        if let Some(tty) = tty {
            state.group = Some(tty);
            if !state.given.contains(&tty) {
                state.given.push(tty);
            }
        }
    }

    /// Une commande a fini (ou n'a pas pu partir) : la dernière rend le
    /// premier plan au shell, qui peut alors lire, et le terminal rend les
    /// places de ce qu'elle laisse (ce qu'elle a inscrit, parti sans être
    /// attendu).
    fn left(&self) {
        let mut state = self.state();
        state.live = state.live.saturating_sub(1);
        if state.live == 0 {
            state.group = None;
            let given = std::mem::take(&mut state.given);
            drop(state);
            take_foreground_back();
            for group in given {
                let _ = std::os::silex::tty::end_job(group);
            }
        }
    }

    /// Une commande du premier plan vit encore.
    fn busy(&self) -> bool {
        self.state().live > 0
    }
}

/// Le shell reprend le premier plan, s'il a un terminal et le mène.
fn take_foreground_back() {
    use std::os::silex::tty;
    if tty::is_leader()
        && let Ok(group) = tty::group()
    {
        let _ = tty::set_foreground(group);
    }
}

tokio::task_local! {
    /// Le premier plan du pipeline de plus haut niveau en cours.
    static FOREGROUND: Arc<Foreground>;
}

/// Rend le premier plan au shell et les places au terminal à la fin d'un
/// pipeline, sur tout chemin (erreur, panique, abandon du futur).
struct ForegroundGuard(Arc<Foreground>);

impl Drop for ForegroundGuard {
    fn drop(&mut self) {
        take_foreground_back();
        no_job_wants_foreground();
        let given = std::mem::take(&mut self.0.state().given);
        for group in given {
            let _ = std::os::silex::tty::end_job(group);
        }
    }
}

/// Exécute `pipeline` : au plus haut niveau du shell meneur, hors de tout
/// travail et de tout autre premier plan, il ouvre le premier plan que ses
/// commandes partagent ; ailleurs, il partage celui qui est ouvert (ou
/// celui du travail).
pub(crate) async fn in_foreground<F: Future>(pipeline: F) -> F::Output {
    let top = JOB_GROUP.try_with(|_| ()).is_err()
        && FOREGROUND.try_with(|_| ()).is_err()
        && std::os::silex::tty::is_leader();
    if !top {
        return pipeline.await;
    }
    let front = Arc::new(Foreground::default());
    let _guard = ForegroundGuard(Arc::clone(&front));
    FOREGROUND.scope(front, pipeline).await
}

/// Une commande du premier plan ouvert vit encore : le shell ne le reprend
/// pas (l'échec d'une étape suivante, `fg` imbriqué…).
pub(crate) fn foreground_busy() -> bool {
    FOREGROUND.try_with(|f| f.busy()).unwrap_or(false)
}

/// Ce qu'une tâche du shell hérite de celle qui la lance : son travail et
/// son premier plan.
pub(crate) struct Context {
    job: Option<ProcessId>,
    front: Option<Arc<Foreground>>,
}

/// Le contexte de la tâche en cours.
pub(crate) fn context() -> Context {
    Context {
        job: JOB_GROUP.try_with(|g| *g).ok(),
        front: FOREGROUND.try_with(Arc::clone).ok(),
    }
}

/// `future` dans le contexte `context`.
pub(crate) async fn within<F: Future>(context: Context, future: F) -> F::Output {
    match (context.job, context.front) {
        (Some(job), Some(front)) => JOB_GROUP.scope(job, FOREGROUND.scope(front, future)).await,
        (Some(job), None) => JOB_GROUP.scope(job, future).await,
        (None, Some(front)) => FOREGROUND.scope(front, future).await,
        (None, None) => future.await,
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
    children()
        .iter()
        .find(|c| c.pid == pid)
        .is_some_and(|c| deliver(c, number))
}

/// Les signaux levés sur un travail qui n'a pas encore lancé de processus.
fn pending() -> std::sync::MutexGuard<'static, Vec<(ProcessId, Option<u32>)>> {
    static PENDING: Mutex<Vec<(ProcessId, Option<u32>)>> = Mutex::new(Vec::new());
    PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Les signaux en attente pour le groupe `group`, retirés.
fn take_pending(group: ProcessId) -> Vec<Option<u32>> {
    let mut pending = pending();
    let taken = pending
        .iter()
        .filter(|(g, _)| *g == group)
        .map(|(_, n)| *n)
        .collect();
    pending.retain(|(g, _)| *g != group);
    taken
}

/// Lève le signal `number` (`None` : tue) chez les enfants du groupe `pgid`
/// ; un travail du shell qui n'en a pas encore les recevra en partant
/// (`job` : le groupe est celui d'un travail).
pub(crate) fn signal_group(pgid: ProcessId, number: Option<u32>, job: bool) -> bool {
    // Sous le verrou des enfants jusqu'à la mise en attente : un
    // lancement du travail voit l'enfant suivi ou le signal en attente.
    let children = children();
    let mut any = false;
    for child in children.iter().filter(|c| c.group == Some(pgid)) {
        any |= deliver(child, number);
    }
    if !any && job {
        pending().push((pgid, number));
        drop(children);
        return true;
    }
    drop(children);
    any
}

/// Lève `signal` chez tous les enfants suivis.
pub(crate) fn signal_all(signal: Signal) {
    for child in children().iter() {
        let _ = child.signaller.signal(signal as u32);
    }
}

/// `^C` reçu par le shell : il n'est au premier plan que si ses enfants
/// de premier plan n'entendent pas les signaux (sans terminal, ils n'ont
/// pas pris le premier plan) ; ceux qui vivent encore passé
/// [`INTERRUPT_GRACE`] sont tués. Appelée sur le fil des actions de la std
/// pour un `SIGINT` reçu (le `^C` du terminal, ou celui d'un parent, que la
/// std ne distingue pas) ; pas pour `kill -INT $$`.
pub(crate) fn interrupt_foreground() {
    let deaf: Vec<ProcessId> = children()
        .iter()
        .filter(|c| c.group.is_none() && !c.hears)
        .map(|c| c.pid)
        .collect();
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
