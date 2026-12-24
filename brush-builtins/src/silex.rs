//! Commandes intégrées propres à Silex.
//!
//! `suspend` et `ulimit` demandent l'arrêt d'un processus et des limites de
//! ressources que le noyau n'offre pas encore : elles le disent et échouent.
//! (`kill` est celui de brush, vers les enfants et travaux du shell, par le
//! terminal : voir brush-core, `sys::silex::signal` ; `umask` est celui de
//! brush, sur un masque gardé sans effet : voir umask.rs.)

use brush_core::{ExecutionResult, builtins};
use std::io::Write;

/// Une commande intégrée que Silex ne permet pas encore.
#[derive(winnow_args::Args)]
#[arg(
    unknown_flags = "value",
    disable_help_short,
    disable_version_flag,
    disable_help_subcommand
)]
pub(crate) struct AbsentCommand {
    #[arg(positional, double_dash = "preserve")]
    _args: Vec<String>,
}

brush_winnow_args_adapter::impl_parse_args!(AbsentCommand);

/// Ce qui manque à Silex pour la commande `name`.
fn missing(name: &str) -> &'static str {
    match name {
        "ulimit" => "pas de limites de ressources dans le noyau",
        _ => "pas d'arrêt de processus dans le noyau",
    }
}

impl<SE: brush_core::ShellExtensions> builtins::Builtin<SE> for AbsentCommand {
    type Error = brush_core::Error;

    async fn execute(
        self,
        context: brush_core::ExecutionContext<'_, SE>,
    ) -> Result<ExecutionResult, Self::Error> {
        writeln!(
            context.stderr(),
            "{}: pas encore sous Silex ({})",
            context.command_name,
            missing(&context.command_name)
        )?;
        Ok(ExecutionResult::general_error())
    }
}
