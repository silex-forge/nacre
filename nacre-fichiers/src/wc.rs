//! `wc`.

use std::io;

use crate::cat::{or_stdin, shown};
use crate::job::{CHUNK, Job, reason};
use crate::source::Source;

/// Count lines, words and bytes. Words are separated by ASCII white space.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub(crate) struct WcCommand {
    /// Count lines.
    #[arg(short = 'l')]
    lines: bool,

    /// Count words.
    #[arg(short = 'w')]
    words: bool,

    /// Count bytes.
    #[arg(short = 'c')]
    bytes: bool,

    /// Files to count; `-`, or none, is standard input.
    #[arg(positional)]
    files: Vec<String>,
}

crate::file_command!(WcCommand);

/// Lignes, mots, octets.
#[derive(Clone, Copy, Default)]
struct Counts([u64; 3]);

impl WcCommand {
    async fn run(self, job: &mut Job) -> io::Result<()> {
        let mut rows = Vec::new();
        let mut total = Counts::default();
        let unnamed = self.files.is_empty();
        for file in or_stdin(self.files.clone()) {
            let shown = shown(&file);
            match job.open(&file) {
                Ok(mut source) => {
                    let Some(counts) = count(job, &mut source, &shown).await? else {
                        continue;
                    };
                    for (sum, count) in total.0.iter_mut().zip(counts.0) {
                        *sum = sum.saturating_add(count);
                    }
                    rows.push((counts, if unnamed { String::new() } else { shown }));
                }
                Err(e) => job.complain(format_args!("{shown}: {}", reason(&e))),
            }
        }
        if self.files.len() > 1 {
            rows.push((total, "total".into()));
        }
        job.emit(self.table(&rows).as_bytes()).await
    }

    /// Les comptes demandés, alignés à droite, puis le nom.
    fn table(&self, rows: &[(Counts, String)]) -> String {
        let all = !(self.lines || self.words || self.bytes);
        let wanted = [self.lines || all, self.words || all, self.bytes || all];
        let chosen = |counts: &Counts| -> Vec<String> {
            let counts = counts.0.iter().zip(wanted);
            counts
                .filter(|(_, wanted)| *wanted)
                .map(|(count, _)| count.to_string())
                .collect()
        };
        let width = rows
            .iter()
            .flat_map(|(counts, _)| chosen(counts))
            .map(|count| count.len())
            .max()
            .unwrap_or(0);
        rows.iter()
            .map(|(counts, name)| {
                let mut cells: Vec<_> = chosen(counts)
                    .iter()
                    .map(|count| format!("{count:>width$}"))
                    .collect();
                if !name.is_empty() {
                    cells.push(name.clone());
                }
                cells.join(" ") + "\n"
            })
            .collect()
    }
}

/// Compte ce que `source` contient ; `None` si elle ne se lit pas.
async fn count(job: &mut Job, source: &mut Source, shown: &str) -> io::Result<Option<Counts>> {
    let Counts([mut lines, mut words, mut bytes]) = Counts::default();
    let mut in_word = false;
    let mut buf = vec![0; CHUNK];
    loop {
        let Some(read) = job.read(source, &mut buf, shown).await? else {
            return Ok(None);
        };
        if read == 0 {
            return Ok(Some(Counts([lines, words, bytes])));
        }
        bytes += read as u64;
        for byte in buf.iter().take(read) {
            lines += u64::from(*byte == b'\n');
            // Comme `isspace` dans la locale C, quel que soit l'encodage : les
            // blancs ASCII, tabulation verticale comprise, et eux seuls.
            let space = byte.is_ascii_whitespace() || *byte == 0x0b;
            words += u64::from(!space && !in_word);
            in_word = !space;
        }
    }
}
