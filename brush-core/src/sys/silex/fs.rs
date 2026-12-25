//! Fichiers sous Silex : ceux de wasm (chemins, accès), plus les programmes
//! de l'image de démarrage et trois périphériques simulés par le shell.
//!
//! Silex n'a pas de `/dev` : le shell simule `/dev/null` (lectures vides,
//! écritures jetées), `/dev/zero` (lectures de zéros, écritures jetées) et
//! `/dev/full` (lectures de zéros, écritures refusées faute de place). Ils
//! existent pour `test -e` et `-c` (périphériques caractère). Donnés à une
//! commande externe, seul `/dev/null` passe (le flux nul de Silex) ; les
//! deux autres attendent les tuyaux du noyau.
//!
//! `-ef` compare les chemins canoniques : exact tant qu'Ardoise n'a pas de
//! liens durs (un vrai numéro de nœud demanderait à Ardoise un identifiant
//! stable dans ses métadonnées).

#[path = "../wasm/fs.rs"]
mod common;

// Ce qui suit remplace ce que `common` porte sous le même nom (périphériques).
pub use common::*;

use std::hash::{Hash as _, Hasher as _};
use std::path::Path;

/// Les périphériques simulés.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Device {
    Null,
    Zero,
    Full,
}

impl Device {
    /// Le périphérique de ce chemin, s'il en est un.
    fn of(path: &Path) -> Option<Self> {
        match path.to_str()? {
            "/dev/null" => Some(Self::Null),
            "/dev/zero" => Some(Self::Zero),
            "/dev/full" => Some(Self::Full),
            _ => None,
        }
    }
}

/// Un flux de `/dev/zero` ou `/dev/full`.
#[derive(Clone, Copy)]
struct DeviceStream(Device);

impl std::io::Read for DeviceStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        buf.fill(0);
        Ok(buf.len())
    }
}

impl std::io::Write for DeviceStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self.0 {
            Device::Full if !buf.is_empty() => Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "No space left on device",
            )),
            _ => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl crate::openfiles::Stream for DeviceStream {
    fn clone_box(&self) -> Box<dyn crate::openfiles::Stream> {
        Box::new(*self)
    }
}

/// Ouvre un périphérique simulé, si `path` en nomme un.
pub(crate) fn try_open_special_open_file(
    path: &Path,
) -> Option<Result<crate::openfiles::OpenFile, std::io::Error>> {
    match Device::of(path)? {
        Device::Null => common::try_open_special_open_file(path),
        device => Some(Ok(crate::openfiles::OpenFile::Stream(Box::new(
            DeviceStream(device),
        )))),
    }
}

/// Le chemin existe, simulé compris.
pub(crate) fn exists(path: &Path) -> bool {
    Device::of(path).is_some() || path.exists()
}

// Pas de bits de droits sous Silex : un chemin qui existe se lit, s'écrit et
// s'exécute (le service de fichiers juge à l'usage). `test -r`, `-w` et `-x`
// ne disent donc que l'existence : limite écrite dans docs/silex/port.md.
impl crate::sys::fs::PathExt for Path {
    fn readable(&self) -> bool {
        exists(self)
    }

    fn writable(&self) -> bool {
        exists(self)
    }

    fn executable(&self) -> bool {
        Device::of(self).is_none() && self.exists()
    }

    fn exists_and_is_block_device(&self) -> bool {
        false
    }

    fn exists_and_is_char_device(&self) -> bool {
        Device::of(self).is_some()
    }

    fn exists_and_is_fifo(&self) -> bool {
        false
    }

    fn exists_and_is_socket(&self) -> bool {
        false
    }

    fn exists_and_is_setgid(&self) -> bool {
        false
    }

    fn exists_and_is_setuid(&self) -> bool {
        false
    }

    fn exists_and_is_sticky_bit(&self) -> bool {
        false
    }

    /// Le « nœud » : un condensé du chemin canonique (périphérique 1 pour
    /// les périphériques simulés, 0 pour les fichiers).
    fn get_device_and_inode(&self) -> Result<(u64, u64), crate::error::Error> {
        let (device, canonical) = match Device::of(self) {
            Some(_) => (1, self.to_path_buf()),
            None => (0, self.canonicalize()?),
        };
        let mut hasher = std::hash::DefaultHasher::new();
        canonical.hash(&mut hasher);
        Ok((device, hasher.finish()))
    }
}

/// Un nom qu'aucun dossier de `PATH` ne porte est cherché dans l'image de
/// démarrage : `std::process::Command` lance le programme qu'elle porte
/// sous ce nom (sans `/`).
#[allow(
    clippy::incompatible_msrv,
    reason = "API de Silex, dans la std de Pyrite (1.96) seulement"
)]
pub(crate) fn resolve_platform_command(name: &str) -> Option<std::path::PathBuf> {
    std::os::silex::process::in_boot_image(name).then(|| std::path::PathBuf::from(name))
}
