//! `cp` et `mv`, pour un seul fichier ordinaire et sans rien remplacer.
//!
//! Tout est vérifié avant de toucher à quoi que ce soit : les noms d'abord,
//! tels qu'ils sont écrits, puis ce qu'ils désignent, sans suivre de lien. Une
//! destination qui existe est refusée ; `cp` crée la sienne neuve. Rien n'est
//! jamais effacé : une copie qui n'aboutit pas reste, et c'est dit.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};

use crate::job::{
    CHUNK, Job, Quoted, What, breathe, child, last_part, no_way_up, ordinary_name, reason,
};
use crate::source::Source;

/// Copy a file. An existing file is never replaced.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct CpCommand {
    /// Not supported yet: only one file is copied.
    #[arg(short = 'r', short_alias = 'R')]
    recursive: bool,

    /// The file to copy, then its new name or an existing directory.
    #[arg(positional, required)]
    paths: Vec<String>,
}

crate::file_command!(CpCommand);

/// Move or rename a file. An existing file is never replaced.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct MvCommand {
    /// The file to move, then its new name or an existing directory.
    #[arg(positional, required)]
    paths: Vec<String>,
}

crate::file_command!(MvCommand);

/// Un chemin, et le nom que l'utilisateur lui donne.
struct Named {
    path: PathBuf,
    name: String,
}

impl Named {
    fn new(job: &Job, name: String) -> io::Result<Self> {
        let path = job.path(&name)?;
        Ok(Self { path, name })
    }
}

/// Rend le fichier à prendre et le nom, libre, où il va ; sinon la raison du
/// refus. Rien n'est changé.
fn places(job: &Job, mut paths: Vec<String>) -> Result<(Named, Named), String> {
    if let Some(extra) = paths.get(2) {
        return Err(format!(
            "one file at a time: extra operand {}",
            Quoted(extra)
        ));
    }
    let to = paths.pop().unwrap_or_default();
    let Some(from) = paths.pop() else {
        return Err(format!("missing destination after {}", Quoted(&to)));
    };
    let refused = |name: &str, why: &str| format!("refusing {}: {why}", Quoted(name));
    let access =
        |name: &str, e: &io::Error| format!("cannot access {}: {}", Quoted(name), reason(e));
    let named = |name: &str| Named::new(job, name.to_owned()).map_err(|e| access(name, &e));
    let what = |named: &Named| What::at(&named.path).map_err(|e| access(&named.name, &e));

    // Les noms tels qu'ils sont écrits : le système peut lire autrement une
    // barre finale ou un nom vide.
    ordinary_name(&from, "file").map_err(|why| refused(&from, &why))?;
    if to.is_empty() {
        return Err(refused(&to, "empty name"));
    }
    no_way_up(&to).map_err(|why| refused(&to, &why))?;

    let from = named(&from)?;
    match what(&from)? {
        What::File => {}
        What::Absent => return Err(access(&from.name, &ErrorKind::NotFound.into())),
        What::Directory => {
            return Err(format!(
                "{} is a directory: not supported yet",
                Quoted(&from.name)
            ));
        }
        What::Link | What::Other => {
            return Err(format!("{} is not a regular file", Quoted(&from.name)));
        }
    }

    // Une fin en `/` ou `/.` promet un dossier ; sans elle, un lien vers un
    // dossier reste un lien.
    let mut bare = to.as_str();
    while let Some(shorter) = bare.strip_suffix('/').or_else(|| bare.strip_suffix("/.")) {
        bare = shorter;
    }
    let promised = bare.len() < to.len();
    if bare.is_empty() {
        bare = "/";
    }
    let to = if what(&named(bare)?)? == What::Directory {
        named(&child(&to, last_part(&from.name)))?
    } else if promised {
        return Err(refused(&to, "not an existing directory"));
    } else {
        named(&to)?
    };
    if what(&to)? == What::Absent {
        Ok((from, to))
    } else {
        Err(cannot_create(&to, &ErrorKind::AlreadyExists.into()))
    }
}

fn cannot_create(to: &Named, e: &io::Error) -> String {
    format!("cannot create {}: {}", Quoted(&to.name), reason(e))
}

