//! Signaux sous Silex.
//!
//! Le noyau n'a pas de signaux. Le terminal de la std de Pyrite en porte
//! cinq (`SIGHUP`, `SIGINT`, `SIGQUIT`, `SIGTERM`, `SIGWINCH`), par une
//! notification à chaque processus qui le partage : le terminal les lève au
//! groupe de premier plan (`^C`, `^\`, taille, fermeture), un parent chez
//! ses enfants (`ChildExt::signal`). Le shell :
//!
//! - suit les pièges (`trap`) : un signal piégé, ignoré (`trap ''`) ou, dans
//!   un shell interactif, tous les quatre, ont leur action posée chez la std
//!   avant chaque commande externe (actions de tout le processus : un
//!   sous-shell y ajoute les siennes, un travail d'arrière-plan n'y touche
//!   pas) ; un signal reçu est compté, puis traité après la commande en cours
//!   (`deliver_pending`) par chaque shell de premier plan, du plus intérieur
//!   au shell lui-même ([`Inbox`]) : son propre piège, ou l'action de bash (un
//!   shell interactif abandonne la ligne sur `SIGINT`, ignore `SIGQUIT` et
//!   `SIGTERM`, et sort avec 129 sur `SIGHUP`) ;
//! - lève les signaux chez ses propres enfants et travaux (`kill`), par ce
//!   que la std lui garde de chacun (voir [`super::process`]) ; `SIGKILL`
//!   les tue ;
//! - n'entend `^C` que lorsqu'il est au premier plan : à l'invite, ou
//!   pendant une commande qui n'est pas inscrite au terminal (sans
//!   terminal, elle n'a pas pris le premier plan) ; celle-ci, qui ne peut
//!   pas l'entendre, est tuée passé [`INTERRUPT_GRACE`]. Une commande
//!   inscrite a son groupe au premier plan : `^C` va à elle seule, qui en
//!   décide (comme sous POSIX).
//!
//! Les autres signaux de POSIX n'ont que leurs noms et numéros (ceux de
//! Linux), pour que `trap` les enregistre et les montre comme bash ; ils ne
//! se déclenchent jamais. Pas de `SIGTSTP` ni de `SIGCHLD` : `^Z`, `bg` et
//! `fg` sur un travail arrêté attendent le noyau. `SIGPIPE` n'existe pas : un
//! sous-shell qui écrit dans un tuyau sans lecteur lance son piège `PIPE`, ou
//! finit de lui-même avec 141.

#![allow(
    clippy::incompatible_msrv,
    reason = "API de Silex, dans la std de Pyrite (1.96) seulement"
)]

pub use crate::sys::stubs::signal::*;

use std::os::silex::tty as term;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use super::process::Hearing;
use crate::{
    ExecutionControlFlow, ExecutionParameters, ExecutionResult, error, extensions, sys, traps,
};

macro_rules! signals {
    ($($name:ident = $number:literal),+ $(,)?) => {
        /// Un signal de POSIX, par son numéro sous Linux.
        #[allow(clippy::upper_case_acronyms, reason = "les noms de POSIX")]
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        #[repr(i32)]
        pub enum Signal {
            $(
                #[doc = concat!("`", stringify!($name), "`.")]
                $name = $number,
            )+
        }

        impl Signal {
            const ALL: &'static [Self] = &[$(Self::$name),+];

            /// Rend tous les signaux, dans l'ordre de leurs numéros.
            pub fn iterator() -> impl Iterator<Item = Self> {
                Self::ALL.iter().copied()
            }

            /// Rend le nom du signal (`SIGINT`).
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$name => stringify!($name),)+
                }
            }

            /// Rend le signal de ce nom (`SIGINT`).
            #[allow(
                clippy::should_implement_trait,
                reason = "même API que le `Signal` des autres plateformes"
            )]
            pub fn from_str(s: &str) -> Result<Self, error::Error> {
                Self::ALL
                    .iter()
                    .copied()
                    .find(|signal| signal.as_str() == s)
                    .ok_or_else(|| error::ErrorKind::InvalidSignal(s.into()).into())
            }
        }

        impl TryFrom<i32> for Signal {
            type Error = error::Error;

            fn try_from(value: i32) -> Result<Self, Self::Error> {
                match value {
                    $($number => Ok(Self::$name),)+
                    _ => Err(error::ErrorKind::InvalidSignal(std::format!("{value}")).into()),
                }
            }
        }
    };
}

