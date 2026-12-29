//! Processus sous Silex.
//!
//! Une commande externe est lancée par `std::process::Command` et attendue
//! sur un fil à part, le moteur tokio n'ayant qu'un fil.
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
//!   à la fin du pipeline, sur erreur comme sur abandon (garde ; une
//!   panique, `panic = "abort"`, tue le shell, et le terminal raccroche
//!   la session), le shell reprend le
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
use tokio::sync::Notify;

use super::front::{Departure, Foreground, Launch};
use super::signal::{INTERRUPT_GRACE, Mark, Signal};

use crate::{
    ExecutionResult, ShellFd,
    openfiles::{OpenFile, OpenFiles},
    processes::{ChildProcess, LaunchRequest, ProcessGroup},
};

pub(crate) type ProcessId = i32;

/// Ce que rend une commande externe à qui l'on donne un flux que le shell
/// ne tient qu'en mémoire.
pub(crate) const MEMORY_STREAM: &str = "this stream of the shell cannot be given to a program";

/// Vrai si `program` est ce shell (par son nom dans l'image de démarrage).
fn is_shell(program: &std::path::Path) -> bool {
    super::users::get_current_user_default_shell()
        .is_some_and(|shell| program.file_name() == shell.file_name())
}

/// La pile du fil qui attend la fin d'un enfant.
const WAIT_STACK: usize = 64 << 10;

/// Ce qu'il faut au moins à un shell pour répondre (mesuré : 13 Mio, dont le
/// fil de 2 Mio où il tourne).
const SHELL_QUOTA: u64 = 13 << 20;

/// La variable qui dit le quota de mémoire des enfants, en octets.
const CHILD_QUOTA: &str = "SILEX_CHILD_QUOTA";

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
    let (mut cmd, placement, mut departure) = place(command)?;
    let mut child = cmd.spawn()?;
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
        Placement::Front(front, launch) if *launch != Launch::NewBehind => front.joined(tty),
        Placement::Front(..) | Placement::Behind => departure = Leaving::Alone(tty),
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
        Placement::Front(_, launch) if *launch != Launch::NewBehind => {
            tty.and_then(|g| ProcessId::try_from(g).ok())
        }
        _ => None,
    };

    let interrupts_shell =
        matches!(&placement, Placement::Front(_, launch) if *launch != Launch::NewBehind);
    // L'attente de l'enfant, sur un fil à elle : la std n'attend qu'un
    // enfant à la fois, en retenant son fil. Une petite pile, que le quota
    // du shell paie pour chaque commande en cours.
    let (ended, status) = tokio::sync::oneshot::channel();
    let child = Arc::new(Mutex::new(child));
    let waited = Arc::clone(&child);
    let waiter = std::thread::Builder::new()
        .name("wait".into())
        .stack_size(WAIT_STACK)
        .spawn(move || {
            let mut child = waited.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = ended.send(child.wait());
        });
    if let Err(err) = waiter {
        // Plus de fil (64 par processus) : la commande ne peut pas être
        // suivie, donc elle ne part pas.
        if let Some(pid) = pid {
            signal_child(pid, None);
            forget(pid);
        }
        // Tué, il finit aussitôt ; récolté, il rend sa part du quota.
        let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
        drop(child);
        return Err(std::io::Error::new(
            err.kind(),
            format!("no thread left to wait for the command: {err}"),
        ));
    }

    let followed = Followed {
        pid,
        _departure: departure,
    };
    let exited = async move {
        release_stages();
        let status = status.await.map_err(std::io::Error::other);
        drop(followed);
        let status = status??;
        // `^C` n'atteint que le groupe de premier plan, celui de la commande
        // (le terminal met tout enfant du meneur dans un groupe à lui). Le
        // shell doit pourtant s'arrêter avec elle (interactif : laisser la
        // ligne en cours), ou lancer son piège : comme bash, qui se tient
        // pour interrompu quand la commande qu'il attend meurt de `SIGINT`. Sous Silex cette mort est
        // une sortie avec 130, que rien ne distingue encore d'un `exit 130`.
        let interrupted = status.code() == Some(128 + Signal::SIGINT as i32);
        // De même pour un travail que `fg` a mis au premier plan, et pour le
        // shell qui l'attend.
        if interrupted && (interrupts_shell || group.is_some_and(is_in_front)) {
            super::signal::raise_in_group(Signal::SIGINT);
        }
        let Some(_) = status.code() else {
            return Ok(ExecutionResult::new(code_without_exit(status)));
        };
        Ok(ExecutionResult::from(std::process::Output {
            status,
            stdout: vec![],
            stderr: vec![],
        }))
    };
    Ok(ChildProcess::from_future(exited).native_child(pid, pgid))
}

