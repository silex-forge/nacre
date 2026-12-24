//! Processus sous Silex.
//!
//! Une commande externe est lancée par `std::process::Command` et attendue
//! sur un fil à part (`spawn_blocking`), le moteur tokio n'ayant qu'un fil.
//! Silex n'a ni groupes de processus ni `exec` : le groupe demandé est ignoré
//! et `exec` est simulé (le shell lance la commande, l'attend, puis sort avec
//! son code). Les tuyaux du shell vivent en mémoire, dans son processus : en
//! donner un bout à une commande externe attend les tuyaux du noyau.

use std::io::Write as _;
use std::process::{Command, Stdio};

use crate::{
    ExecutionResult, ShellFd,
    openfiles::{OpenFile, OpenFiles},
    processes::{ChildProcess, LaunchRequest},
};

pub(crate) type ProcessId = i32;

/// Ce que rend une commande externe à qui l'on donne un tuyau du shell.
pub(crate) const PIPES_AWAIT_KERNEL: &str = "tuyaux : attend le noyau";

/// Rend l'identifiant du processus courant.
#[must_use]
pub fn id() -> u32 {
    std::process::id()
}

/// Lance une commande externe.
///
/// # Arguments
///
/// * `command` - La commande à lancer.
pub(crate) fn spawn(command: LaunchRequest) -> std::io::Result<ChildProcess> {
    // `kill_on_drop` (faux pour un shell ordinaire) n'est pas tenu : la
    // commande survit au shell qui l'abandonne.
    let mut child = compose_std_command(command)?.spawn()?;
    let pid = ProcessId::try_from(child.id()).ok();

    let exited = async move {
        let status = tokio::task::spawn_blocking(move || child.wait())
            .await
            .map_err(std::io::Error::other)??;
        Ok(ExecutionResult::from(std::process::Output {
            status,
            stdout: vec![],
            stderr: vec![],
        }))
    };
    Ok(ChildProcess::from_future(exited).native_child(pid, None))
}

/// Remplace le shell par la commande, simulé : la lance, l'attend et sort avec
/// son code. Ne rend la main qu'en cas d'échec du lancement, avec la raison.
///
/// # Arguments
///
/// * `command` - La commande qui remplace le shell.
pub(crate) fn exec(command: LaunchRequest) -> std::io::Error {
    match compose_std_command(command).and_then(|mut command| command.status()) {
        Ok(status) => {
            // `exit` ne vide pas les tampons : ce que le shell a écrit avant
            // doit sortir.
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            std::process::exit(status.code().unwrap_or(1))
        }
        Err(err) => err,
    }
}

/// Compose la commande de `std::process` qui lance le processus.
fn compose_std_command(command: LaunchRequest) -> std::io::Result<Command> {
    let mut cmd = Command::new(command.program);
    // Le premier argument (`exec -a`) : Pyrite 0027.
    std::os::silex::process::CommandExt::arg0(&mut cmd, command.argv0);
    cmd.args(command.args);
    cmd.current_dir(command.working_dir);
    cmd.env_clear();
    cmd.envs(command.env);

    let mut open_files = command.open_files;
    cmd.stdin(take_stdio(&mut open_files, OpenFiles::STDIN_FD)?);
    cmd.stdout(take_stdio(&mut open_files, OpenFiles::STDOUT_FD)?);
    cmd.stderr(take_stdio(&mut open_files, OpenFiles::STDERR_FD)?);

    // Un processus Silex n'a que ses trois flux standard.
    if let Some((fd, _)) = open_files.iter_fds().next() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("descripteur {fd} : un processus Silex n'a que 0, 1 et 2"),
        ));
    }

    Ok(cmd)
}

/// Sort de `open_files` le fichier du flux standard `fd`, pour que le
/// processus l'ait comme ce flux : rien s'il est fermé.
fn take_stdio(open_files: &mut OpenFiles, fd: ShellFd) -> std::io::Result<Stdio> {
    match open_files.remove_fd(fd) {
        Some(file) => stdio_for(file),
        None => Ok(Stdio::null()),
    }
}

/// Rend le flux standard qu'aura un processus pour `file`.
fn stdio_for(file: OpenFile) -> std::io::Result<Stdio> {
    match file {
        // Comme sur les autres plateformes : l'entrée du shell est héritée, ses
        // sorties vont au flux du processus qui les reçoit (`>&2`).
        OpenFile::Stdin(_) => Ok(Stdio::inherit()),
        OpenFile::Stdout(s) => Ok(s.into()),
        OpenFile::Stderr(s) => Ok(s.into()),
        OpenFile::File(f) => Ok(f.try_clone()?.into()),
        // `/dev/null`, émulé par le shell : le flux nul de Silex.
        OpenFile::Stream(s) if s.is_null() => Ok(Stdio::null()),
        // Les tuyaux et flux du shell sont en mémoire : rien à donner au
        // processus avant les tuyaux du noyau.
        OpenFile::PipeReader(_) | OpenFile::PipeWriter(_) | OpenFile::Stream(_) => Err(
            std::io::Error::new(std::io::ErrorKind::Unsupported, PIPES_AWAIT_KERNEL),
        ),
    }
}
