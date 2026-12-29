//! D'où une commande lit : un fichier, un flux du shell ou le clavier.
//!
//! Sous Silex, `^C` n'interrompt pas une lecture du terminal en cours (pas
//! d'`EINTR`), et le shell n'a qu'un fil : une lecture par lignes entières le
//! figerait jusqu'à Entrée. Comme `read` et `mapfile`, on lit donc touche par
//! touche, sans signaux ; l'écho et la correction de la ligne sont faits ici.

use std::fs::File;
use std::io::{self, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::sync::Arc;

use brush_core::openfiles::OpenFile;
use brush_core::terminal::{AutoModeGuard, Settings};

use crate::job::{CHUNK, breathe};

/// Ce qu'une commande lit.
pub(crate) enum Source {
    /// Un fichier ordinaire, ouvert par la commande ou redirigé.
    File(Extent),
    /// Un tube, un périphérique.
    Stream(OpenFile),
    /// Le clavier.
    Keyboard(Box<Keyboard>),
}

/// Ce qu'un fichier contient à l'ouverture, depuis sa position. Rien d'ajouté
/// ensuite n'est lu : une commande qui écrit dans le fichier qu'elle lit
/// (`cat f >> f`) finit.
pub(crate) struct Extent {
    file: Arc<File>,
    at: u64,
    end: u64,
}

impl Extent {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.end.saturating_sub(self.at)).unwrap_or(usize::MAX);
        let count = buf.len().min(left);
        let read = (&*self.file).read(buf.get_mut(..count).unwrap_or_default())?;
        self.at += read as u64;
        Ok(read)
    }

    /// Rend les `count` derniers octets lus : la commande qui lit ensuite la
    /// même entrée les aura.
    pub(crate) fn unread(&mut self, count: usize) -> io::Result<()> {
        self.at = self.at.saturating_sub(count as u64);
        (&*self.file).seek(SeekFrom::Start(self.at)).map(drop)
    }

    /// Va au début des `lines` dernières lignes, cherché par blocs depuis la
    /// fin : elles ne tiennent jamais en mémoire.
    pub(crate) async fn seek_last_lines(&mut self, lines: usize) -> io::Result<()> {
        let start = self.last_lines(lines).await?;
        self.at = (&*self.file).seek(SeekFrom::Start(start))?;
        Ok(())
    }

    /// Une fin de ligne qui finit le fichier finit la dernière ligne.
    async fn last_lines(&self, lines: usize) -> io::Result<u64> {
        let mut file = &*self.file;
        let mut buf = vec![0; CHUNK];
        let mut before = self.end;
        let mut left = lines;
        while before > self.at {
            let count = usize::try_from(before - self.at).map_or(CHUNK, |all| all.min(CHUNK));
            before -= count as u64;
            file.seek(SeekFrom::Start(before))?;
            let block = buf.get_mut(..count).unwrap_or_default();
            file.read_exact(block)?;
            for (index, byte) in block.iter().enumerate().rev() {
                let next = before + index as u64 + 1;
                if *byte == b'\n' && next < self.end {
                    left = left.saturating_sub(1);
                    if left == 0 {
                        return Ok(next);
                    }
                }
            }
            breathe().await;
        }
        Ok(self.at)
    }
}

impl Source {
    /// Le fichier `file`.
    pub(crate) fn file(file: File) -> io::Result<Self> {
        Self::opened(file.into())
    }

    /// Un flux ouvert qui n'est pas un clavier. Un fichier que le système dit
    /// vide peut se lire quand même (`/proc` sous Linux) : il est lu comme un
    /// flux, jusqu'à sa fin.
    fn opened(input: OpenFile) -> io::Result<Self> {
        if let OpenFile::File(file) = &input {
            let meta = file.metadata()?;
            if meta.is_file() && meta.len() > 0 {
                let at = (&**file).stream_position()?;
                return Ok(Self::File(Extent {
                    file: Arc::clone(file),
                    at,
                    end: meta.len(),
                }));
            }
        }
        Ok(Self::Stream(input))
    }

