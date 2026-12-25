//! Tuyaux du shell sous Silex.
//!
//! Le shell tourne sur un seul fil : un tuyau entre deux commandes intégrées
//! reste en mémoire, comme sous wasm (lecture `WouldBlock` tant qu'un écrivain
//! vit, fin de fichier ensuite, `BrokenPipe` sans lecteur).
//!
//! Dès qu'un bout est donné à un programme ([`PipeReader::stdio`],
//! [`PipeWriter::stdio`]), le tuyau passe par un tuyau du noyau
//! (`std::io::pipe`), et tout ce qui le traverse y passe, dans l'ordre :
//!
//! * les deux bouts donnés à des programmes (`a | b`) : rien ne passe par le
//!   shell ;
//! * le shell lit : sans attendre (`try_read`), pas un octet de plus que ce
//!   que la commande intégrée a demandé (le programme qui hérite ensuite du
//!   même bout trouve la suite, comme sous Unix) ; tuyau vide, la lecture
//!   rend `WouldBlock` et un fil de veille, qui n'y prend rien, réveille le
//!   shell quand il y a de nouveau à lire ;
//! * le shell écrit : par une file et un fil d'écriture, jamais en attendant
//!   lui-même, car celui qui lit au bout du tube est peut-être une de ses
//!   tâches. La commande qui a écrit attend ensuite que tout soit parti
//!   ([`pace`]), en laissant tourner les autres : la file ne grandit pas, et
//!   ce qu'un programme écrit après elle vient après.

#![allow(
    clippy::significant_drop_tightening,
    reason = "l'état d'un tuyau se lit et change d'un seul tenant, sous son verrou"
)]
#![allow(
    clippy::incompatible_msrv,
    reason = "la std de Silex est celle de Pyrite, pas celle que vise la MSRV de brush"
)]

use std::collections::VecDeque;
use std::io::{Read as _, Write as _};
use std::os::silex::io::PipeReaderExt as _;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::openfiles::{OpenFile, Stream};

/// Ce qu'un tuyau du noyau vide prend sans attendre (il tient 64 Kio), et ce
/// qu'un tuyau en mémoire garde avant que l'écrivain n'attende son lecteur.
const DIRECT: usize = 32 << 10;
/// Le fil de veille regarde à ce rythme si le shell a lâché son bout.
const WATCH_SLICE: Duration = Duration::from_millis(100);
/// Une tâche laisse tourner les autres au moins toutes ces commandes.
const TURN: u64 = 256;
/// La plus grande écriture du fil d'écriture.
const CHUNK: usize = 64 << 10;
/// La pile d'un fil d'aide : une boucle et un tampon sur le tas.
const HELPER_STACK: usize = 64 << 10;

#[derive(Default)]
struct State {
    /// Ce qui est écrit et pas encore lu, tant que le tuyau est en mémoire.
    buffer: VecDeque<u8>,
    /// Les bouts que le shell tient.
    readers: usize,
    writers: usize,
    kernel: Option<Kernel>,
}

impl State {
    /// Ce que le shell a écrit attend encore son lecteur.
    fn is_behind(&self) -> bool {
        match &self.kernel {
            None => self.readers > 0 && self.buffer.len() > DIRECT,
            Some(kernel) => {
                !kernel.broken
                    && (kernel.reader_given || self.readers > 0)
                    && (!kernel.outbox.is_empty() || kernel.sending)
            }
        }
    }
}

/// Le tuyau du noyau d'un tuyau dont un bout a été donné à un programme.
struct Kernel {
    /// Gardé tant que le shell tient un bout de lecture.
    reader: Option<Arc<std::io::PipeReader>>,
    /// Gardé tant que le shell tient un bout d'écriture.
    writer: Option<Arc<std::io::PipeWriter>>,
    /// Un programme a reçu le bout de lecture.
    reader_given: bool,

    /// Le shell attend que le tuyau ait à lire : le fil de veille le dira.
    watching: bool,
    /// Le fil de veille vit.
    reading: bool,

    /// Ce que le shell a écrit et que le fil d'écriture n'a pas encore pris.
    outbox: VecDeque<u8>,
    /// Le fil d'écriture vit.
    writing: bool,
    /// Le fil d'écriture est dans une écriture.
    sending: bool,
    /// Plus aucun lecteur : ce qui reste à écrire est perdu.
    broken: bool,
}

/// L'état partagé par les bouts d'un tuyau et ses fils d'aide.
#[derive(Default)]
struct Pipe {
    state: Mutex<State>,
    changed: Condvar,
}