/// Compose la commande et la place au terminal (voir [`placement_for`]),
/// avec le départ qu'elle rendra.
fn place(command: LaunchRequest) -> std::io::Result<(Command, Placement, Leaving)> {
    let process_group = command.process_group;
    let mut cmd = compose_std_command(command)?;
    let placement = placement_for(process_group);
    // Pris dès la réservation : un lancement refusé, une attente abandonnée
    // rendent aussi ce qui était compté.
    let departure = match &placement {
        Placement::Front(front, launch) if *launch != Launch::NewBehind => {
            Leaving::Front(Arc::clone(front))
        }
        Placement::Front(..) | Placement::Behind => Leaving::Alone(None),
        Placement::Job(job) => Leaving::Job(*job),
        Placement::Shell => Leaving::Nothing,
    };
    match &placement {
        Placement::Shell => {}
        Placement::Behind => {
            cmd.tty_new_group();
        }
        Placement::Front(_, launch) => {
            // Le groupe vivant du premier plan, ou un neuf ; dans les deux
            // cas au premier plan avant de démarrer (rejoindre le groupe qui
            // l'a déjà ne change rien, un groupe oublié entre-temps est
            // remplacé et doit le prendre). Fermé : un groupe neuf, sans
            // premier plan.
            match launch {
                Launch::Join(group) => cmd.tty_group_or_new(*group),
                Launch::NewInFront | Launch::NewBehind => cmd.tty_new_group(),
            };
            if *launch != Launch::NewBehind {
                cmd.tty_foreground();
            }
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
    Ok((cmd, placement, departure))
}

/// Ce que le départ d'une commande rend, quand son attente finit ou est
/// abandonnée (un pipeline qui sort sur une erreur laisse ses étages) :
/// rien n'est compté pour toujours.
enum Leaving {
    /// Un membre compté du premier plan ouvert.
    Front(Arc<Foreground>),
    /// Seule dans un groupe neuf : le terminal en rend les places.
    Alone(Option<u32>),
    /// Dans ce travail.
    Job(ProcessId),
    Nothing,
}

/// Un enfant que le shell attend. L'attente finie ou abandonnée, il n'est plus
/// suivi, puis son départ rend ce qui était compté, dans cet ordre : le
/// travail ne doit plus le voir pour rendre le terminal.
struct Followed {
    pid: Option<ProcessId>,
    _departure: Leaving,
}

impl Drop for Followed {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            forget(pid);
        }
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        match self {
            // Le dernier membre vivant du premier plan ouvert : le shell le
            // reprend.
            Self::Front(front) => apply(front.left()),
            Self::Alone(Some(tty)) => {
                let _ = std::os::silex::tty::end_job(*tty);
            }
            Self::Job(job) => job_command_left(*job),
            Self::Alone(None) | Self::Nothing => {}
        }
    }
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
    /// Mis au premier plan (`fg`) sans processus vivant au terminal : le
    /// prochain le prendra.
    wants_foreground: bool,
    /// Les signaux venus avant que `fg` le mette au premier plan ; `None` en
    /// arrière-plan. Au premier plan, `^C` est aussi pour ce que le shell y
    /// fait lui-même (boucle, commandes intégrées).
    front: Option<Mark>,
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
        front: None,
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

/// Met le travail `job` au premier plan : son groupe s'il a un processus
/// vivant, sinon celui que son prochain processus recevra (`fg` tapé avant
/// qu'il parte) ; d'ici là le shell garde le terminal, et entend `^C` pour ce
/// que le travail fait en lui. Un shell qui ne mène pas la session n'a pas de
/// premier plan à donner : il attend le travail, et entend `^C` pour lui.
///
/// Si le terminal refuse, le travail reste en arrière-plan. Un groupe qu'il ne
/// connaît plus (`NotFound`) n'est pas un refus : son dernier processus vient
/// de partir, et le suivant prendra le premier plan.
pub(crate) fn job_to_foreground(job: ProcessId) -> std::io::Result<()> {
    let alive = group_has_children(job);
    let leader = std::os::silex::tty::is_leader();
    let group = {
        let mut jobs = jobs();
        let Some(entry) = jobs.iter_mut().find(|j| j.number == job) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "pas de tel travail",
            ));
        };
        let tty = entry.tty.filter(|_| alive && leader);
        entry.wants_foreground = leader && tty.is_none();
        entry.front = Some(Mark::now());
        drop(jobs);
        tty
    };
    let given = match group {
        Some(group) => std::os::silex::tty::set_foreground(group),
        None => Ok(()),
    };
    match given {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(entry) = jobs().iter_mut().find(|j| j.number == job) {
                entry.wants_foreground = true;
            }
            Ok(())
        }
        Err(e) => {
            no_job_wants_foreground();
            Err(e)
        }
        Ok(()) => Ok(()),
    }
}