    /// L'entrée `input` de la commande ; l'écho d'une saisie va à `echo`.
    pub(crate) fn input(input: OpenFile, echo: Option<OpenFile>) -> io::Result<Self> {
        if !input.is_terminal() {
            return Self::opened(input);
        }
        let Ok(guard) = AutoModeGuard::new(input.clone()) else {
            return Ok(Self::Stream(input));
        };
        let settings = Settings::builder()
            .line_input(false)
            .interrupt_signals(false)
            .echo_input(false)
            .build();
        if guard.apply_settings(&settings).is_err() {
            return Ok(Self::Stream(input));
        }
        Ok(Self::Keyboard(Box::new(Keyboard {
            input,
            echo: echo.filter(OpenFile::is_terminal),
            typed: Typed::default(),
            _guard: guard,
        })))
    }

    /// Lit de quoi remplir une partie de `buf` ; 0 à la fin. Laisse tourner
    /// les autres tâches du shell.
    pub(crate) async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        tokio::task::yield_now().await;
        loop {
            let read = match self {
                Self::File(file) => file.read(buf),
                Self::Stream(stream) => stream.read(buf),
                Self::Keyboard(keyboard) => return keyboard.read(buf),
            };
            match read {
                // Tube encore vide : ce qui le remplit est peut-être une
                // autre tâche du shell.
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    brush_core::sys::poll::wait_for_input(None).await;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                read => return read,
            }
        }
    }
}

/// Le clavier, lu ligne à ligne.
pub(crate) struct Keyboard {
    input: OpenFile,
    echo: Option<OpenFile>,
    typed: Typed,
    /// Rend au terminal ses réglages.
    _guard: AutoModeGuard,
}

impl Keyboard {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while !self.typed.ready() {
            let mut key = [0];
            let echo = if self.input.read(&mut key)? == 0 {
                self.typed.close();
                String::new()
            } else {
                self.typed.key(key[0])
            };
            if let Some(out) = &mut self.echo {
                let _ = out.write_all(echo.as_bytes()).and_then(|()| out.flush());
            }
        }
        self.typed.take(buf)
    }
}

/// La ligne en cours de frappe, et ce qui est prêt à lire.
#[derive(Default)]
struct Typed {
    line: Vec<u8>,
    ready: Vec<u8>,
    end: Option<End>,
}

/// Ce qui finit la saisie.
#[derive(Clone, Copy)]
enum End {
    /// `^D` en début de ligne.
    Closed,
    /// `^C`.
    Interrupted,
}

impl Typed {
    const fn ready(&self) -> bool {
        !self.ready.is_empty() || self.end.is_some()
    }

    const fn close(&mut self) {
        self.end = Some(End::Closed);
    }

    /// Prend la touche `key` et rend son écho.
    fn key(&mut self, key: u8) -> String {
        match key {
            0x03 => {
                self.end = Some(End::Interrupted);
                "^C\n".into()
            }
            0x04 => {
                if self.line.is_empty() {
                    self.close();
                } else {
                    self.ready.append(&mut self.line);
                }
                String::new()
            }
            b'\r' | b'\n' => {
                self.line.push(b'\n');
                self.ready.append(&mut self.line);
                "\n".into()
            }
            0x08 | 0x7f => self.erase().unwrap_or_default().into(),
            // `^U` : toute la ligne.
            0x15 => std::iter::from_fn(|| self.erase()).collect(),
            _ => {
                self.line.push(key);
                self.last_char()
                    .filter(|c| !c.is_control())
                    .map_or_else(String::new, String::from)
            }
        }
    }

    /// Le caractère entier qui finit la ligne ; `None` s'il lui manque des
    /// octets.
    fn last_char(&self) -> Option<char> {
        let start = self.line.iter().rposition(|b| b & 0xC0 != 0x80)?;
        std::str::from_utf8(self.line.get(start..)?)
            .ok()?
            .chars()
            .next()
    }

