//! Tâches sous Silex : sur le moteur tokio (un seul fil), comme pour wasm,
//! mais chaque tâche hérite du contexte de celle qui la lance (son travail
//! et son premier plan, voir [`super::process::Context`]) : l'étage d'un
//! pipeline qui tourne dans une tâche partage le premier plan du pipeline.
//! Un étage qui attend (un programme, une lecture, un lecteur) ou qui dure
//! n'est plus attendu par qui l'a lancé.

use std::sync::Arc;

use futures::FutureExt as _;
use tokio::sync::Notify;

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
        tokio::spawn(super::process::within(context, async move {
            let output = future.await;
            super::pipes::forget_task();
            output
        }))
        .map(|r| r.map_err(|err| error::ErrorKind::TaskError(Box::new(err)).into())),
    )
}

/// Lance `future`, qui peut bloquer son fil : sans autre fil pour lui, il
/// retiendrait l'appelant, donc la poignée n'est rendue qu'à sa fin, ou dès
/// qu'il attend ou qu'il dure (voir [`super::process::stage`]).
///
/// # Arguments
///
/// * `future` - Le futur à lancer.
#[allow(
    clippy::async_yields_async,
    reason = "la poignée de la tâche, que l'appelant attend à son tour"
)]
pub(crate) fn spawn_blocking<F>(future: F) -> impl Future<Output = TaskHandle<F::Output>>
where
    F: Future + Send + 'static,
    F::Output: Send + Sync + 'static,
{
    let released = Arc::new(Notify::new());
    let mut task = spawn(super::process::stage(Arc::clone(&released), future));
    async move {
        tokio::select! {
            biased;
            result = &mut task => TaskHandle::from_future(std::future::ready(result)),
            () = released.notified() => task,
        }
    }
}
