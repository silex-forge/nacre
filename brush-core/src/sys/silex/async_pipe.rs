//! Lecture d'un tuyau jusqu'à sa fin, sans retenir le fil du shell.

use std::io::{self, Read as _};

use super::pipes::PipeReader;

pub(crate) struct AsyncPipeReader {
    inner: PipeReader,
}

impl AsyncPipeReader {
    #[allow(
        clippy::unnecessary_wraps,
        clippy::missing_const_for_fn,
        reason = "même signature que sur les autres plateformes"
    )]
    pub(crate) fn new(reader: PipeReader) -> io::Result<Self> {
        Ok(Self { inner: reader })
    }

    /// Lit jusqu'au départ de tous les écrivains, en laissant tourner ce qui
    /// remplit le tuyau chaque fois qu'il est vide.
    pub(crate) async fn read_to_string(&mut self) -> io::Result<String> {
        let mut bytes = vec![];
        loop {
            match self.inner.read_to_end(&mut bytes) {
                Ok(_) => break,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    super::pipes::wait_for_read(None).await;
                }
                Err(err) => return Err(err),
            }
        }

        String::from_utf8(bytes).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }
}