impl MvCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        match places(job, self.paths) {
            Ok((from, to)) => {
                if let Err(e) = std::fs::rename(&from.path, &to.path) {
                    job.complain(format_args!(
                        "cannot move {} to {}: {}",
                        Quoted(&from.name),
                        Quoted(&to.name),
                        reason(&e)
                    ));
                }
            }
            Err(why) => job.complain(why),
        }
        breathe().await;
        Ok(())
    }
}

impl CpCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        if self.recursive {
            job.complain("-r is not supported yet");
            return Ok(());
        }
        match places(job, self.paths) {
            Ok((from, to)) => match File::open(&from.path) {
                Ok(file) => copy(job, &file, &from, &to).await?,
                Err(e) => job.complain(format_args!(
                    "cannot open {}: {}",
                    Quoted(&from.name),
                    reason(&e)
                )),
            },
            Err(why) => job.complain(why),
        }
        Ok(())
    }
}

/// Copie `file`, le fichier `from`, dans le fichier neuf `to`. Une copie qui
/// n'aboutit pas reste là, et c'est dit : l'effacer par son nom pourrait
/// effacer ce qu'un autre programme y aurait mis. Seul `^C` est une erreur.
async fn copy(job: &mut Job, file: &File, from: &Named, to: &Named) -> io::Result<()> {
    let size = match size_of(file) {
        Ok(Some(size)) => size,
        Ok(None) => {
            job.complain(format_args!(
                "cannot copy {}: its size is not known",
                Quoted(&from.name)
            ));
            return Ok(());
        }
        Err(e) => {
            job.complain(format_args!(
                "error reading {}: {}",
                Quoted(&from.name),
                reason(&e)
            ));
            return Ok(());
        }
    };
    let mut made = match create(file, &to.path) {
        Ok(made) => made,
        Err(e) => {
            job.complain(cannot_create(to, &e));
            return Ok(());
        }
    };
    job.copy_begins(&to.name);
    if fill(job, file, size, &mut made, from, to).await? {
        job.copy_is_whole();
    }
    Ok(())
}

/// Crée `path`, qui ne doit pas exister, avec les droits de `source` que le
/// système laisse donner.
fn create(source: &File, path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)] // ast-grep-ignore: platform-cfg-outside-sys
    {
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
        options.mode(source.metadata()?.mode() & 0o777);
    }
    #[cfg(not(unix))] // ast-grep-ignore: platform-cfg-outside-sys
    let _ = source;
    options.open(path)
}

/// La taille d'un fichier ordinaire ; `None` si le système le dit vide alors
/// qu'il se lit.
fn size_of(mut file: &File) -> io::Result<Option<u64>> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let known = meta.len() > 0 || file.read(&mut [0])? == 0;
    Ok(known.then_some(meta.len()))
}

/// Écrit dans `made` les `size` octets de `file`, par morceaux, sans figer le
/// shell. Rend `false` après une erreur, qui est dite ; une source qui finit
/// avant sa taille en est une.
async fn fill(
    job: &mut Job,
    file: &File,
    size: u64,
    made: &mut File,
    from: &Named,
    to: &Named,
) -> io::Result<bool> {
    let context = format!("error reading {}", Quoted(&from.name));
    let mut source = match file.try_clone().and_then(Source::file) {
        Ok(source) => source,
        Err(e) => {
            job.complain(format_args!("{context}: {}", reason(&e)));
            return Ok(false);
        }
    };
    let mut copied = 0;
    let mut buf = vec![0; CHUNK];
    while copied < size {
        let Some(count) = job.read(&mut source, &mut buf, &context).await? else {
            return Ok(false);
        };
        if count == 0 {
            let short = io::Error::from(ErrorKind::UnexpectedEof);
            job.complain(format_args!("{context}: {}", reason(&short)));
            return Ok(false);
        }
        if let Err(e) = made.write_all(buf.get(..count).unwrap_or_default()) {
            job.complain(format_args!(
                "error writing {}: {}",
                Quoted(&to.name),
                reason(&e)
            ));
            return Ok(false);
        }
        copied += count as u64;
    }
    Ok(true)
}
