//! Commandes de fichiers de Nacre : `ls`, `cat`, `cp`… intégrées au shell.
//!
//! Le shell d'une fenêtre de Silex n'a que son terminal et les fichiers : il
//! ne lance aucun programme. Les commandes de fichiers sont donc des
//! commandes intégrées, écrites ici en Rust pur sur `std::fs`, avec les
//! seules options utiles. Elles s'arrêtent par `^C` et laissent tourner les
//! autres étages d'un tube (voir `job.rs`).
//!
//! Les textes d'aide et les messages sont en anglais, comme ceux de brush.

#![allow(
    clippy::unused_async_trait_impl,
    reason = "les commandes intégrées ont une méthode `execute` asynchrone par contrat"
)]

mod job;
mod source;

mod cat;
mod clear;
mod copy;
mod dirs;
mod lines;
mod ls;
mod rm;
mod stat;
mod touch;
mod wc;

use brush_core::ShellExtensions;
use brush_core::builtins::Registration;

/// Fait d'un type à lui une commande intégrée : ses arguments sont ceux que
/// `winnow_args` en tire, et son travail la méthode `run`.
macro_rules! file_command {
    ($command:ty) => {
        brush_winnow_args_adapter::impl_parse_args!($command);

        impl<SE: brush_core::ShellExtensions> brush_core::builtins::Builtin<SE> for $command {
            type Error = brush_core::Error;

            async fn execute(
                self,
                context: brush_core::ExecutionContext<'_, SE>,
            ) -> Result<brush_core::ExecutionResult, Self::Error> {
                let job = $crate::job::Job::new(&context);
                Ok(job.finish(async |job| self.run(job).await).await)
            }
        }
    };
}
pub(crate) use file_command;

/// Rend les commandes de fichiers, par nom.
pub fn file_builtins<SE: ShellExtensions>() -> Vec<(&'static str, Registration<SE>)> {
    vec![
        ("cat", Registration::of::<cat::CatCommand>()),
        ("clear", Registration::of::<clear::ClearCommand>()),
        ("cp", Registration::of::<copy::CpCommand>()),
        ("head", Registration::of::<lines::HeadCommand>()),
        ("ls", Registration::of::<ls::LsCommand>()),
        ("mkdir", Registration::of::<dirs::MkdirCommand>()),
        ("mv", Registration::of::<copy::MvCommand>()),
        ("rm", Registration::of::<rm::RmCommand>()),
        ("rmdir", Registration::of::<dirs::RmdirCommand>()),
        ("stat", Registration::of::<stat::StatCommand>()),
        ("tail", Registration::of::<lines::TailCommand>()),
        ("touch", Registration::of::<touch::TouchCommand>()),
        ("wc", Registration::of::<wc::WcCommand>()),
    ]
}
