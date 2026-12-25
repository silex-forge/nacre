//! Utilisateurs sous Silex, simulés.
//!
//! Silex n'a pas encore d'utilisateurs au sens d'Unix : un seul compte, sans
//! droits de super-utilisateur, d'identifiants 1000. Le nom vient de `$USER`
//! s'il est donné, sinon « silex ».

use crate::error;
use std::path::PathBuf;

/// Identifiant simulé de l'utilisateur et de son groupe.
const ID: u32 = 1000;

/// Nom donné quand `$USER` ne l'est pas.
const DEFAULT_NAME: &str = "silex";

fn current_name() -> String {
    std::env::var("USER")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| DEFAULT_NAME.to_owned())
}

pub(crate) fn get_user_home_dir(username: &str) -> Option<PathBuf> {
    if username == current_name() {
        get_current_user_home_dir()
    } else {
        None
    }
}

pub(crate) fn get_current_user_home_dir() -> Option<PathBuf> {
    std::env::home_dir()
}

/// Le shell de l'utilisateur : nacre, par son nom dans l'image de démarrage
/// (Silex n'a pas de `/bin`) ; `$SHELL -c …` le retrouve là.
#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) fn get_current_user_default_shell() -> Option<PathBuf> {
    Some(PathBuf::from("nacre"))
}

pub(crate) const fn is_root() -> bool {
    false
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) const fn get_current_uid() -> Result<u32, error::Error> {
    Ok(ID)
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) const fn get_current_gid() -> Result<u32, error::Error> {
    Ok(ID)
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) const fn get_effective_uid() -> Result<u32, error::Error> {
    Ok(ID)
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) const fn get_effective_gid() -> Result<u32, error::Error> {
    Ok(ID)
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) fn get_current_username() -> Result<String, error::Error> {
    Ok(current_name())
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) fn get_user_group_ids() -> Result<Vec<u32>, error::Error> {
    Ok(vec![ID])
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) fn get_all_users() -> Result<Vec<String>, error::Error> {
    Ok(vec![current_name()])
}

#[allow(clippy::unnecessary_wraps, reason = "même signature qu'ailleurs")]
pub(crate) fn get_all_groups() -> Result<Vec<String>, error::Error> {
    Ok(vec![current_name()])
}
