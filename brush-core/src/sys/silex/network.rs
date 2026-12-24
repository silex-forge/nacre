//! Réseau sous Silex : le nom de la machine seulement.

/// Silex ne donne pas encore de nom de machine ; tous s'appellent « silex ».
#[allow(
    clippy::unnecessary_wraps,
    reason = "même signature que sur les autres plateformes"
)]
pub(crate) fn get_hostname() -> std::io::Result<std::ffi::OsString> {
    Ok("silex".into())
}