signals! {
    SIGHUP = 1,
    SIGINT = 2,
    SIGQUIT = 3,
    SIGILL = 4,
    SIGTRAP = 5,
    SIGABRT = 6,
    SIGBUS = 7,
    SIGFPE = 8,
    SIGKILL = 9,
    SIGUSR1 = 10,
    SIGSEGV = 11,
    SIGUSR2 = 12,
    SIGPIPE = 13,
    SIGALRM = 14,
    SIGTERM = 15,
    SIGSTKFLT = 16,
    SIGCHLD = 17,
    SIGCONT = 18,
    SIGSTOP = 19,
    SIGTSTP = 20,
    SIGTTIN = 21,
    SIGTTOU = 22,
    SIGURG = 23,
    SIGXCPU = 24,
    SIGXFSZ = 25,
    SIGVTALRM = 26,
    SIGPROF = 27,
    SIGWINCH = 28,
    SIGIO = 29,
    SIGPWR = 30,
    SIGSYS = 31,
}

/// Le délai laissé, après `^C`, à un enfant de premier plan qui ne
/// l'entend pas (sans terminal) ; il est tué ensuite.
pub const INTERRUPT_GRACE: Duration = Duration::from_secs(2);

/// Les signaux que le terminal porte, et que le shell suit (`SIGWINCH`
/// garde l'action de la std : ignoré).
const FOLLOWED: [Signal; 4] = [
    Signal::SIGHUP,
    Signal::SIGINT,
    Signal::SIGQUIT,
    Signal::SIGTERM,
];

/// Les signaux qui arrêtent un processus : Silex ne sait pas encore arrêter
/// ni reprendre.
const STOPS: [Signal; 4] = [
    Signal::SIGSTOP,
    Signal::SIGTSTP,
    Signal::SIGTTIN,
    Signal::SIGTTOU,
];

/// Les signaux qu'un processus sans piège ignore.
const IGNORED_BY_DEFAULT: [Signal; 4] = [
    Signal::SIGCHLD,
    Signal::SIGCONT,
    Signal::SIGURG,
    Signal::SIGWINCH,
];

/// Les numéros de signal suivis, zéro compris.
const NUMBERS: usize = 32;

/// Les signaux venus pour tout le groupe (terminal, parent, commande morte
/// de `^C`), comptés par numéro : le shell et ses sous-shells les voient tous.
static FOR_GROUP: [AtomicU32; NUMBERS] = [const { AtomicU32::new(0) }; NUMBERS];
/// Ceux que le shell se lève à lui-même (`kill -TERM $$`), comptés de même :
/// à lui seul, pas au sous-shell qui les lève.
static FOR_SHELL: [AtomicU32; NUMBERS] = [const { AtomicU32::new(0) }; NUMBERS];
/// Le shell de ce processus est interactif.
static INTERACTIVE: AtomicBool = AtomicBool::new(false);
/// Les signaux que le shell lui-même (pas un sous-shell) a piégés, et ceux
/// qu'il ignore : un bit par numéro.
static HANDLED: AtomicU32 = AtomicU32::new(0);
static IGNORED: AtomicU32 = AtomicU32::new(0);

/// L'action posée chez la std pour chaque numéro (0 : aucune encore).
static SET: [AtomicU32; NUMBERS] = [const { AtomicU32::new(0) }; NUMBERS];

/// Les signaux qu'un shell a déjà traités, dans les comptes de [`FOR_GROUP`]
/// et, pour le shell lui-même, de [`FOR_SHELL`].
#[derive(Default)]
pub(crate) struct Inbox {
    group: [u32; NUMBERS],
    own: [u32; NUMBERS],
    /// La ligne de commande en cours, et le compte des `SIGINT` du groupe à
    /// son début.
    line: Option<usize>,
    interrupts: u32,
    /// La ligne de commande que `^C` a fait abandonner au shell interactif.
    abandoned: Option<usize>,
}

