//! `ls`.

use std::fs::Metadata;
use std::io;

use crate::job::{Job, Quoted, breathe, child, printable, reason};

/// Le code de retour quand un argument manque, comme ailleurs.
const MISSING: u8 = 2;

/// List files and the contents of directories, sorted by name.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct LsCommand {
    /// Include names that start with a dot.
    #[arg(short = 'a')]
    all: bool,

    /// Show type, access, size and modification time (UTC).
    #[arg(short = 'l')]
    long: bool,

    /// List one name per line.
    #[arg(short = '1')]
    one_per_line: bool,

    /// Files and directories to list (defaults to the current directory).
    #[arg(positional)]
    paths: Vec<String>,
}

crate::file_command!(LsCommand);

/// Un nom à lister ; ses métadonnées, si on les a.
struct Entry {
    name: String,
    meta: Option<Metadata>,
}

impl LsCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        let mut paths = self.paths.clone();
        if paths.is_empty() {
            paths.push(".".into());
        }
        paths.sort_unstable();
        let several = paths.len() > 1;

        let mut files = Vec::new();
        let mut directories = Vec::new();
        for path in paths {
            // Un lien vers un dossier le liste ; un lien rompu se liste
            // lui-même.
            let meta = job.path(&path).and_then(|full| {
                std::fs::metadata(&full).or_else(|_| std::fs::symlink_metadata(&full))
            });
            match meta {
                Ok(meta) if meta.is_dir() => directories.push(path),
                Ok(meta) => files.push(Entry {
                    name: path,
                    meta: Some(meta),
                }),
                Err(e) => {
                    let what = format!("cannot access {}: {}", Quoted(&path), reason(&e));
                    job.complain_with(MISSING, what);
                }
            }
        }

        let mut separate = !files.is_empty();
        self.show(job, &files).await?;
        for directory in directories {
            let Some(entries) = self.entries(job, &directory).await else {
                continue;
            };
            if several {
                let gap = if separate { "\n" } else { "" };
                let title = format!("{gap}{}:\n", printable(&directory));
                job.emit(title.as_bytes()).await?;
                separate = true;
            }
            self.show(job, &entries).await?;
        }
        Ok(())
    }

    /// Ce que le dossier contient, trié par nom ; `None` s'il ne s'ouvre pas.
    /// Ce qui ne se lit pas est dit, le reste est listé.
    async fn entries(&self, job: &mut Job, directory: &str) -> Option<Vec<Entry>> {
        let mut entries = Vec::new();
        let opened = job
            .path(directory)
            .and_then(|path| Ok((std::fs::read_dir(&path)?, path)));
        let (listed, path) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                let what = format!(
                    "cannot open directory {}: {}",
                    Quoted(directory),
                    reason(&e)
                );
                job.complain_with(MISSING, what);
                return None;
            }
        };
        for entry in listed {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    job.complain(format_args!(
                        "error reading {}: {}",
                        Quoted(directory),
                        reason(&e)
                    ));
                    break;
                }
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if self.all || !name.starts_with('.') {
                entries.push(self.entry(job, directory, name, || entry.metadata()));
            }
            if entries.len() % 64 == 63 {
                breathe().await;
            }
        }
        if self.all {
            let own = || std::fs::metadata(&path);
            entries.push(self.entry(job, directory, ".".into(), own));
            // La racine est son propre dossier parent.
            let parent = || {
                let path = path.canonicalize()?;
                std::fs::metadata(path.parent().unwrap_or(&path))
            };
            entries.push(self.entry(job, directory, "..".into(), parent));
        }
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Some(entries)
    }

    /// L'entrée `name`, avec ses métadonnées si elles seront montrées ; si
    /// elles ne se lisent pas, c'est dit.
    fn entry(
        &self,
        job: &mut Job,
        directory: &str,
        name: String,
        meta: impl FnOnce() -> io::Result<Metadata>,
    ) -> Entry {
        let meta = match self.long.then(meta).transpose() {
            Ok(meta) => meta,
            Err(e) => {
                let full = child(directory, &name);
                job.complain(format_args!(
                    "cannot access {}: {}",
                    Quoted(&full),
                    reason(&e)
                ));
                None
            }
        };
        Entry { name, meta }
    }

    async fn show(&self, job: &mut Job, entries: &[Entry]) -> io::Result<()> {
        let text = if self.long {
            long(entries)
        } else {
            let names: Vec<_> = entries.iter().map(|entry| printable(&entry.name)).collect();
            let width = job.columns().filter(|_| !self.one_per_line);
            columns(&names, width.unwrap_or(0))
        };
        for part in text.as_bytes().chunks(crate::job::CHUNK) {
            job.emit(part).await?;
        }
        Ok(())
    }
}

