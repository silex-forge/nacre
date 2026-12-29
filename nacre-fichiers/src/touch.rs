//! `touch`.

use std::fs::OpenOptions;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::SystemTime;

use crate::job::{Job, Quoted, breathe, no_way_up, reason};

/// Create missing files, and set the modification time of the others to now.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct TouchCommand {
    /// Files to touch.
    #[arg(positional, required)]
    files: Vec<String>,
}

crate::file_command!(TouchCommand);

impl TouchCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        for file in &self.files {
            if let Err(why) = no_way_up(file) {
                job.complain(format_args!("refusing {}: {why}", Quoted(file)));
                continue;
            }
            let touched = job.path(file).and_then(|path| {
                // Le système peut lire `f/` comme le fichier `f`.
                if !file.ends_with('/') || path.is_dir() {
                    touch(&path)
                } else {
                    Err(ErrorKind::NotADirectory.into())
                }
            });
            if let Err(e) = touched {
                job.complain(format_args!(
                    "cannot touch {}: {}",
                    Quoted(file),
                    reason(&e)
                ));
            }
            breathe().await;
        }
        Ok(())
    }
}

/// `File exists` n'est jamais rendu : un fichier créé entre-temps est touché.
fn touch(path: &Path) -> io::Result<()> {
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Err(e) if matches!(e.kind(), ErrorKind::AlreadyExists | ErrorKind::IsADirectory) => {
            std::fs::File::open(path)?.set_modified(SystemTime::now())
        }
        made => made.map(drop),
    }
}