/// Un lancement ou une attente du travail `job` a fini, quelle qu'en soit
/// l'issue. Au premier plan et sans autre processus, le travail rend le
/// terminal au shell, qui entend `^C` pour la suite ; son prochain processus
/// le reprendra.
fn job_command_left(job: ProcessId) {
    if group_has_children(job) || !std::os::silex::tty::is_leader() {
        return;
    }
    let in_front = jobs()
        .iter_mut()
        .find(|j| j.number == job && j.front.is_some())
        .map(|entry| entry.wants_foreground = true);
    if in_front.is_some() {
        take_foreground_back();
    }
}

/// `fg` a mis le travail `job` au premier plan.
fn is_in_front(job: ProcessId) -> bool {
    jobs().iter().any(|j| j.number == job && j.front.is_some())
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
        job.front = None;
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
///
/// Toute tâche qui est un travail au sens du shell (`&`, `coproc`,
/// substitution de processus) passe par ici : elle ne voit aucun premier
/// plan (`fg` seul l'y met).
pub(crate) async fn in_job_group<F: Future>(group: ProcessId, job: F) -> F::Output {
    let output = JOB_GROUP.scope(group, FOREGROUND.scope(None, job)).await;
    finish_job(group);
    output
}

/// La commande en cours vient d'un travail (`&`), même remis au premier plan.
pub(crate) fn in_job() -> bool {
    JOB_GROUP.try_with(|_| ()).is_ok()
}

/// À qui sont les signaux du terminal, pour la commande en cours.
pub(crate) enum Hearing {
    /// Au shell, hors de tout travail : elle les entend.
    Shell,
    /// Son travail est en arrière-plan : aucun n'est pour elle.
    Nothing,
    /// `fg` a mis son travail au premier plan : ceux venus depuis.
    Since(Mark),
}

/// Ce que la commande en cours entend maintenant ; `fg` peut le changer
/// pendant qu'elle tourne.
pub(crate) fn hearing() -> Hearing {
    let Ok(job) = JOB_GROUP.try_with(|g| *g) else {
        return Hearing::Shell;
    };
    let front = jobs()
        .iter()
        .find(|j| j.number == job)
        .and_then(|j| j.front);
    front.map_or(Hearing::Nothing, Hearing::Since)
}

/// Où une commande va au terminal.
enum Placement {
    /// Dans le groupe du shell (un shell qui ne mène pas la session).
    Shell,
    /// Sous le premier plan d'un pipeline de plus haut niveau, comme il le
    /// dit (voir [`front`]).
    Front(Arc<Foreground>, Launch),
    /// Dans un groupe neuf, sans premier plan.
    Behind,
    /// Dans un travail d'arrière-plan (son numéro).
    Job(ProcessId),
}

/// Le seul endroit qui décide si une commande lancée reçoit le premier
/// plan. Liste fermée de ceux qui y ont droit : les commandes d'un
/// pipeline de plus haut niveau du shell meneur tant qu'il vit (ses étages,
/// ses pipelines imbriqués, leurs tâches), et le travail que `fg` y met.
/// Tout le reste n'en reçoit pas : une tâche qui survit à son pipeline, un
/// travail (`&`, `coproc`, substitution de processus), une commande lancée
/// hors de tout pipeline.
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
    match FOREGROUND.try_with(Clone::clone).ok().flatten() {
        Some(front) => {
            let launch = front.reserve();
            Placement::Front(front, launch)
        }
        None => Placement::Behind,
    }
}

