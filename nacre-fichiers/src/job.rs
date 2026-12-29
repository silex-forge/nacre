//! Ce que toutes les commandes partagent : leurs flux, leur dossier courant,
//! leur code de retour, et la façon de rendre la main au shell.
//!
//! Sous Silex le shell n'a qu'un fil : une commande qui dure doit laisser
//! tourner les autres étages du tube et entendre `^C`. Toute écriture passe
//! donc par [`Job::emit`], et toute boucle par [`breathe`].

use std::fmt::{Display, Write as _};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use brush_core::openfiles::{OpenFile, OpenFiles};
use brush_core::{ExecutionContext, ExecutionExitCode, ExecutionResult, ShellExtensions};

use crate::source::Source;

/// Ce qui se lit et s'écrit d'un coup.
pub(crate) const CHUNK: usize = 16 * 1024;

/// Une commande de fichiers en cours.
pub(crate) struct Job {
    name: String,
    cwd: PathBuf,
    stdin: Option<OpenFile>,
    stdout: Option<OpenFile>,
    stderr: Option<OpenFile>,
    status: u8,
    /// La copie commencée et pas finie : dite à la fin, `^C` compris.
    incomplete: Option<String>,
}

impl Job {
    /// Prend au contexte ce dont la commande a besoin.
    pub(crate) fn new<SE: ShellExtensions>(context: &ExecutionContext<'_, SE>) -> Self {
        Self {
            name: context.command_name.clone(),
            cwd: context.shell.working_dir().to_path_buf(),
            stdin: context.try_fd(OpenFiles::STDIN_FD),
            stdout: context.try_fd(OpenFiles::STDOUT_FD),
            stderr: context.try_fd(OpenFiles::STDERR_FD),
            status: 0,
            incomplete: None,
        }
    }

    /// Une commande sans flux, dans `cwd`, pour les essais.
    #[cfg(test)]
    pub(crate) fn silent(cwd: &Path) -> Self {
        Self {
            name: "essai".into(),
            cwd: cwd.to_path_buf(),
            stdin: None,
            stdout: None,
            stderr: None,
            status: 0,
            incomplete: None,
        }
    }

    /// Mène `work` à sa fin, ou jusqu'à `^C`, et rend le code de la commande.
    /// Une erreur de `work` est une erreur d'écriture sur la sortie : les
    /// autres sont dites par [`Self::complain`] au fur et à mesure.
    pub(crate) async fn finish(
        mut self,
        work: impl AsyncFnOnce(&mut Self) -> io::Result<()>,
    ) -> ExecutionResult {
        let outcome = tokio::select! {
            biased;
            // D'abord : `^C` est attendu avant que le travail commence.
            _ = brush_core::sys::signal::await_ctrl_c() => Err(ErrorKind::Interrupted.into()),
            done = work(&mut self) => done,
        };
        if let Some(name) = self.incomplete.take() {
            self.complain(format_args!("incomplete copy left at {}", Quoted(&name)));
        }
        let outcome = outcome.and_then(|()| match &mut self.stdout {
            Some(out) => out.flush(),
            None => Ok(()),
        });
        match outcome {
            Ok(()) => ExecutionResult::new(self.status),
            Err(e) if e.kind() == ErrorKind::Interrupted => ExecutionExitCode::Interrupted.into(),
            Err(e) if e.kind() == ErrorKind::BrokenPipe => ExecutionExitCode::BrokenPipe.into(),
            Err(e) => {
                self.complain(format_args!("write error: {}", reason(&e)));
                ExecutionResult::new(self.status)
            }
        }
    }

    /// Le chemin absolu de l'argument `arg` ; vide, il n'est le nom de rien.
    pub(crate) fn path(&self, arg: &str) -> io::Result<PathBuf> {
        if arg.is_empty() {
            Err(ErrorKind::NotFound.into())
        } else {
            Ok(self.cwd.join(arg))
        }
    }

    /// La copie `name` commence.
    pub(crate) fn copy_begins(&mut self, name: &str) {
        self.incomplete = Some(name.to_owned());
    }

    /// La copie commencée est complète.
    pub(crate) fn copy_is_whole(&mut self) {
        self.incomplete = None;
    }

    /// Dit une erreur, et retient l'échec.
    pub(crate) fn complain(&mut self, what: impl Display) {
        self.complain_with(1, what);
    }

    /// Dit une erreur, avec le code de retour qu'elle vaut.
    pub(crate) fn complain_with(&mut self, status: u8, what: impl Display) {
        self.status = self.status.max(status);
        if let Some(err) = &mut self.stderr {
            // Sans sortie d'erreur, le code de retour la dit encore.
            let _ = writeln!(err, "{}: {what}", self.name);
        }
    }

    /// Écrit sur la sortie, et laisse le lecteur suivre.
    pub(crate) async fn emit(&mut self, bytes: &[u8]) -> io::Result<()> {
        match &mut self.stdout {
            Some(out) => out.write_all(bytes)?,
            None => return Err(io::Error::other("Bad file descriptor")),
        }
        breathe().await;
        Ok(())
    }

    /// Lit la suite de `source` ; `None` si elle ne se lit pas, ce qui est
    /// dit après `context`. Seul `^C` est une erreur.
    pub(crate) async fn read(
        &mut self,
        source: &mut Source,
        buf: &mut [u8],
        context: &str,
    ) -> io::Result<Option<usize>> {
        match source.read(buf).await {
            Ok(count) => Ok(Some(count)),
            Err(e) if e.kind() == ErrorKind::Interrupted => Err(e),
            Err(e) => {
                self.complain(format_args!("{context}: {}", reason(&e)));
                Ok(None)
            }
        }
    }