impl Pipe {
    fn lock(&self) -> MutexGuard<'_, State> {
        // L'état n'est jamais laissé incohérent.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(guard)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Fait passer le tuyau par un tuyau du noyau, s'il n'y passe pas déjà. Ce
/// qui attendait en mémoire y entre d'abord.
fn ensure_kernel<'a>(pipe: &Arc<Pipe>, state: &'a mut State) -> std::io::Result<&'a mut Kernel> {
    if state.kernel.is_none() {
        let (reader, writer) = std::io::pipe()?;
        let writer = Arc::new(writer);
        let mut kernel = Kernel {
            reader: (state.readers > 0).then(|| Arc::new(reader)),
            writer: (state.writers > 0).then(|| Arc::clone(&writer)),
            reader_given: false,
            watching: false,
            reading: false,
            outbox: std::mem::take(&mut state.buffer),
            writing: false,
            sending: false,
            broken: false,
        };
        // Le tuyau est vide : le début entre sans attendre, donc avant tout
        // ce qu'un programme y écrira.
        let direct: Vec<u8> = kernel
            .outbox
            .drain(..kernel.outbox.len().min(DIRECT))
            .collect();
        if writer.as_ref().write_all(&direct).is_err() {
            kernel.broken = true;
            kernel.outbox.clear();
        }
        if !kernel.outbox.is_empty() {
            start_writer(pipe, &mut kernel, writer)?;
        }
        state.kernel = Some(kernel);
        changed();
    }
    state
        .kernel
        .as_mut()
        .ok_or_else(|| std::io::Error::other("pipe: no kernel pipe"))
}

/// Lance le fil d'écriture, qui garde `writer` tant qu'il lui reste à écrire
/// ou que le shell tient un bout d'écriture.
fn start_writer(
    pipe: &Arc<Pipe>,
    kernel: &mut Kernel,
    writer: Arc<std::io::PipeWriter>,
) -> std::io::Result<()> {
    let pipe = Arc::clone(pipe);
    let started = std::thread::Builder::new()
        .name("pipe-writer".into())
        .stack_size(HELPER_STACK)
        .spawn(move || write_loop(&pipe, &writer));
    if let Err(err) = started {
        // Plus de fil : rien ne partira, et personne ne doit l'attendre.
        kernel.outbox.clear();
        return Err(err);
    }
    kernel.writing = true;
    Ok(())
}

fn write_loop(pipe: &Pipe, writer: &std::io::PipeWriter) {
    let mut state = pipe.lock();
    loop {
        let writers = state.writers;
        let Some(kernel) = state.kernel.as_mut() else {
            return;
        };
        if kernel.outbox.is_empty() {
            if writers == 0 || kernel.broken {
                kernel.writing = false;
                return;
            }
            state = pipe.wait(state);
            continue;
        }
        let chunk: Vec<u8> = kernel
            .outbox
            .drain(..kernel.outbox.len().min(CHUNK))
            .collect();
        kernel.sending = true;
        drop(state);
        let mut writer = writer;
        let written = writer.write_all(&chunk);
        state = pipe.lock();
        if let Some(kernel) = state.kernel.as_mut() {
            kernel.sending = false;
            if written.is_err() {
                kernel.broken = true;
                kernel.outbox.clear();
            }
        }
        changed();
    }
}

/// Lance le fil de veille, qui vit tant que le shell tient un bout de
/// lecture.
fn start_reader(pipe: &Arc<Pipe>, kernel: &mut Kernel) -> std::io::Result<()> {
    let pipe = Arc::clone(pipe);
    std::thread::Builder::new()
        .name("pipe-reader".into())
        .stack_size(HELPER_STACK)
        .spawn(move || watch_loop(&pipe))?;
    kernel.reading = true;
    Ok(())
}

/// Chaque fois que le shell le demande (`watching`), attend que le tuyau du
/// noyau ait à lire ou soit fini, sans rien y prendre, et réveille le shell.
fn watch_loop(pipe: &Pipe) {
    let mut state = pipe.lock();
    loop {
        let readers = state.readers;
        let Some(kernel) = state.kernel.as_mut() else {
            return;
        };
        let Some(reader) = kernel.reader.clone().filter(|_| readers > 0) else {
            kernel.reading = false;
            return;
        };
        if !kernel.watching {
            drop(reader);
            state = pipe.wait(state);
            continue;
        }
        drop(state);
        // Par tranches : si le shell lâche son bout pendant l'attente, le fil
        // le lâche aussi, et les écrivains voient le tuyau sans lecteur.
        let ready = match reader.wait_readable(Some(WATCH_SLICE)) {
            Ok(ready) => ready,
            Err(err) => {
                // La lecture du shell rendra la même erreur, ou réussira.
                tracing::warn!("pipe: wait failed: {err}");
                std::thread::sleep(WATCH_SLICE);
                true
            }
        };
        // Rendu avant de reprendre le verrou : si le shell a lâché son bout
        // entre-temps, les écrivains voient le tuyau sans lecteur.
        drop(reader);
        state = pipe.lock();
        if ready {
            if let Some(kernel) = state.kernel.as_mut() {
                kernel.watching = false;
            }
            changed();
        }
    }
}

