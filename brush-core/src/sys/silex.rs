//! Plateforme Silex.
//!
//! Silex n'est ni Unix ni Windows : pas de `fork`, pas de signaux dans le
//! noyau, pas de mio. Le terminal (poignée `tty` de la std de Pyrite) porte
//! les réglages, la taille, les groupes et le premier plan (voir
//! [`terminal`]). Le shell y tourne sur le moteur tokio à
//! un seul fil, comme sous wasm, dont il reprend les tuyaux en mémoire (entre
//! commandes intégrées du même processus), l'environnement et les fichiers.
//! Les commandes externes passent par `std::process` (voir [`process`]).

#[path = "wasm/async_pipe.rs"]
pub mod async_pipe;
#[path = "wasm/env.rs"]
pub(crate) mod env;
pub use crate::sys::stubs::fd;
pub(crate) mod fs;
pub use crate::sys::stubs::input;
pub(crate) mod network;
#[path = "wasm/pipes.rs"]
pub(crate) mod pipes;
pub mod poll;
pub mod process;
pub use crate::sys::stubs::resource;
pub mod signal;
#[path = "wasm/tasks.rs"]
pub(crate) mod tasks;
pub mod terminal;
pub(crate) mod users;

/// Erreurs propres à la plateforme.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {}