/// Applique le départ d'une commande comptée du premier plan.
fn apply(departure: Departure) {
    if departure.take_back {
        take_foreground_back();
    }
    for group in departure.end {
        let _ = std::os::silex::tty::end_job(group);
    }
}

/// Le shell reprend le premier plan, s'il a un terminal et le mène.
fn take_foreground_back() {
    use std::os::silex::tty;
    if tty::is_leader()
        && let Ok(group) = tty::group()
    {
        match tty::set_foreground(group) {
            Ok(()) => restore_terminal(),
            Err(err) => tracing::warn!("the shell could not take the terminal back: {err}"),
        }
    }
}

tokio::task_local! {
    /// Le premier plan du pipeline de plus haut niveau en cours ; `None`
    /// dans un travail, qui n'en a pas.
    static FOREGROUND: Option<Arc<Foreground>>;
}

/// Ferme le premier plan à la fin du pipeline qui l'a ouvert, sur erreur
/// comme sur abandon du futur : le shell le reprend, le terminal rend les
/// places, et ce qui survit au pipeline n'en reçoit plus. Pas sur panique :
/// brush est construit avec `panic = "abort"`, le shell meurt et le
/// terminal raccroche la session (le meneur parti).
struct ForegroundGuard(Arc<Foreground>);

impl Drop for ForegroundGuard {
    fn drop(&mut self) {
        let given = self.0.close();
        take_foreground_back();
        no_job_wants_foreground();
        for group in given {
            let _ = std::os::silex::tty::end_job(group);
        }
    }
}

/// Exécute `pipeline` : au plus haut niveau du shell meneur, hors de tout
/// travail et de tout autre premier plan, il ouvre le premier plan que ses
/// commandes partagent et le ferme à sa fin ; ailleurs, il partage celui
/// qui est ouvert (ou fermé, pour une tâche qui a survécu au sien), ou
/// aucun dans un travail.
pub(crate) async fn in_foreground<F: Future>(pipeline: F) -> F::Output {
    let top = FOREGROUND.try_with(|_| ()).is_err()
        && JOB_GROUP.try_with(|_| ()).is_err()
        && std::os::silex::tty::is_leader();
    if !top {
        return pipeline.await;
    }
    let front = Arc::new(Foreground::default());
    let _guard = ForegroundGuard(Arc::clone(&front));
    FOREGROUND.scope(Some(front), pipeline).await
}

/// Le shell peut reprendre le premier plan (fin d'un pipeline interactif,
/// lancement refusé) : hors de tout pipeline et de tout travail, ou sous un
/// premier plan ouvert sans commande vivante. Jamais dans un travail
/// (`coproc`, substitution de processus, `&`), ni sous un premier plan
/// fermé : la tâche qui le demanderait le volerait à la commande en cours.
pub(crate) fn shell_may_take_foreground() -> bool {
    if JOB_GROUP.try_with(|_| ()).is_ok() {
        return false;
    }
    match FOREGROUND.try_with(Clone::clone) {
        Err(_) => true,
        Ok(None) => false,
        Ok(Some(front)) => front.shell_may_take_back(),
    }
}

/// Ce qu'une tâche du shell hérite de celle qui la lance : son travail et
/// son premier plan.
pub(crate) struct Context {
    job: Option<ProcessId>,
    front: Inherited,
    stages: Vec<Arc<Notify>>,
}