/// Le compte de ce qui a changé dans les tuyaux du shell, tous confondus :
/// de quoi lire, un lecteur ou un écrivain parti, une écriture finie.
static CHANGES: AtomicU64 = AtomicU64::new(0);
/// Ce compte quand la dernière lecture du shell a rendu `WouldBlock` ;
/// [`NOT_WAITING`] si elle n'attendait pas un tuyau.
static BLOCKED_AT: AtomicU64 = AtomicU64::new(NOT_WAITING);
const NOT_WAITING: u64 = u64::MAX;

fn change() -> &'static tokio::sync::Notify {
    static CHANGE: tokio::sync::Notify = tokio::sync::Notify::const_new();
    &CHANGE
}

/// Un tuyau a changé : ceux qui attendent regardent de nouveau.
fn changed() {
    CHANGES.fetch_add(1, Ordering::AcqRel);
    change().notify_waiters();
}

/// Attend que le compte des changements ne soit plus `seen`.
async fn changed_since(seen: u64) {
    // Inscrit avant de regarder le compte : un changement entre les deux
    // n'est pas manqué.
    let notified = change().notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if CHANGES.load(Ordering::Acquire) == seen {
        notified.await;
    }
}

/// Attend ce qu'attendait la dernière lecture du shell qui a rendu
/// `WouldBlock`, ou `deadline` (voir [`super::poll::wait_for_input`]).
pub(crate) async fn wait_for_read(deadline: Option<Instant>) {
    let blocked_at = BLOCKED_AT.swap(NOT_WAITING, Ordering::AcqRel);
    super::process::release_stages();
    if blocked_at == NOT_WAITING || !deadline.is_none_or(wake_at) {
        tokio::task::yield_now().await;
        return;
    }
    changed_since(blocked_at).await;
}

/// Fait compter un changement à `deadline` au plus tard, par un fil qui dort
/// jusque-là ; `false` s'il n'y a plus de fil.
fn wake_at(deadline: Instant) -> bool {
    /// Le prochain réveil prévu : un seul fil suffit, tant qu'il vient assez
    /// tôt ; qui se réveille trop tôt attend de nouveau.
    static ALARM: Mutex<Option<Instant>> = Mutex::new(None);
    let mut alarm = ALARM.lock().unwrap_or_else(PoisonError::into_inner);
    if alarm.is_some_and(|next| next <= deadline) {
        return true;
    }
    let started = std::thread::Builder::new()
        .name("alarm".into())
        .stack_size(HELPER_STACK)
        .spawn(move || {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            let mut alarm = ALARM.lock().unwrap_or_else(PoisonError::into_inner);
            if *alarm == Some(deadline) {
                *alarm = None;
            }
            drop(alarm);
            changed();
        })
        .is_ok();
    if started {
        *alarm = Some(deadline);
    }
    started
}

/// Un tuyau où une tâche a écrit depuis sa dernière visite à [`pace`].
struct Written {
    /// La tâche ; `None` pour celle du shell lui-même.
    task: Option<tokio::task::Id>,
    pipe: Weak<Pipe>,
    /// L'écriture a trouvé le tuyau sans lecteur.
    refused: bool,
}

fn written() -> MutexGuard<'static, Vec<Written>> {
    static WRITTEN: Mutex<Vec<Written>> = Mutex::new(Vec::new());
    WRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// La tâche en cours a écrit dans `pipe`, ou n'a pas pu.
fn note_written(pipe: &Arc<Pipe>, refused: bool) {
    let task = tokio::task::try_id();
    let mut written = written();
    let known = written
        .iter_mut()
        .find(|w| w.task == task && std::ptr::eq(w.pipe.as_ptr(), Arc::as_ptr(pipe)));
    match known {
        Some(known) => known.refused |= refused,
        None => written.push(Written {
            task,
            pipe: Arc::downgrade(pipe),
            refused,
        }),
    }
}

