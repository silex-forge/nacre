//! `stat`.

use std::io;

use crate::job::{Job, Quoted, printable, reason};
use crate::ls::{Kind, modified};

/// Display the type, size, access and modification time of files.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct StatCommand {
    /// Files to describe.
    #[arg(positional, required)]
    files: Vec<String>,
}

crate::file_command!(StatCommand);

impl StatCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        for file in &self.files {
            let meta = match job.path(file).and_then(std::fs::symlink_metadata) {
                Ok(meta) => meta,
                Err(e) => {
                    job.complain(format_args!(
                        "cannot access {}: {}",
                        Quoted(file),
                        reason(&e)
                    ));
                    continue;
                }
            };
            let access = if meta.permissions().readonly() {
                "read-only"
            } else {
                "read-write"
            };
            let text = format!(
                "  File: {}\n  Type: {}\n  Size: {}\nAccess: {access}\nModify: {}\n",
                printable(file),
                Kind::of(&meta).name(),
                meta.len(),
                modified(&meta, "%Y-%m-%d %H:%M:%S UTC"),
            );
            job.emit(text.as_bytes()).await?;
        }
        Ok(())
    }
}
