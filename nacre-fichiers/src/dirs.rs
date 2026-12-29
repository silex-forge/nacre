//! `mkdir` et `rmdir`.

use std::io;

use crate::job::{Job, Quoted, breathe, ordinary_name, reason};

/// Create directories.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct MkdirCommand {
    /// Create missing parent directories, and accept existing ones.
    #[arg(short = 'p')]
    parents: bool,

    /// Directories to create.
    #[arg(positional, required)]
    directories: Vec<String>,
}

crate::file_command!(MkdirCommand);

impl MkdirCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        for directory in &self.directories {
            let made = job.path(directory).and_then(|path| {
                std::fs::DirBuilder::new()
                    .recursive(self.parents)
                    .create(path)
            });
            if let Err(e) = made {
                job.complain(format_args!(
                    "cannot create directory {}: {}",
                    Quoted(directory),
                    reason(&e)
                ));
            }
            breathe().await;
        }
        Ok(())
    }
}

/// Remove empty directories.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct RmdirCommand {
    /// Directories to remove.
    #[arg(positional, required)]
    directories: Vec<String>,
}

crate::file_command!(RmdirCommand);

impl RmdirCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        for directory in &self.directories {
            // `d/` est bien le dossier `d`.
            let bare = directory.trim_end_matches('/');
            let name = if bare.is_empty() { directory } else { bare };
            if let Err(why) = ordinary_name(name, "directory") {
                job.complain(format_args!("refusing {}: {why}", Quoted(directory)));
                continue;
            }
            if let Err(e) = job.path(directory).and_then(std::fs::remove_dir) {
                job.complain(format_args!(
                    "failed to remove {}: {}",
                    Quoted(directory),
                    reason(&e)
                ));
            }
            breathe().await;
        }
        Ok(())
    }
}
