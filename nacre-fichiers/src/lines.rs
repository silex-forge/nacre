//! `head` et `tail`.

use std::io;

use crate::cat::or_stdin;
use crate::job::{CHUNK, Job, Quoted, printable, reason};
use crate::source::Source;

/// Write the first lines of files.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct HeadCommand {
    /// Number of lines to write.
    #[arg(short = 'n', default = "10")]
    lines: usize,

    /// Files to read; `-`, or none, is standard input.
    #[arg(positional)]
    files: Vec<String>,
}

crate::file_command!(HeadCommand);

/// Write the last lines of files.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct TailCommand {
    /// Number of lines to write.
    #[arg(short = 'n', default = "10")]
    lines: usize,

    /// Files to read; `-`, or none, is standard input.
    #[arg(positional)]
    files: Vec<String>,
}

crate::file_command!(TailCommand);

impl HeadCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        cut(job, self.files, self.lines, Side::First).await
    }
}

impl TailCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        cut(job, self.files, self.lines, Side::Last).await
    }
}

/// Les lignes à garder.
#[derive(Clone, Copy)]
enum Side {
    First,
    Last,
}

/// Écrit les lignes voulues de chaque fichier, sous son nom s'il y en a
/// plusieurs.
async fn cut(job: &mut Job, files: Vec<String>, lines: usize, side: Side) -> io::Result<()> {
    let files = or_stdin(files);
    let titled = files.len() > 1;
    let mut gap = "";
    for file in files {
        let source = match job.open(&file) {
            Ok(source) => source,
            Err(e) => {
                job.complain(format_args!(
                    "cannot open {}: {}",
                    Quoted(&file),
                    reason(&e)
                ));
                continue;
            }
        };
        if titled {
            let title = format!("{gap}==> {} <==\n", printable(&file));
            job.emit(title.as_bytes()).await?;
            gap = "\n";
        }
        let context = format!("error reading {}", Quoted(&file));
        match side {
            Side::First => head(job, source, lines, &context).await?,
            Side::Last => tail(job, source, lines, &context).await?,
        }
    }
    Ok(())
}

async fn head(job: &mut Job, mut source: Source, lines: usize, context: &str) -> io::Result<()> {
    let mut left = lines;
    let mut buf = vec![0; CHUNK];
    while left > 0 {
        let Some(count) = job.read(&mut source, &mut buf, context).await? else {
            break;
        };
        if count == 0 {
            break;
        }
        let read = buf.get(..count).unwrap_or_default();
        let ends = read.iter().enumerate().filter(|(_, b)| **b == b'\n');
        let mut end = count;
        for (at, _) in ends {
            left -= 1;
            if left == 0 {
                end = at + 1;
                break;
            }
        }
        if end < count
            && let Source::File(file) = &mut source
            && let Err(e) = file.unread(count - end)
        {
            job.complain(format_args!("{context}: {}", reason(&e)));
        }
        job.emit(read.get(..end).unwrap_or_default()).await?;
    }
    Ok(())
}

async fn tail(job: &mut Job, mut source: Source, lines: usize, context: &str) -> io::Result<()> {
    if lines == 0 {
        return Ok(());
    }
    if let Source::File(file) = &mut source {
        if let Err(e) = file.seek_last_lines(lines).await {
            job.complain(format_args!("{context}: {}", reason(&e)));
            return Ok(());
        }
        return head(job, source, lines, context).await;
    }

    // Un tube ne se relit pas : ses dernières lignes sont gardées, aussi
    // longues soient-elles.
    let mut kept: Vec<u8> = Vec::new();
    // Le début n'est jeté que quand le texte gardé a doublé : le relire à
    // chaque morceau coûterait le carré de sa taille.
    let mut full = 4 * CHUNK;
    let mut buf = vec![0; CHUNK];
    loop {
        let Some(count) = job.read(&mut source, &mut buf, context).await? else {
            return Ok(());
        };
        if count == 0 {
            break;
        }
        // La mémoire du shell est comptée : la fin est refusée, pas le shell
        // tué.
        if kept.try_reserve(count).is_err() {
            job.complain(format_args!("{context}: Cannot allocate memory"));
            return Ok(());
        }
        kept.extend_from_slice(buf.get(..count).unwrap_or_default());
        if kept.len() >= full {
            kept.drain(..last_lines(&kept, lines));
            full = kept.len().saturating_mul(2).max(4 * CHUNK);
        }
    }
    kept.drain(..last_lines(&kept, lines));
    for part in kept.chunks(CHUNK) {
        job.emit(part).await?;
    }
    Ok(())
}

/// Où commencent les `lines` dernières lignes de `text`. Une fin de ligne qui
/// finit `text` finit la dernière ligne.
fn last_lines(text: &[u8], lines: usize) -> usize {
    let body = text.strip_suffix(b"\n").unwrap_or(text);
    let mut ends = body.iter().enumerate().rev().filter(|(_, b)| **b == b'\n');
    ends.nth(lines - 1).map_or(0, |(at, _)| at + 1)
}