/// Les comptes de signaux à un moment donné.
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    group: [u32; NUMBERS],
}

impl Mark {
    pub(crate) fn now() -> Self {
        Self {
            group: std::array::from_fn(|n| FOR_GROUP[n].load(Ordering::Acquire)),
        }
    }
}

impl Inbox {
    /// Tient pour vu ce qui est venu avant `mark`.
    fn skip_until(&mut self, mark: &Mark) {
        for (seen, before) in self.group.iter_mut().zip(mark.group) {
            *seen = (*seen).max(before);
        }
    }

    /// Ce qu'un sous-shell trouve en naissant : rien de ce qui est venu avant
    /// lui.
    pub(crate) fn for_subshell() -> Self {
        Self {
            group: Mark::now().group,
            ..Self::default()
        }
    }

    /// Une commande de la ligne numéro `line` commence : un `^C` tapé à
    /// l'invite, avant la première, n'arrêtera pas cette ligne.
    pub(crate) fn start_line(&mut self, line: usize) {
        if self.line.replace(line) != Some(line) {
            self.interrupts = interrupts();
        }
    }

    /// Dit si `signal` est venu depuis la dernière fois, et le tient pour vu.
    fn take(&mut self, signal: Signal, subshell: bool) -> bool {
        let number = signal as usize;
        let (Some(group), Some(own)) = (FOR_GROUP.get(number), FOR_SHELL.get(number)) else {
            return false;
        };
        let group = group.load(Ordering::Acquire);
        let mut came = std::mem::replace(&mut self.group[number], group) != group;
        if !subshell {
            let own = own.load(Ordering::Acquire);
            came |= std::mem::replace(&mut self.own[number], own) != own;
        }
        came
    }
}

/// Le compte des `SIGINT` venus pour le groupe.
fn interrupts() -> u32 {
    FOR_GROUP[Signal::SIGINT as usize].load(Ordering::Acquire)
}

/// Le réveil de qui attend un signal.
fn wake() -> &'static tokio::sync::Notify {
    static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// Le bit du signal `number` dans [`HANDLED`] et [`IGNORED`].
const fn bit(number: u32) -> u32 {
    if number < 32 { 1 << number } else { 0 }
}

/// L'action posée chez la std : appelée sur son fil des actions, pour un
/// signal venu du terminal ou d'un parent.
fn on_signal(number: u32) {
    note(&FOR_GROUP, number);
    if number == Signal::SIGINT as u32 {
        super::process::interrupt_foreground();
    }
    wake().notify_waiters();
}

/// Le signal `number` noté, traité après la commande en cours.
fn note(counts: &[AtomicU32; NUMBERS], number: u32) {
    if let Some(count) = counts.get(number as usize) {
        count.fetch_add(1, Ordering::AcqRel);
    }
}

/// Lève `signal` dans ce processus même (`kill -TERM $$`) : noté, traité
/// après la commande en cours ; pas un `^C` du terminal, il ne touche pas
/// aux enfants de premier plan.
pub(crate) fn raise_self(signal: Signal) {
    note(&FOR_SHELL, signal as u32);
    wake().notify_waiters();
}

/// Comme [`raise_self`], mais pour le shell et ses sous-shells : une commande
/// de premier plan est morte de `signal`, que le terminal n'a donné qu'à elle.
pub(crate) fn raise_in_group(signal: Signal) {
    note(&FOR_GROUP, signal as u32);
    wake().notify_waiters();
}

