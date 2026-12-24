//! Signaux sous Silex.
//!
//! Le noyau n'a pas de signaux : rien n'en envoie ni n'en reçoit (les
//! fonctions des bouchons le disent). Le shell en connaît quand même les noms
//! et les numéros de POSIX (ceux de Linux), pour que `trap` enregistre et
//! montre ses pièges comme bash ; ils ne se déclenchent jamais, sauf les
//! pièges du shell lui-même (`EXIT`, `ERR`, `DEBUG`, `RETURN`).

pub use crate::sys::stubs::signal::*;

use crate::error;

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