/// Une ligne par nom : type et accès, taille, date, nom.
fn long(entries: &[Entry]) -> String {
    let size = |entry: &Entry| {
        let known = entry.meta.as_ref().map(|meta| meta.len().to_string());
        known.unwrap_or_else(|| "?".into())
    };
    let width = entries.iter().map(|e| size(e).len()).max().unwrap_or(0);
    let rows: Vec<_> = entries
        .iter()
        .map(|entry| {
            let (access, date) = entry.meta.as_ref().map_or_else(
                || ("???".into(), format!("{:16}", "?")),
                |meta| (access(meta), modified(meta, "%Y-%m-%d %H:%M")),
            );
            let name = printable(&entry.name);
            format!("{access} {:>width$} {date} {name}\n", size(entry))
        })
        .collect();
    rows.concat()
}

/// `drw` : type, puis lecture et écriture. Silex n'a pas d'autres droits.
fn access(meta: &Metadata) -> String {
    let write = if meta.permissions().readonly() {
        '-'
    } else {
        'w'
    };
    format!("{}r{write}", Kind::of(meta).letter())
}

/// Range `names` en colonnes, de haut en bas, dans `width` caractères ; un
/// par ligne s'ils n'y tiennent pas à deux.
fn columns(names: &[String], width: usize) -> String {
    const GAP: usize = 2;
    let lengths: Vec<_> = names.iter().map(|name| name.chars().count()).collect();
    let cell = lengths.iter().max().map_or(GAP, |longest| longest + GAP);
    let across = ((width + GAP) / cell).max(1);
    let rows = names.len().div_ceil(across);
    let mut text = String::new();
    for row in 0..rows {
        let mut padding = 0;
        for (name, length) in names.iter().zip(&lengths).skip(row).step_by(rows) {
            text.extend(std::iter::repeat_n(' ', padding));
            text.push_str(name);
            padding = cell - length;
        }
        text.push('\n');
    }
    text
}

/// Le type d'un fichier.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Directory,
    File,
    Link,
    Other,
}

impl Kind {
    pub(crate) fn of(meta: &Metadata) -> Self {
        if meta.is_dir() {
            Self::Directory
        } else if meta.is_file() {
            Self::File
        } else if meta.is_symlink() {
            Self::Link
        } else {
            Self::Other
        }
    }

    const fn letter(self) -> char {
        match self {
            Self::Directory => 'd',
            Self::File => '-',
            Self::Link => 'l',
            Self::Other => '?',
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::File => "regular file",
            Self::Link => "symbolic link",
            Self::Other => "special file",
        }
    }
}

/// La date de modification en temps universel, écrite selon `format`.
pub(crate) fn modified(meta: &Metadata, format: &str) -> String {
    meta.modified()
        .ok()
        .and_then(|time| jiff::Timestamp::try_from(time).ok())
        .map_or_else(|| "?".into(), |time| time.strftime(format).to_string())
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn names_are_laid_out_down_then_across() {
        let names: Vec<String> = ["a", "bbb", "c", "d", "é"].map(Into::into).into();
        assert_eq!(columns(&names, 0), "a\nbbb\nc\nd\né\n");
        // Cinq caractères par case, la dernière sans son écart.
        assert_eq!(columns(&names, 13), "a    c    é\nbbb  d\n");
        assert_eq!(columns(&names, 12), "a    d\nbbb  é\nc\n");
        assert_eq!(columns(&names, 80), "a    bbb  c    d    é\n");
        assert_eq!(columns(&[], 80), "");
    }
}
