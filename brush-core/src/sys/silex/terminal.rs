//! Terminal sous Silex.
//!
//! Le terminal d'un processus est la poignée `tty` que la std de Pyrite tient
//! (`std::os::silex::tty`) : un seul par processus, servi par le Terminal de
//! Jaspe (ou le faux terminal des scénarios), qui applique la discipline de
//! ligne. Les réglages, la taille et le groupe de premier plan passent par
//! lui ; le fichier donné ne sert qu'à vérifier qu'il s'agit bien du
//! terminal.

#![allow(
    clippy::incompatible_msrv,
    reason = "API de Silex, dans la std de Pyrite (1.96) seulement"
)]

use std::os::silex::tty::{self, Termios, When};

use crate::{error, openfiles, sys, terminal};

/// Réglages du terminal.
#[derive(Clone, Debug)]
pub struct Config {
    termios: Termios,
}

/// Le fichier doit être un flux du terminal.
fn check(file: &openfiles::OpenFile) -> Result<(), error::Error> {
    if file.is_terminal() {
        Ok(())
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "pas un terminal").into())
    }
}

impl Config {
    /// Lit les réglages du terminal dont `file` est un flux.
    ///
    /// # Arguments
    ///
    /// * `file` - Un flux du terminal.
    pub fn from_term(file: &openfiles::OpenFile) -> Result<Self, error::Error> {
        check(file)?;
        Ok(Self {
            termios: tty::attr()?,
        })
    }

    /// Applique ces réglages au terminal dont `file` est un flux.
    ///
    /// # Arguments
    ///
    /// * `file` - Un flux du terminal.
    pub fn apply_to_term(&self, file: &openfiles::OpenFile) -> Result<(), error::Error> {
        check(file)?;
        tty::set_attr(When::Now, &self.termios)?;
        Ok(())
    }

    /// Applique les réglages de haut niveau à cette configuration, sans
    /// toucher au terminal. Le mode brut est celui de `cfmakeraw` sur ce que
    /// la discipline de Silex connaît : ni traduction en entrée, ni sortie
    /// traitée, ni écho, ni lignes, ni signaux ; un octet par lecture.
    ///
    /// # Arguments
    ///
    /// * `settings` - Les réglages demandés.
    pub fn update(&mut self, settings: &terminal::Settings) {
        let t = &mut self.termios;
        if settings.raw_input {
            t.iflag &= !(tty::ICRNL | tty::INLCR | tty::IGNCR);
            t.oflag &= !tty::OPOST;
            t.lflag &= !(tty::ECHO | tty::ECHONL | tty::ICANON | tty::ISIG | tty::IEXTEN);
            t.cc[tty::VMIN] = 1;
            t.cc[tty::VTIME] = 0;
        }
        let mut set = |flags: &mut u32, bits: u32, on: Option<bool>| match on {
            Some(true) => *flags |= bits,
            Some(false) => *flags &= !bits,
            None => {}
        };
        set(&mut t.lflag, tty::ECHO, settings.echo_input);
        set(&mut t.lflag, tty::ICANON, settings.line_input);
        set(&mut t.lflag, tty::ISIG, settings.interrupt_signals);
        match settings.output_nl_as_nlcr {
            Some(true) => t.oflag |= tty::OPOST | tty::ONLCR,
            Some(false) => t.oflag &= !tty::ONLCR,
            None => {}
        }
    }
}

/// Le parent de ce processus : Silex ne le dit pas.
pub const fn get_parent_process_id() -> Option<sys::process::ProcessId> {
    None
}

/// Le groupe de ce processus au terminal.
pub fn get_process_group_id() -> Option<sys::process::ProcessId> {
    tty::group()
        .ok()
        .and_then(|g| sys::process::ProcessId::try_from(g).ok())
}

/// Le groupe de premier plan du terminal.
pub fn get_foreground_pid() -> Option<sys::process::ProcessId> {
    tty::foreground()
        .ok()
        .flatten()
        .and_then(|g| sys::process::ProcessId::try_from(g).ok())
}

/// Met le groupe `pid` au premier plan (meneur de session seul) : un
/// numéro de travail du shell devient le groupe que le terminal a donné à
/// ses processus ; un travail encore sans processus prendra le premier plan
/// avec son premier processus.
///
/// # Arguments
///
/// * `pid` - Le groupe, ou le numéro d'un travail.
pub fn move_to_foreground(pid: sys::process::ProcessId) -> Result<(), error::Error> {
    if sys::process::is_live_job(pid) {
        sys::process::job_to_foreground(pid)?;
        return Ok(());
    }
    let group = u32::try_from(pid)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "groupe négatif"))?;
    tty::set_foreground(group)?;
    Ok(())
}

/// Met le groupe de ce processus au premier plan, s'il a un terminal et le
/// mène ; sinon rien.
pub fn move_self_to_foreground() -> Result<(), std::io::Error> {
    // Une commande du premier plan ouvert vit encore (une étape suivante
    // qui n'a pas pu partir, `fg` dans un pipeline) : il est rendu à la
    // fin du pipeline. Dans un travail ou sous un premier plan fermé, il
    // n'est pas au shell de cette tâche (voir sys::silex::process).
    if !sys::process::shell_may_take_foreground() {
        return Ok(());
    }
    sys::process::no_job_wants_foreground();
    // Seul le meneur de la session change le premier plan.
    if tty::is_leader()
        && let Ok(group) = tty::group()
    {
        match tty::set_foreground(group) {
            Ok(()) => sys::process::restore_terminal(),
            Err(err) => tracing::warn!("the shell could not take the terminal back: {err}"),
        }
    }
    Ok(())
}

/// Le chemin du terminal : Silex n'a pas de `/dev/tty`.
pub const fn try_get_terminal_device_path() -> Option<std::path::PathBuf> {
    None
}

/// La largeur du terminal, en colonnes, si `file` en est un flux.
///
/// # Arguments
///
/// * `file` - Un flux.
pub fn get_columns(file: &openfiles::OpenFile) -> Option<usize> {
    if !file.is_terminal() {
        return None;
    }
    let size = tty::window_size().ok()?;
    (size.cols > 0).then_some(usize::from(size.cols))
}
