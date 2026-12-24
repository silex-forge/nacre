//! Fichiers sous Silex : ceux de wasm, plus les programmes de l'image de
//! démarrage.

#[path = "../wasm/fs.rs"]
mod common;

pub use common::*;

/// Un nom qu'aucun dossier de `PATH` ne porte est cherché dans l'image de
/// démarrage : `std::process::Command` lance le programme qu'elle porte
/// sous ce nom (sans `/`).
#[allow(
    clippy::incompatible_msrv,
    reason = "API de Silex, dans la std de Pyrite (1.96) seulement"
)]
pub(crate) fn resolve_platform_command(name: &str) -> Option<std::path::PathBuf> {
    std::os::silex::process::in_boot_image(name).then(|| std::path::PathBuf::from(name))
}
