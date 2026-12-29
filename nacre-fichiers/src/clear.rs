//! `clear`.

use std::io;

use crate::job::Job;

/// Clear the terminal screen.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct ClearCommand {}

crate::file_command!(ClearCommand);

impl ClearCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        // Curseur en haut, écran effacé, puis les lignes défilées.
        job.emit(b"\x1b[H\x1b[2J\x1b[3J").await
    }
}
