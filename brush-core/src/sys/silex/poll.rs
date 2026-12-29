//! Attente d'une entrée sous Silex (`read -t`).
//!
//! Un fichier ordinaire est toujours prêt (comme sous Unix). Un flux du shell
//! (tuyau, `/dev/null`) dit s'il a de quoi être lu ; pour l'attendre, sa
//! lecture rend `WouldBlock` et l'appelant passe par [`wait_for_input`], qui
//! laisse tourner les autres tâches du shell. L'entrée standard du processus
//! et les autres flux ne s'attendent pas encore.

use std::time::{Duration, Instant};

use crate::openfiles::OpenFile;

/// Dit si `file` a de quoi être lu, sans attendre (voir le module) : avec une
/// échéance, un flux du shell se lit, quitte à rendre `WouldBlock`.
///
/// # Arguments
///
/// * `file` - Le flux à lire.
/// * `timeout` - Le temps que l'appelant est prêt à attendre.
pub fn poll_for_input(file: &OpenFile, timeout: Duration) -> std::io::Result<bool> {
    match file {
        OpenFile::File(_) => Ok(true),
        OpenFile::Stream(s) => Ok(!timeout.is_zero() || s.is_ready_to_read()),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "read -t: no wait on this stream on Silex yet",
        )),
    }
}

/// Attend qu'une lecture qui vient de rendre `WouldBlock` vaille d'être
/// refaite, ou que `deadline` soit passée : c'est à l'appelant de la lire.
///
/// # Arguments
///
/// * `deadline` - L'échéance de l'appelant, s'il en a une.
pub async fn wait_for_input(deadline: Option<Instant>) {
    super::pipes::wait_for_read(deadline).await;
}

/// Attend que ce que la commande intégrée en cours vient d'écrire dans un
/// tuyau soit parti, ou `^C` : une commande qui écrit beaucoup l'appelle entre
/// deux écritures, sinon tout s'accumule dans la mémoire du shell. Une
/// écriture refusée (plus de lecteur) a déjà rendu `BrokenPipe`.
pub async fn wait_for_output() {
    super::pipes::pace().await;
}