    /// La largeur du terminal où va la sortie, si elle y va.
    pub(crate) fn columns(&self) -> Option<usize> {
        let out = self.stdout.as_ref().filter(|out| out.is_terminal())?;
        Some(brush_core::sys::terminal::get_columns(out).unwrap_or(80))
    }

    /// Ouvre l'argument `arg` en lecture ; `-` est l'entrée de la commande.
    pub(crate) fn open(&self, arg: &str) -> io::Result<Source> {
        if arg == "-" {
            let input = self
                .stdin
                .clone()
                .ok_or_else(|| io::Error::other("Bad file descriptor"))?;
            return Source::input(input, self.stderr.clone());
        }
        Source::file(std::fs::File::open(self.path(arg)?)?)
    }
}

/// Laisse partir ce qui est écrit, tourner les autres tâches du shell, et
/// arriver `^C`.
pub(crate) async fn breathe() {
    brush_core::sys::poll::wait_for_output().await;
    tokio::task::yield_now().await;
}

/// La cause d'une erreur, dans les mêmes mots sur tous les systèmes.
pub(crate) fn reason(e: &io::Error) -> String {
    match e.kind() {
        ErrorKind::NotFound => "No such file or directory",
        ErrorKind::PermissionDenied => "Permission denied",
        ErrorKind::AlreadyExists => "File exists",
        ErrorKind::NotADirectory => "Not a directory",
        ErrorKind::IsADirectory => "Is a directory",
        ErrorKind::DirectoryNotEmpty => "Directory not empty",
        ErrorKind::ReadOnlyFilesystem => "Read-only file system",
        ErrorKind::StorageFull => "No space left on device",
        ErrorKind::QuotaExceeded => "Disk quota exceeded",
        ErrorKind::FileTooLarge => "File too large",
        ErrorKind::CrossesDevices => "Invalid cross-device link",
        ErrorKind::InvalidFilename => "File name too long or not valid",
        ErrorKind::OutOfMemory => "Cannot allocate memory",
        ErrorKind::Unsupported => "Operation not supported",
        ErrorKind::UnexpectedEof => "Unexpected end of file",
        _ => return printable(&e.to_string()),
    }
    .into()
}

/// `text` sans caractère de commande : un nom de fichier ne doit pas piloter
/// le terminal.
pub(crate) fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Un nom entre guillemets simples, pour un message.
pub(crate) struct Quoted<'a>(pub(crate) &'a str);

impl Display for Quoted<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_char('\'')?;
        f.write_str(&printable(self.0))?;
        f.write_char('\'')
    }
}

/// Le nom de `name` dans le dossier `dir`, tel que l'utilisateur l'écrirait.
pub(crate) fn child(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Le dernier élément d'un argument, sans ses `/` de fin ; vide pour `/`.
pub(crate) fn last_part(arg: &str) -> &str {
    arg.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// Ce qu'un chemin désigne. Un lien n'est pas suivi : il est lui-même.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum What {
    Absent,
    File,
    Directory,
    Link,
    Other,
}

impl What {
    /// Une erreur autre que l'absence est rendue : ce qu'on ne peut classer
    /// ne passe pas pour absent.
    pub(crate) fn at(path: &Path) -> io::Result<Self> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_symlink() => Ok(Self::Link),
            Ok(meta) if meta.is_dir() => Ok(Self::Directory),
            Ok(meta) if meta.is_file() => Ok(Self::File),
            Ok(_) => Ok(Self::Other),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::Absent),
            Err(e) => Err(e),
        }
    }
}

/// `arg` peut nommer un fichier (`kind`) à créer ou supprimer, à ne regarder
/// que son écriture ; sinon la raison. Selon le système, un nom vide est le
/// dossier courant, et `f/` le fichier `f` : rien de cela ne doit l'atteindre.
pub(crate) fn ordinary_name(arg: &str, kind: &str) -> Result<(), String> {
    no_way_up(arg)?;
    match last_part(arg) {
        _ if arg.is_empty() => Err("empty name".into()),
        "." => Err(format!("not a {kind} name")),
        _ if arg.ends_with('/') => Err("the name ends with '/'".into()),
        _ => Ok(()),
    }
}

/// `arg` ne remonte nulle part. Selon le système, `absent/../f` est `f`, que
/// `absent` existe ou non : la commande toucherait un autre fichier que celui
/// qui est écrit.
pub(crate) fn no_way_up(arg: &str) -> Result<(), String> {
    if arg.split('/').any(|part| part == "..") {
        Err("the name contains '..'".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[cfg(unix)]
    use super::*;

    /// Un `^C` qui arrive pendant le tout premier passage de la commande,
    /// avant qu'elle ait rendu la main, l'arrête aussi ; la copie en cours est
    /// dite incomplète.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_interrupt_during_the_first_step_is_heard() {
        let dir = tempfile::tempdir().unwrap();
        let said = dir.path().join("dit");
        let mut job = Job::silent(dir.path());
        job.stderr = Some(std::fs::File::create(&said).unwrap().into());
        let work = job.finish(async |job| {
            job.copy_begins("b");
            let own = std::process::id().to_string();
            let sent = std::process::Command::new("kill")
                .args(["-INT", &own])
                .status()?;
            assert!(sent.success());
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        let ended = tokio::time::timeout(std::time::Duration::from_secs(10), work);
        assert_eq!(u8::from(ended.await.unwrap().exit_code), 130);
        let said = std::fs::read_to_string(said).unwrap();
        assert_eq!(said, "essai: incomplete copy left at 'b'\n");
    }
}
