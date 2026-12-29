//! `rm`, pour les fichiers ordinaires.

use std::io::{self, ErrorKind};

use crate::job::{Job, Quoted, What, breathe, ordinary_name, reason};

/// Remove regular files.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct RmCommand {
    /// Ignore missing files.
    #[arg(short = 'f')]
    force: bool,

    /// Not supported yet: only files are removed.
    #[arg(short = 'r', short_alias = 'R')]
    recursive: bool,

    /// Files to remove.
    #[arg(positional)]
    files: Vec<String>,
}

crate::file_command!(RmCommand);

impl RmCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        if self.recursive {
            job.complain("-r is not supported yet");
            return Ok(());
        }
        if self.files.is_empty() && !self.force {
            job.complain("missing operand");
        }
        for file in &self.files {
            // Le nom tel qu'il est écrit : le système peut lire autrement une
            // barre finale ou un nom vide.
            if let Err(why) = ordinary_name(file, "file") {
                job.complain(format_args!("refusing {}: {why}", Quoted(file)));
                continue;
            }
            match remove(job, file) {
                Err(e) if self.force && e.kind() == ErrorKind::NotFound => {}
                Err(e) => job.complain(format_args!(
                    "cannot remove {}: {}",
                    Quoted(file),
                    reason(&e)
                )),
                Ok(()) => {}
            }
            breathe().await;
        }
        Ok(())
    }
}

fn remove(job: &Job, file: &str) -> io::Result<()> {
    let path = job.path(file)?;
    match What::at(&path)? {
        What::Absent => Err(ErrorKind::NotFound.into()),
        What::File => std::fs::remove_file(path),
        What::Directory => Err(ErrorKind::IsADirectory.into()),
        What::Link | What::Other => Err(io::Error::other("not a regular file")),
    }
}