tokio::task_local! {
    /// Les étages (voir [`stage`]) dont la tâche en cours fait partie, du
    /// plus large au plus étroit.
    static STAGES: Vec<Arc<Notify>>;
}

/// `future` comme étage : une tâche que celui qui la lance attend jusqu'à sa
/// fin, sauf si elle se met à attendre (un programme, une lecture, un
/// lecteur) ou si elle dure, ce que `released` dit.
///
/// Les étages d'un pipeline tournent ainsi l'un après l'autre tant qu'ils ne
/// font que du travail du shell, dont les lectures comptent sur la fin de
/// l'écrivain. Mais un programme lancé par un étage peut attendre que
/// l'étage suivant lise son tuyau (`f | wc`, où `f` lance un programme) :
/// attendre sa fin avant de lancer la suite ne finirait pas.
pub(crate) async fn stage<F: Future>(released: Arc<Notify>, future: F) -> F::Output {
    let mut stages = STAGES.try_with(Clone::clone).unwrap_or_default();
    stages.push(released);
    STAGES.scope(stages, future).await
}

/// La tâche en cours va attendre, ou dure : ceux qui attendent la fin
/// des étages dont elle fait partie passent à la suite.
pub(super) fn release_stages() {
    let _ = STAGES.try_with(|stages| {
        for stage in stages {
            stage.notify_one();
        }
    });
}

/// Le premier plan qu'une tâche hérite.
enum Inherited {
    /// Hors de tout pipeline de plus haut niveau et de tout travail.
    Unset,
    /// Dans un travail : aucun.
    NoForeground,
    /// Celui d'un pipeline de plus haut niveau, ouvert ou fermé.
    Shared(Arc<Foreground>),
}

/// Le contexte de la tâche en cours.
pub(crate) fn context() -> Context {
    Context {
        stages: STAGES.try_with(Clone::clone).unwrap_or_default(),
        job: JOB_GROUP.try_with(|g| *g).ok(),
        front: match FOREGROUND.try_with(Clone::clone) {
            Err(_) => Inherited::Unset,
            Ok(None) => Inherited::NoForeground,
            Ok(Some(front)) => Inherited::Shared(front),
        },
    }
}

