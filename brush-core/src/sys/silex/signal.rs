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
//!   avant chaque commande externe (actions de tout le processus : ni un
//!   sous-shell ni un travail d'arrière-plan n'y touchent) ; un signal reçu
//!   est noté, puis traité après la commande en cours (`deliver_pending`),
//!   par le shell de premier plan : son piège, ou l'action de bash (un shell
//!   interactif ignore `SIGINT`, `SIGQUIT` et `SIGTERM`, et sort avec 129 sur
//!   `SIGHUP`) ;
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
//! `fg` sur un travail arrêté attendent le noyau ; pas de `SIGPIPE`.

#![allow(
    clippy::incompatible_msrv,
    reason = "API de Silex, dans la std de Pyrite (1.96) seulement"
)]

pub use crate::sys::stubs::signal::*;

use std::os::silex::tty as term;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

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

/// Les signaux reçus, pas encore traités (un bit par numéro).
static PENDING: AtomicU32 = AtomicU32::new(0);
/// Les `SIGINT` reçus, comptés (pour [`await_ctrl_c`]).
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
/// Le shell de ce processus est interactif.
static INTERACTIVE: AtomicBool = AtomicBool::new(false);

/// Le réveil de qui attend un signal.
fn wake() -> &'static tokio::sync::Notify {
    static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// Le bit du signal `number` dans [`PENDING`].
const fn bit(number: u32) -> u32 {
    if number < 32 { 1 << number } else { 0 }
}

/// L'action posée chez la std : appelée sur son fil des actions, pour un
/// signal venu du terminal ou d'un parent.
fn on_signal(number: u32) {
    note(number);
    if number == Signal::SIGINT as u32 {
        super::process::interrupt_foreground();
    }
    wake().notify_waiters();
}

/// Le signal `number` noté, traité après la commande en cours.
fn note(number: u32) {
    PENDING.fetch_or(bit(number), Ordering::AcqRel);
    if number == Signal::SIGINT as u32 {
        INTERRUPTS.fetch_add(1, Ordering::AcqRel);
    }
}

/// Lève `signal` dans ce processus même (`kill -TERM $$`) : noté, traité
/// après la commande en cours ; pas un `^C` du terminal, il ne touche pas
/// aux enfants de premier plan.
fn raise_self(signal: Signal) {
    note(signal as u32);
    wake().notify_waiters();
}

/// Attend un `^C` (un `SIGINT` venu après l'appel).
pub async fn await_ctrl_c() -> std::io::Result<()> {
    let seen = INTERRUPTS.load(Ordering::Acquire);
    loop {
        let notified = wake().notified();
        let mut notified = std::pin::pin!(notified);
        notified.as_mut().enable();
        if INTERRUPTS.load(Ordering::Acquire) != seen {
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
    if !term::is_present() || super::process::in_background_job() {
        return;
    }
    // Un processus dont le shell est interactif le reste : une copie non
    // interactive (sous-shell) ne doit pas le rendre mortel à ^C.
    if shell.options().interactive && !shell.is_subshell() {
        INTERACTIVE.store(true, Ordering::Release);
    }
    let interactive = INTERACTIVE.load(Ordering::Acquire);
    for signal in FOLLOWED {
        let action = match shell.traps().get_handler(traps::TrapSignal::Signal(signal)) {
            _ if interactive => term::Action::Handle(on_signal),
            Some(handler) if handler.command.is_empty() => term::Action::Ignore,
            Some(_) => term::Action::Handle(on_signal),
            None => term::Action::Default,
        };
        let _ = term::signal(signal as u32, action);
    }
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
    // Les signaux vont au shell de premier plan, pas à un travail
    // d'arrière-plan.
    if super::process::in_background_job() {
        return Ok(None);
    }
    sync_actions(shell);
    let pending = PENDING.swap(0, Ordering::AcqRel);
    let mut outcome = None;
    for signal in FOLLOWED {
        if pending & bit(signal as u32) == 0 {
            continue;
        }
        let trap = traps::TrapSignal::Signal(signal);
        match shell
            .traps()
            .get_handler(trap)
            .map(|h| h.command.is_empty())
        {
            Some(true) => {}
            Some(false) => {
                let result = shell.invoke_trap_handler(trap, params).await?;
                if result.is_exit() {
                    return Ok(Some(result));
                }
            }
            None if !INTERACTIVE.load(Ordering::Acquire) => {
                // Sans piège, un shell non interactif prend l'action par
                // défaut, terminer (128 + n), comme la std le ferait.
                let mut result = ExecutionResult::new(128 + signal as u8);
                result.next_control_flow = ExecutionControlFlow::ExitShell;
                return Ok(Some(result));
            }
            None if signal == Signal::SIGHUP => {
                // bash interactif : les travaux reçoivent SIGHUP, le shell sort.
                super::process::signal_all(Signal::SIGHUP);
                let mut result = ExecutionResult::new(128 + signal as u8);
                result.next_control_flow = ExecutionControlFlow::ExitShell;
                outcome = Some(result);
            }
            None => {}
        }
    }
    Ok(outcome)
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
    let number = delivered(signal)?;
    if super::process::is_own(pid) {
        match (number, signal) {
            (Some(_), traps::TrapSignal::Signal(s)) => raise_self(s),
            _ => std::process::exit(128 + 9),
        }
        return Ok(());
    }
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
