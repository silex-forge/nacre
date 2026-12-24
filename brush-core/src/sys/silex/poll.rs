//! Attente d'une entrée sous Silex (`read -t`).
//!
//! Silex n'a pas d'attente sur un flux : un fichier ordinaire est toujours
//! prêt (comme sous Unix), et un flux du shell (tuyau en mémoire, `/dev/null`)
//! aussi, sa lecture rendant `WouldBlock` tant que rien n'y est, comme sous
//! wasm. L'entrée standard du processus et les autres flux ne s'attendent
//! pas encore.

use std::time::Duration;

use crate::openfiles::OpenFile;

/// Dit si `file` a de quoi être lu ; sans attente sous Silex (voir le module).
///
/// # Arguments
///
/// * `file` - Le flux à lire.
/// * `_timeout` - L'échéance, sans effet : rien n'attend.
pub fn poll_for_input(file: &OpenFile, _timeout: Duration) -> std::io::Result<bool> {
    match file {
        OpenFile::File(_) | OpenFile::Stream(_) => Ok(true),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "read -t: no wait on this stream on Silex yet",
        )),
    }
}