/// La tâche en cours finit : ce qu'elle a écrit part sans elle.
pub(crate) fn forget_task() {
    let task = tokio::task::try_id();
    written().retain(|w| w.task != task);
}

/// Entre deux commandes de la tâche en cours : attend que ce qu'elle a écrit
/// soit parti (un `^C` l'interrompt), et laisse de temps en temps leur tour
/// aux autres tâches. Rend `true` si elle a écrit dans un tuyau que plus
/// personne ne lit.
pub(crate) async fn pace() -> bool {
    static TURNS: AtomicU64 = AtomicU64::new(0);

    if TURNS.fetch_add(1, Ordering::Relaxed) % TURN == TURN - 1 {
        super::process::release_stages();
        tokio::task::yield_now().await;
    }

    let mine: Vec<Written> = {
        let task = tokio::task::try_id();
        let mut written = written();
        if written.is_empty() {
            return false;
        }
        written.extract_if(.., |w| w.task == task).collect()
    };
    let refused = mine.iter().any(|w| w.refused);
    for pipe in mine.iter().filter_map(|w| w.pipe.upgrade()) {
        loop {
            let seen = CHANGES.load(Ordering::Acquire);
            if !pipe.lock().is_behind() {
                break;
            }
            super::process::release_stages();
            tokio::select! {
                () = changed_since(seen) => {}
                _ = super::signal::await_ctrl_c() => return refused,
            }
        }
    }
    refused
}

/// Le bout de lecture d'un tuyau.
pub(crate) struct PipeReader(Arc<Pipe>);

impl PipeReader {
    fn new(pipe: Arc<Pipe>) -> Self {
        pipe.lock().readers += 1;
        Self(pipe)
    }

    /// Rend ce bout comme flux standard d'un programme.
    fn stdio(&self) -> std::io::Result<Stdio> {
        let mut state = self.0.lock();
        let kernel = ensure_kernel(&self.0, &mut state)?;
        let reader = kernel
            .reader
            .as_ref()
            .ok_or(std::io::ErrorKind::BrokenPipe)?
            .try_clone()?;
        kernel.reader_given = true;
        Ok(reader.into())
    }
}

impl Clone for PipeReader {
    fn clone(&self) -> Self {
        Self::new(self.0.clone())
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.readers -= 1;
        if state.readers > 0 {
            return;
        }
        if let Some(kernel) = state.kernel.as_mut() {
            kernel.reader = None;
            self.0.changed.notify_all();
        }
        changed();
    }
}

impl std::io::Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut state = self.0.lock();
        let writers = state.writers;
        let Some(kernel) = state.kernel.as_mut() else {
            if state.buffer.is_empty() && writers > 0 && !buf.is_empty() {
                BLOCKED_AT.store(CHANGES.load(Ordering::Acquire), Ordering::Release);
                return Err(would_block());
            }
            let count = buf.len().min(state.buffer.len());
            let behind = state.is_behind();
            for (dest, src) in buf.iter_mut().zip(state.buffer.drain(..count)) {
                *dest = src;
            }
            if behind && !state.is_behind() {
                changed();
            }
            return Ok(count);
        };
        let reader = kernel
            .reader
            .as_ref()
            .map(Arc::clone)
            .ok_or(std::io::ErrorKind::BrokenPipe)?;
        // Pas un octet de plus que demandé, et sans attendre.
        match reader.try_read(buf) {
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            read => return read,
        }
        if !kernel.watching {
            kernel.watching = true;
            if kernel.reading {
                self.0.changed.notify_all();
            } else {
                start_reader(&self.0, kernel)?;
            }
        }
        // Sous le verrou : la veille demandée n'est pas encore comptée.
        BLOCKED_AT.store(CHANGES.load(Ordering::Acquire), Ordering::Release);
        Err(would_block())
    }
}

fn would_block() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::WouldBlock,
        "the pipe is empty, and its writers have not finished",
    )
}