/// `future` dans le contexte `context`.
pub(crate) async fn within<F: Future>(context: Context, future: F) -> F::Output {
    let future = async move {
        match context.front {
            Inherited::Unset => future.await,
            Inherited::NoForeground => FOREGROUND.scope(None, future).await,
            Inherited::Shared(front) => FOREGROUND.scope(Some(front), future).await,
        }
    };
    let future = async move {
        match context.job {
            Some(job) => JOB_GROUP.scope(job, future).await,
            None => future.await,
        }
    };
    if context.stages.is_empty() {
        future.await
    } else {
        STAGES.scope(context.stages, future).await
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
/// Placée comme toute commande ([`placement_for`]) : tapée au shell
/// meneur, elle reçoit le premier plan et lit le clavier. Le shell, qui
/// l'attend, reste le meneur de la session (le terminal n'en change pas) :
/// la commande n'en est pas un, et un shell lancé ainsi (`exec brush`) ne
/// mène pas de travaux (ses commandes vont dans son groupe, `fg` et `&`
/// n'ont pas de premier plan à donner).
///
/// # Arguments
///
/// * `command` - La commande qui remplace le shell.
pub(crate) fn exec(command: LaunchRequest) -> std::io::Error {
    let launched = place(command).and_then(|(mut command, _placement, departure)| {
        let status = command.status();
        drop(departure);
        status
    });
    match launched {
        Ok(status) => {
            // `exit` ne vide pas les tampons : ce que le shell a écrit avant
            // doit sortir.
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            std::process::exit(
                status
                    .code()
                    .unwrap_or_else(|| i32::from(code_without_exit(status))),
            )
        }
        Err(err) => err,
    }
}

/// Les réglages du terminal du shell interactif : ceux qu'il a trouvés en
/// démarrant, avant sa première invite.
fn terminal_kept() -> std::sync::MutexGuard<'static, Option<std::os::silex::tty::Termios>> {
    static KEPT: Mutex<Option<std::os::silex::tty::Termios>> = Mutex::new(None);
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Retient les réglages du terminal, la première fois : au démarrage du
/// shell interactif. Plus tard ils seraient ceux de l'éditeur de ligne (sans
/// écho ni lignes pendant la saisie) ou d'une commande en cours.
pub(crate) fn remember_terminal() {
    use std::os::silex::tty;
    if !tty::is_leader() {
        return;
    }
    let mut kept = terminal_kept();
    if kept.is_none() {
        *kept = tty::attr().ok();
    }
}

/// Le shell interactif vient de reprendre le premier plan : il remet au
/// terminal les réglages qu'il a trouvés en démarrant. Une commande arrêtée par
/// `^C`, tuée ou morte d'une faute pendant qu'elle tenait le terminal sans
/// écho ni lignes le laisserait ainsi, et rien sous Silex ne distingue encore
/// sa fin d'une sortie voulue (`128 + n` dans les deux cas) : les réglages
/// reviennent donc à chaque retour, pas seulement après une mort par signal
/// comme chez bash.
pub(crate) fn restore_terminal() {
    use std::os::silex::tty;
    if !super::signal::is_interactive() || !tty::is_leader() {
        return;
    }
    if let Some(attr) = terminal_kept().as_ref()
        && let Err(err) = tty::set_attr(tty::When::Now, attr)
    {
        tracing::warn!("terminal settings not restored: {err}");
    }
}

/// Le code que le shell rend pour un programme mort sans sortir : 139 pour
/// une faute (comme `SIGSEGV` ailleurs), 137 pour un programme tué (`kill`,
/// repli après `^C`), comme `SIGKILL`.
fn code_without_exit(status: std::process::ExitStatus) -> u8 {
    use std::os::silex::process::ExitStatusExt as _;
    if status.fault().is_some() {
        128 + 11
    } else {
        128 + 9
    }
}

/// Compose la commande de `std::process` qui lance le processus.
fn compose_std_command(command: LaunchRequest) -> std::io::Result<Command> {
    let shell = is_shell(&command.program);
    let mut cmd = Command::new(command.program);
    // Le premier argument (`exec -a`) : Pyrite 0027.
    std::os::silex::process::CommandExt::arg0(&mut cmd, command.argv0);
    cmd.args(command.args);
    cmd.current_dir(command.working_dir);
    cmd.env_clear();
    // Le quota de mémoire de l'enfant, pris sur celui du shell : celui que
    // dit `SILEX_CHILD_QUOTA` dans l'environnement de la commande (exportée,
    // ou devant la commande), en octets ; sinon, pour un programme, la règle
    // de la std (16 Mio, ou la moitié de ce qui reste au shell). La std ne
    // lit que l'environnement du processus, que le shell ne change pas.
    if let Some((_, bytes)) = command.env.iter().find(|(name, _)| name == CHILD_QUOTA) {
        let quota = bytes.trim().parse().map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{CHILD_QUOTA}: not a number of bytes: {bytes}"),
            )
        })?;
        cmd.quota(quota);
    } else if shell && let Some(left) = std::os::silex::process::quota_left() {
        // Un shell lancé par le shell (un script) : la moitié de ce qui
        // reste, sans le plafond de 16 Mio, dont le shell prend déjà 12 pour
        // lui sans rien laisser à ses propres commandes ; jamais moins que ce
        // qu'il lui faut pour répondre, s'il en reste assez.
        cmd.quota((left / 2).max(SHELL_QUOTA.min(left)));
    }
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
        // Un tuyau du shell passe par un tuyau du noyau (voir
        // `super::pipes`) ; les autres flux du shell n'existent qu'en mémoire.
        OpenFile::Stream(s) => s.try_to_stdio().unwrap_or_else(|| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                MEMORY_STREAM,
            ))
        }),
        // Jamais créés sous Silex, dont les tuyaux sont des flux.
        OpenFile::PipeReader(_) | OpenFile::PipeWriter(_) => Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            MEMORY_STREAM,
        )),
    }
}
