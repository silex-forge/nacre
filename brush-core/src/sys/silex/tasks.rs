//! Tâches sous Silex : sur le moteur tokio (un seul fil), comme pour wasm,
//! mais chaque tâche hérite du contexte de celle qui la lance (son travail
//! et son premier plan, voir [`super::process::Context`]) : l'étage d'un
//! pipeline qui tourne dans une tâche partage le premier plan du pipeline.

use futures::FutureExt as _;

use crate::{error, tasks::TaskHandle};

/// Lance `future` en même temps que l'appelant, dans son contexte.
///
/// # Arguments
///
/// * `future` - Le futur à lancer.
pub(crate) fn spawn<F>(future: F) -> TaskHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let context = super::process::context();
    TaskHandle::from_future(
        tokio::spawn(super::process::within(context, future))
            .map(|r| r.map_err(|err| error::ErrorKind::TaskError(Box::new(err)).into())),
    )
}

/// Lance `future`, qui peut bloquer son fil : sans autre fil pour lui, il
/// retiendrait l'appelant, donc la poignée n'est rendue qu'à sa fin.
///
/// # Arguments
///
/// * `future` - Le futur à lancer.
pub(crate) fn spawn_blocking<F>(future: F) -> impl Future<Output = TaskHandle<F::Output>>
where
    F: Future + Send + 'static,
    F::Output: Send + Sync + 'static,
{
    spawn(future).map(|result| TaskHandle::from_future(std::future::ready(result)))
}