impl std::io::Write for PipeReader {
    fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("cannot write to read end of pipe"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Stream for PipeReader {
    fn clone_box(&self) -> Box<dyn Stream> {
        Box::new(self.clone())
    }

    fn is_ready_to_read(&self) -> bool {
        let state = self.0.lock();
        match &state.kernel {
            None => !state.buffer.is_empty() || state.writers == 0,
            // Une erreur se lit sans attendre.
            Some(kernel) => kernel
                .reader
                .as_ref()
                .is_none_or(|reader| reader.wait_readable(Some(Duration::ZERO)).unwrap_or(true)),
        }
    }

    fn try_to_stdio(&self) -> Option<std::io::Result<Stdio>> {
        Some(self.stdio())
    }
}

impl From<PipeReader> for OpenFile {
    fn from(reader: PipeReader) -> Self {
        Self::Stream(Box::new(reader))
    }
}

/// Le bout d'écriture d'un tuyau.
pub(crate) struct PipeWriter(Arc<Pipe>);

impl PipeWriter {
    fn new(pipe: Arc<Pipe>) -> Self {
        pipe.lock().writers += 1;
        Self(pipe)
    }

    /// Rend ce bout comme flux standard d'un programme.
    fn stdio(&self) -> std::io::Result<Stdio> {
        let mut state = self.0.lock();
        // Ce que cette tâche a écrit est déjà parti (voir [`pace`]).
        let writer = ensure_kernel(&self.0, &mut state)?
            .writer
            .as_ref()
            .ok_or(std::io::ErrorKind::BrokenPipe)?
            .try_clone()?;
        Ok(writer.into())
    }
}

impl Clone for PipeWriter {
    fn clone(&self) -> Self {
        Self::new(self.0.clone())
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.writers -= 1;
        if state.writers > 0 {
            return;
        }
        if let Some(kernel) = state.kernel.as_mut() {
            kernel.writer = None;
        }
        self.0.changed.notify_all();
        changed();
    }
}

impl std::io::Read for PipeWriter {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("cannot read from write end of pipe"))
    }
}

impl PipeWriter {
    /// Ce que la tâche en cours a écrit ici n'est pas à attendre (voir
    /// [`pace`]).
    pub(crate) fn forget_written(&self) {
        let task = tokio::task::try_id();
        written()
            .retain(|w| w.task != task || !std::ptr::eq(w.pipe.as_ptr(), Arc::as_ptr(&self.0)));
    }

    /// Met `buf` en file, ou le refuse si plus personne ne lit.
    fn queue(&self, buf: &[u8]) -> std::io::Result<()> {
        let mut state = self.0.lock();
        let readers = state.readers;
        let Some(kernel) = state.kernel.as_mut() else {
            if readers == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            state.buffer.extend(buf);
            changed();
            return Ok(());
        };
        if kernel.broken || (readers == 0 && !kernel.reader_given) {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        let writer = kernel
            .writer
            .as_ref()
            .map(Arc::clone)
            .ok_or(std::io::ErrorKind::BrokenPipe)?;
        kernel.outbox.extend(buf);
        if kernel.writing {
            self.0.changed.notify_all();
            Ok(())
        } else {
            start_writer(&self.0, kernel, writer)
        }
    }
}

impl std::io::Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let queued = self.queue(buf);
        let refused = matches!(&queued, Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe);
        note_written(&self.0, refused);
        queued.map(|()| buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Stream for PipeWriter {
    fn clone_box(&self) -> Box<dyn Stream> {
        Box::new(self.clone())
    }

    fn try_to_stdio(&self) -> Option<std::io::Result<Stdio>> {
        Some(self.stdio())
    }
}

impl From<PipeWriter> for OpenFile {
    fn from(writer: PipeWriter) -> Self {
        Self::Stream(Box::new(writer))
    }
}

/// Rend `file` lisible d'une traite par un lecteur qui ne sait pas attendre
/// (l'analyseur d'un script) : un flux du shell est lu jusqu'à sa fin, en
/// laissant tourner ce qui le remplit, et rendu comme un tuyau déjà plein.
///
/// # Arguments
///
/// * `file` - Le fichier à lire.
pub(crate) async fn settled(file: OpenFile) -> std::io::Result<OpenFile> {
    let mut stream = match file {
        OpenFile::Stream(stream) if !stream.is_null() => stream,
        file => return Ok(file),
    };
    let mut bytes = vec![];
    loop {
        match stream.read_to_end(&mut bytes) {
            Ok(_) => break,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => wait_for_read(None).await,
            Err(err) => return Err(err),
        }
    }
    let (reader, mut writer) = pipe()?;
    writer.write_all(&bytes)?;
    writer.forget_written();
    drop(writer);
    Ok(reader.into())
}

/// Crée un tuyau et rend ses bouts de lecture et d'écriture.
#[allow(
    clippy::unnecessary_wraps,
    reason = "même signature que sur les autres plateformes"
)]
pub(crate) fn pipe() -> std::io::Result<(PipeReader, PipeWriter)> {
    let pipe = Arc::new(Pipe::default());
    Ok((PipeReader::new(pipe.clone()), PipeWriter::new(pipe)))
}