/// Attend un `^C` (un `SIGINT` venu après l'appel). Il va au premier plan :
/// un travail d'arrière-plan ne l'entend que si `fg` l'y a mis, même après
/// l'appel, et seulement ceux venus depuis.
pub async fn await_ctrl_c() -> std::io::Result<()> {
    let start = interrupts();
    let own = FOR_SHELL[Signal::SIGINT as usize].load(Ordering::Acquire);
    loop {
        let notified = wake().notified();
        let mut notified = std::pin::pin!(notified);
        notified.as_mut().enable();
        let heard = match super::process::hearing() {
            Hearing::Shell => {
                interrupts() != start
                    || FOR_SHELL[Signal::SIGINT as usize].load(Ordering::Acquire) != own
            }
            Hearing::Nothing => false,
            // Le même compte que celui des commandes suivantes du travail
            // (`Inbox`) : elles ne peuvent pas entendre l'une sans l'autre.
            Hearing::Since(mark) => interrupts() > start.max(mark.group[Signal::SIGINT as usize]),
        };
        if heard {
            return Ok(());
        }
        notified.await;
    }
}

/// Pose chez la std l'action de chaque signal suivi, selon les pièges du
/// shell : à faire avant de lancer une commande externe, pour que le signal
/// qui viendra pendant qu'elle tourne soit entendu comme le shell l'attend.
///
/// # Arguments
///
/// * `shell` - Le shell.
pub(crate) fn sync_actions(shell: &crate::Shell<impl extensions::ShellExtensions>) {
    // Les actions valent pour tout le processus : un travail d'arrière-plan
    // (une copie du shell, non interactive) n'y touche pas.
    if !term::is_present() || super::process::in_job() {
        return;
    }
    // Un processus dont le shell est interactif le reste : une copie non
    // interactive (sous-shell) ne doit pas le rendre mortel à ^C.
    if shell.options().interactive && !shell.is_subshell() {
        INTERACTIVE.store(true, Ordering::Release);
        super::process::remember_terminal();
    }
    let interactive = INTERACTIVE.load(Ordering::Acquire);
    let subshell = shell.is_subshell();
    for signal in FOLLOWED {
        let bit = bit(signal as u32);
        let trap = traps::TrapSignal::Signal(signal);
        let ignored = shell
            .traps()
            .get_handler(trap)
            .map(|handler| handler.command.is_empty());
        if !subshell {
            set_bit(&HANDLED, bit, ignored == Some(false));
            set_bit(&IGNORED, bit, ignored == Some(true));
        }
        // Un sous-shell ajoute ses pièges à ceux du shell, sans les défaire :
        // le shell doit encore entendre ce que lui a piégé.
        let handled = HANDLED.load(Ordering::Acquire) & bit != 0
            || (ignored == Some(false) && shell.traps().is_own(trap));
        let (code, action) = if interactive || handled {
            (1, term::Action::Handle(on_signal))
        } else if ignored == Some(true) || IGNORED.load(Ordering::Acquire) & bit != 0 {
            (2, term::Action::Ignore)
        } else {
            (3, term::Action::Default)
        };
        // Seulement si elle change : ceci tourne entre deux commandes.
        let Some(set) = SET.get(signal as usize) else {
            continue;
        };
        if set.swap(code, Ordering::AcqRel) != code
            && let Err(err) = term::signal(signal as u32, action)
        {
            set.store(0, Ordering::Release);
            tracing::warn!("action for {} not set: {err}", signal.as_str());
        }
    }
}

fn set_bit(bits: &AtomicU32, bit: u32, on: bool) {
    if on {
        bits.fetch_or(bit, Ordering::AcqRel);
    } else {
        bits.fetch_and(!bit, Ordering::AcqRel);
    }
}

/// Vrai si le shell de ce processus est interactif (voir [`sync_actions`]).
pub(crate) fn is_interactive() -> bool {
    INTERACTIVE.load(Ordering::Acquire)
}

