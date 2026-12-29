//! `cat`.

use std::io;

use crate::job::{CHUNK, Job, printable, reason};
use crate::source::Source;

/// Write the contents of files to standard output, one after the other.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct CatCommand {
    /// Files to write; `-`, or none, is standard input.
    #[arg(positional)]
    files: Vec<String>,
}

crate::file_command!(CatCommand);

impl CatCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        for file in or_stdin(self.files) {
            let shown = shown(&file);
            match job.open(&file) {
                Ok(mut source) => copy(job, &mut source, &shown).await?,
                Err(e) => job.complain(format_args!("{shown}: {}", reason(&e))),
            }
        }
        Ok(())
    }
}

async fn copy(job: &mut Job, source: &mut Source, shown: &str) -> io::Result<()> {
    let mut buf = vec![0; CHUNK];
    while let Some(count) = job.read(source, &mut buf, shown).await?
        && count > 0
    {
        job.emit(buf.get(..count).unwrap_or_default()).await?;
    }
    Ok(())
}

/// Les fichiers à lire ; aucun : l'entrée.
pub(crate) fn or_stdin(files: Vec<String>) -> Vec<String> {
    if files.is_empty() {
        vec!["-".into()]
    } else {
        files
    }
}

/// Le nom d'un fichier dans un message.
pub(crate) fn shown(file: &str) -> String {
    if file.is_empty() {
        "''".into()
    } else {
        printable(file)
    }
}
