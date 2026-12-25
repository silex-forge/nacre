//! Plateforme Silex.
//!
//! Silex n'est ni Unix ni Windows : pas de `fork`, pas de signaux dans le
//! noyau, pas de mio. Le terminal (poignée `tty` de la std de Pyrite) porte
//! les réglages, la taille, les groupes et le premier plan (voir
//! [`terminal`]). Le shell y tourne sur le moteur tokio à
//! un seul fil, comme sous wasm, dont il reprend l'environnement et les
//! fichiers. Les commandes externes passent par `std::process` (voir
//! [`process`]) ; les tuyaux restent en mémoire entre commandes intégrées et
//! passent par ceux du noyau dès qu'un programme en tient un bout (voir
//! [`pipes`]).

pub mod async_pipe;
#[path = "wasm/env.rs"]
pub(crate) mod env;
pub use crate::sys::stubs::fd;
pub(crate) mod front;
pub(crate) mod fs;
pub use crate::sys::stubs::input;
pub(crate) mod network;
pub(crate) mod pipes;
pub mod poll;
pub mod process;
pub use crate::sys::stubs::resource;
pub mod signal;
pub(crate) mod tasks;
pub mod terminal;
pub(crate) mod users;

/// Erreurs propres à la plateforme.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {}