/// Traite les signaux reçus depuis la dernière fois : le piège de chacun,
/// ou l'action de bash. Rend le résultat qui doit remplacer celui de la
/// commande (un piège qui sort, `SIGHUP` d'un shell interactif), s'il y en
/// a un. Pose ensuite les actions de nouveau ([`sync_actions`]), au cas où
/// la commande a changé les pièges.
///
/// # Arguments
///
/// * `shell` - Le shell.
/// * `params` - Les paramètres d'exécution des pièges.
pub(crate) async fn deliver_pending(
    shell: &mut crate::Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<Option<ExecutionResult>, error::Error> {
    // Ce que la commande a écrit part d'abord, et les autres tâches tournent.
    if super::pipes::pace().await && shell.is_subshell() {
        // Écrit dans un tuyau sans lecteur : un processus d'Unix mourrait de
        // `SIGPIPE`, et sa boucle avec lui.
        match ignored(shell, Signal::SIGPIPE) {
            Some(true) => {}
            Some(false) => {
                let trap = traps::TrapSignal::Signal(Signal::SIGPIPE);
                let result = shell.invoke_trap_handler(trap, params).await?;
                if result.is_exit() {
                    return Ok(Some(result));
                }
            }
            None => return Ok(Some(killed_by(Signal::SIGPIPE))),
        }
    }
    // Les signaux vont au shell de premier plan, pas à un travail
    // d'arrière-plan.
    match super::process::hearing() {
        Hearing::Shell => {}
        Hearing::Nothing => return Ok(None),
        // Un travail remis au premier plan : ce qui est venu avant ne l'était
        // pas pour lui.
        Hearing::Since(mark) => shell.signals.skip_until(&mark),
    }
    sync_actions(shell);
    let subshell = shell.is_subshell();
    let line = shell.command_number();
    let during_line = interrupts() != shell.signals.interrupts;
    let mut outcome = None;
    for signal in Signal::iterator() {
        if !shell.signals.take(signal, subshell) {
            continue;
        }
        let followed = FOLLOWED.contains(&signal);
        let trap = traps::TrapSignal::Signal(signal);
        match ignored(shell, signal) {
            Some(true) => {}
            Some(false) => {
                let result = shell.invoke_trap_handler(trap, params).await?;
                if result.is_exit() {
                    return Ok(Some(result));
                }
            }
            // Levé par le shell chez lui-même (`kill -USR1 $$`) : l'action
            // par défaut, qu'il soit interactif ou non.
            None if !followed && IGNORED_BY_DEFAULT.contains(&signal) => {}
            None if !followed || subshell || !INTERACTIVE.load(Ordering::Acquire) => {
                // Sans piège, un sous-shell ou un shell non interactif prend
                // l'action par défaut, terminer (128 + n), comme la std le
                // ferait. Le shell, lui, verra encore le signal.
                return Ok(Some(killed_by(signal)));
            }
            None if signal == Signal::SIGHUP => {
                // bash interactif : les travaux reçoivent SIGHUP, le shell sort.
                super::process::signal_all(Signal::SIGHUP);
                outcome = Some(killed_by(signal));
            }
            // `^C` : le reste de la ligne tapée est abandonné.
            None if signal == Signal::SIGINT && during_line => shell.signals.abandoned = Some(line),
            None => {}
        }
    }
    if outcome.is_none() && !subshell && shell.signals.abandoned == Some(line) {
        // Rendu à chaque niveau (boucle, fonction, script lu par `source`)
        // jusqu'à l'invite, qui change de ligne.
        let mut result = ExecutionResult::new(128 + Signal::SIGINT as u8);
        result.next_control_flow = if shell.in_function() || shell.in_sourced_script() {
            ExecutionControlFlow::ReturnFromFunctionOrScript
        } else {
            ExecutionControlFlow::BreakLoop { levels: usize::MAX }
        };
        outcome = Some(result);
    }
    Ok(outcome)
}

/// Dit si `shell` ignore `signal` (`trap '' …`) ou lance un piège ; `None`
/// s'il n'a rien demandé. Un sous-shell n'exécute pas les pièges de son parent,
/// mais ignore ce que son parent ignore.
fn ignored(shell: &crate::Shell<impl extensions::ShellExtensions>, signal: Signal) -> Option<bool> {
    let trap = traps::TrapSignal::Signal(signal);
    shell
        .traps()
        .get_handler(trap)
        .map(|h| h.command.is_empty())
        .filter(|ignored| *ignored || !shell.is_subshell() || shell.traps().is_own(trap))
}

/// La fin d'un shell par l'action par défaut de `signal`.
fn killed_by(signal: Signal) -> ExecutionResult {
    let mut result = ExecutionResult::new(128 + signal as u8);
    result.next_control_flow = ExecutionControlFlow::ExitShell;
    result
}

/// Le signal de `kill` en signal de Silex : ceux du terminal, ou `SIGKILL`
/// (rendu `None`) ; les autres n'existent pas sous Silex.
fn delivered(signal: traps::TrapSignal) -> Result<Option<u32>, error::Error> {
    match signal {
        traps::TrapSignal::Signal(Signal::SIGKILL) => Ok(None),
        traps::TrapSignal::Signal(
            s @ (Signal::SIGHUP
            | Signal::SIGINT
            | Signal::SIGQUIT
            | Signal::SIGTERM
            | Signal::SIGWINCH),
        ) => Ok(Some(s as u32)),
        _ => Err(error::ErrorKind::NotSupportedOnThisPlatform(
            "ce signal : Silex ne porte que HUP, INT, QUIT, TERM, WINCH et KILL",
        )
        .into()),
    }
}

/// Le processus `pid` peut recevoir un signal : un enfant du shell, ou le
/// shell lui-même.
///
/// # Arguments
///
/// * `pid` - Le processus.
pub fn check_signalable(pid: sys::process::ProcessId) -> Result<(), error::Error> {
    if super::process::is_own(pid) || super::process::is_tracked(pid) {
        Ok(())
    } else {
        Err(error::ErrorKind::FailedToSendSignal.into())
    }
}

/// Lève `signal` chez `pid` : un enfant du shell, ou le shell lui-même.
///
/// # Arguments
///
/// * `pid` - Le processus.
/// * `signal` - Le signal.
pub fn kill_process(
    pid: sys::process::ProcessId,
    signal: traps::TrapSignal,
) -> Result<(), error::Error> {
    // Le shell lui-même : aucun signal ne passe par le noyau, le shell le
    // note et le traite (piège, ou action par défaut). Tous ceux qu'un piège
    // peut prendre valent donc, pas seulement ceux du terminal. `EXIT` est le
    // numéro 0 : rien à lever, le processus existe.
    match signal {
        traps::TrapSignal::Exit => return check_signalable(pid),
        traps::TrapSignal::Signal(_) => {}
        pseudo => return Err(error::ErrorKind::InvalidSignal(pseudo.as_str().to_owned()).into()),
    }
    if super::process::is_own(pid) {
        match signal {
            traps::TrapSignal::Signal(Signal::SIGKILL) => std::process::exit(128 + 9),
            traps::TrapSignal::Signal(s) if !STOPS.contains(&s) => raise_self(s),
            _ => {
                return Err(error::ErrorKind::NotSupportedOnThisPlatform(
                    "stopping a process: Silex cannot stop and continue one yet",
                )
                .into());
            }
        }
        return Ok(());
    }
    let number = delivered(signal)?;
    if super::process::signal_child(pid, number) {
        Ok(())
    } else {
        Err(error::ErrorKind::FailedToSendSignal.into())
    }
}

/// Le groupe `pgid` a au moins un enfant du shell.
///
/// # Arguments
///
/// * `pgid` - Le groupe.
pub(crate) fn check_process_group_signalable(
    pgid: sys::process::ProcessId,
) -> Result<(), error::Error> {
    if super::process::group_has_children(pgid) || super::process::is_live_job(pgid) {
        Ok(())
    } else {
        Err(error::ErrorKind::FailedToSendSignal.into())
    }
}

/// Lève `signal` chez les enfants du shell du groupe `pgid`.
///
/// # Arguments
///
/// * `pgid` - Le groupe.
/// * `signal` - Le signal.
pub(crate) fn kill_process_group(
    pgid: sys::process::ProcessId,
    signal: traps::TrapSignal,
) -> Result<(), error::Error> {
    let number = delivered(signal)?;
    // Les numéros de travail vivants (voir `process`) : un signal levé
    // avant le premier processus attend, borné par la vie du travail.
    let job = super::process::is_live_job(pgid);
    if super::process::signal_group(pgid, number, job) {
        Ok(())
    } else {
        Err(error::ErrorKind::FailedToSendSignal.into())
    }
}
