use std::io::Write;

use brush_core::{ExecutionResult, builtins, jobs, sys};

/// Gives the terminal's foreground back to the shell after a job has had it.
///
/// On Silex the job is given the terminal whether or not the shell is
/// interactive, so the shell takes it back on every path, a failing wait
/// included (on drop). Elsewhere, as before: an interactive shell alone
/// takes it back, and only once the wait has succeeded.
struct ShellForeground {
    interactive: bool,
    pending: bool,
}

impl ShellForeground {
    // ast-grep-ignore: platform-cfg-outside-sys
    const ALWAYS: bool = cfg!(target_os = "silex");

    const fn new(interactive: bool) -> Self {
        Self {
            interactive,
            pending: Self::ALWAYS,
        }
    }

    /// Gives the foreground back now, reporting a failure, once the wait
    /// for the job has ended with `waited`.
    fn give_back<T>(
        mut self,
        waited: Result<T, brush_core::Error>,
    ) -> Result<T, brush_core::Error> {
        self.pending = false;
        if Self::ALWAYS {
            sys::terminal::move_self_to_foreground()?;
            return waited;
        }
        let result = waited?;
        if self.interactive {
            sys::terminal::move_self_to_foreground()?;
        }
        Ok(result)
    }
}

impl Drop for ShellForeground {
    fn drop(&mut self) {
        if self.pending {
            let _ = sys::terminal::move_self_to_foreground();
        }
    }
}

/// Move a specified job to the foreground.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct FgCommand {
    /// Job spec for the job to move to the foreground; if not specified, the current job is moved.
    #[arg(positional)]
    job_spec: Option<String>,
}

brush_winnow_args_adapter::impl_parse_args!(FgCommand);

impl<SE: brush_core::ShellExtensions> builtins::Builtin<SE> for FgCommand {
    type Error = brush_core::Error;

    async fn execute(
        self,
        context: brush_core::ExecutionContext<'_, SE>,
    ) -> Result<brush_core::ExecutionResult, Self::Error> {
        let mut stdout = context.stdout();

        // Read interactive option before taking mutable borrow on jobs
        let is_interactive = context.shell.options().interactive;

        if let Some(job_spec) = &self.job_spec {
            if let Some(job) = context.shell.jobs_mut().resolve_job_spec(job_spec) {
                let restore = ShellForeground::new(is_interactive);
                job.move_to_foreground()?;
                writeln!(stdout, "{}", job.command_line)?;

                let result = restore.give_back(job.wait().await)?;

                if matches!(job.state, jobs::JobState::Stopped) {
                    // N.B. We use the '\r' to overwrite any ^Z output.
                    let formatted = job.to_string();
                    writeln!(context.stderr(), "\r{formatted}")?;
                }

                Ok(result)
            } else {
                writeln!(
                    context.stderr(),
                    "{}: {}: no such job",
                    context.command_name,
                    job_spec
                )?;
                Ok(ExecutionResult::general_error())
            }
        } else {
            if let Some(job) = context.shell.jobs_mut().current_job_mut() {
                let restore = ShellForeground::new(is_interactive);
                job.move_to_foreground()?;
                writeln!(stdout, "{}", job.command_line)?;

                let result = restore.give_back(job.wait().await)?;

                if matches!(job.state, jobs::JobState::Stopped) {
                    // N.B. We use the '\r' to overwrite any ^Z output.
                    let formatted = job.to_string();
                    writeln!(context.stderr(), "\r{formatted}")?;
                }

                Ok(result)
            } else {
                writeln!(context.stderr(), "{}: no current job", context.command_name)?;
                Ok(ExecutionResult::general_error())
            }
        }
    }
}