    /// Efface le dernier caractère, s'il y en a un, et rend l'écho qui
    /// l'efface à l'écran (vide pour un caractère qui n'y était pas).
    fn erase(&mut self) -> Option<&'static str> {
        let shown = self.last_char().is_some_and(|c| !c.is_control());
        let start = self.line.iter().rposition(|b| b & 0xC0 != 0x80)?;
        self.line.truncate(start);
        Some(if shown { "\u{8} \u{8}" } else { "" })
    }

    /// Donne ce qui est prêt.
    fn take(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ready.is_empty() {
            return match self.end {
                Some(End::Interrupted) => Err(ErrorKind::Interrupted.into()),
                _ => Ok(0),
            };
        }
        let count = buf.len().min(self.ready.len());
        for (to, from) in buf.iter_mut().zip(self.ready.drain(..count)) {
            *to = from;
        }
        Ok(count)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Tape `keys` ; rend ce qui se lit et l'écho.
    fn type_keys(keys: &str) -> (Typed, String) {
        let mut typed = Typed::default();
        let echo = keys.bytes().map(|key| typed.key(key)).collect();
        (typed, echo)
    }

    fn read(typed: &mut Typed) -> String {
        let mut buf = [0; 64];
        let count = typed.take(&mut buf).unwrap();
        String::from_utf8(buf[..count].to_vec()).unwrap()
    }

    #[test]
    fn a_line_is_ready_at_enter() {
        let (mut typed, echo) = type_keys("été");
        assert_eq!(echo, "été");
        assert!(!typed.ready());
        assert_eq!(typed.key(b'\r'), "\n");
        assert!(typed.ready());
        assert_eq!(read(&mut typed), "été\n");
        assert!(!typed.ready());
    }

    #[test]
    fn whole_characters_are_erased() {
        let (mut typed, echo) = type_keys("aé\x7f\x7f\x7fb\n");
        assert_eq!(echo, "aé\u{8} \u{8}\u{8} \u{8}b\n");
        assert_eq!(read(&mut typed), "b\n");

        let (mut typed, _) = type_keys("ab\tc\x15d\n");
        assert_eq!(read(&mut typed), "d\n");
    }

    #[test]
    fn control_d_ends_at_the_start_of_a_line_only() {
        let (mut typed, _) = type_keys("ab\x04");
        assert_eq!(read(&mut typed), "ab");
        assert!(!typed.ready());
        typed.key(0x04);
        assert!(typed.ready());
        assert_eq!(read(&mut typed), "");
    }

    #[test]
    fn control_c_interrupts() {
        let (mut typed, echo) = type_keys("ab\x03");
        assert_eq!(echo, "ab^C\n");
        let refused = typed.take(&mut [0; 8]).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::Interrupted);
    }

    /// Un fichier redirigé est un fichier, borné à ce qu'il contient : `tail`
    /// s'y déplace au lieu de le garder. Un fichier raccourci entre-temps est
    /// une erreur de lecture.
    #[tokio::test]
    async fn a_redirected_file_is_bounded_and_seekable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, "un\ndeux").unwrap();
        let open = || {
            let input = OpenFile::from(File::open(&path).unwrap());
            match Source::input(input, None).unwrap() {
                Source::File(extent) => extent,
                _ => unreachable!("un fichier ordinaire"),
            }
        };
        let (mut whole, mut cut) = (open(), open());
        std::fs::write(&path, "un\ndeux\ntrois").unwrap();
        let mut buf = [0; 64];
        assert_eq!(whole.read(&mut buf).unwrap(), 7);
        assert_eq!(whole.read(&mut buf).unwrap(), 0);
        std::fs::write(&path, "un").unwrap();
        assert!(cut.seek_last_lines(1).await.is_err());
    }
}
