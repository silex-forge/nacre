//! Porteur des essais de compatibilité de brush : lance `brush` sur chaque
//! cas de cases.bin (gen.py), le script sur l'entrée standard, et compare
//! sa sortie standard et son code à ceux de bash sur l'hôte.
//!
//! Usage : brush-compat <brush> <dossier de travail> [premier cas] [nombre]
//! Sous Silex : `brush` (programme de l'image de démarrage) et `/Documents`.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

static CASES: &[u8] = include_bytes!("../../cases.bin");

/// Échéance d'un cas, comme celle de gen.py pour bash.
const DEADLINE: Duration = Duration::from_secs(5);

/// Largeur des lignes : le journal de Silex coupe au-delà de 120 octets.
const WIDTH: usize = 110;

struct Case<'a> {
    name: &'a str,
    script: &'a str,
    stdout: &'a str,
    code: i32,
    whitespace: bool,
}

fn cases() -> Vec<Case<'static>> {
    let fields: Vec<&str> = CASES
        .split(|&b| b == 0)
        .map(|f| std::str::from_utf8(f).expect("cases.bin en UTF-8"))
        .collect();
    fields
        .chunks_exact(5)
        .map(|c| Case {
            name: c[0],
            script: c[1],
            stdout: c[2],
            code: c[3].parse().expect("code"),
            whitespace: c[4].contains('w'),
        })
        .collect()
}

enum Outcome {
    Pass,
    /// Comme bash, à ceci près : mort par signal chez lui, code 128 + n ici.
    Signalled,
    Output,
    Code(i32),
    Timeout,
    Spawn(std::io::Error),
}

fn same(expected: &str, got: &str, whitespace: bool) -> bool {
    if whitespace {
        expected.split_whitespace().eq(got.split_whitespace())
    } else {
        expected == got
    }
}

/// Le PATH de nacre, celui de l'oracle dans gen.py : un dossier absent.
const NO_PATH: &str = "/nacre-compat-sans-outil";
/// Ce qui remplace le dossier de travail dans les sorties comparées.
const CWD_MARK: &str = "@CWD@";

/// Les chemins d'Unix que des cas emploient sans rien en attendre d'autre
/// que d'exister (`cd /usr`, `[ /bin/sh -ef /bin/sh ]`) : créés vides s'ils
/// manquent, là où le volume le permet.
fn unix_landmarks() {
    for dir in ["/usr", "/bin", "/etc"] {
        let _ = fs::create_dir_all(dir);
    }
    for file in ["/bin/sh", "/etc/os-release"] {
        if !Path::new(file).exists() {
            let _ = fs::write(file, b"");
        }
    }
}

fn run(brush: &str, work: &Path, case: &Case<'_>) -> std::io::Result<Outcome> {
    let cwd = work.join("c");
    if cwd.exists() {
        fs::remove_dir_all(&cwd)?;
    }
    fs::create_dir_all(&cwd)?;
    let script = work.join("script.sh");
    fs::write(&script, case.script)?;
    let out = work.join("sortie.txt");

    let mut command = Command::new(brush);
    command
        .args(["--norc", "--noprofile"])
        .current_dir(&cwd)
        .env_clear()
        .env("LC_ALL", "C")
        .env("PS1", "test$ ")
        .env("PATH", NO_PATH)
        .env("HOME", &cwd)
        .stdin(File::open(&script)?)
        .stdout(File::create(&out)?)
        .stderr(Stdio::null());
    #[cfg(target_os = "silex")]
    {
        use std::os::silex::process::CommandExt as _;
        command.quota(32 << 20);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return Ok(Outcome::Spawn(err)),
    };
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Outcome::Timeout);
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    // Comme gen.py pour la sortie attendue : le dossier de travail, qui n'a
    // pas le même chemin sur l'hôte, est remplacé par une marque.
    let got = String::from_utf8_lossy(&fs::read(&out)?).replace(&*cwd.to_string_lossy(), CWD_MARK);
    let code = status.code().unwrap_or(-1);
    Ok(if !same(case.stdout, &got, case.whitespace) {
        Outcome::Output
    } else if case.code < 0 && code == 128 - case.code {
        // bash est mort du signal n (code -n chez l'oracle) : un processus de
        // Silex n'a pas de mort par signal, l'action par défaut y sort avec
        // 128 + n. Compté à part.
        Outcome::Signalled
    } else if code != case.code {
        Outcome::Code(code)
    } else {
        Outcome::Pass
    })
}

fn short(text: &str) -> String {
    text.chars().take(WIDTH).collect()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let (Some(brush), Some(work)) = (args.get(1), args.get(2)) else {
        eprintln!("usage : brush-compat <brush> <dossier> [premier] [nombre]");
        return ExitCode::from(2);
    };
    let work = Path::new(work).join("compat");
    let all = cases();
    unix_landmarks();
    let first: usize = args.get(3).map_or(0, |a| a.parse().expect("premier"));
    let count: usize = args
        .get(4)
        .map_or(all.len(), |a| a.parse().expect("nombre"));
    let started = Instant::now();
    let (mut pass, mut seen, mut signalled) = (0usize, 0usize, 0usize);
    let mut per_file: Vec<(&str, usize, usize)> = Vec::new();
    let mut stdout = std::io::stdout().lock();
    for case in all.iter().skip(first).take(count) {
        seen += 1;
        let file = case.name.split(": ").next().unwrap_or("");
        if per_file.last().is_none_or(|(f, _, _)| *f != file) {
            per_file.push((file, 0, 0));
        }
        let outcome = match run(brush, &work, case) {
            Ok(outcome) => outcome,
            Err(err) => Outcome::Spawn(err),
        };
        let entry = per_file.last_mut().expect("fichier");
        entry.2 += 1;
        let why = match outcome {
            Outcome::Pass => {
                pass += 1;
                entry.1 += 1;
                continue;
            }
            Outcome::Signalled => {
                signalled += 1;
                format!("mort par signal vue comme code {}", 128 - case.code)
            }
            Outcome::Output => "sortie".to_owned(),
            Outcome::Code(code) => format!("code {code} au lieu de {}", case.code),
            Outcome::Timeout => "échéance".to_owned(),
            Outcome::Spawn(err) => format!("lancement : {err}"),
        };
        let _ = writeln!(stdout, "{}", short(&format!("KO {} [{why}]", case.name)));
    }
    for (file, ok, total) in &per_file {
        let _ = writeln!(
            stdout,
            "{}",
            short(&format!("fichier {file} : {ok}/{total}"))
        );
    }
    let _ = writeln!(
        stdout,
        "compat : {pass}/{seen} cas comme bash ; écarts : {}, dont {signalled} morts par signal vues comme 128 + n ; {} ms",
        seen - pass,
        started.elapsed().as_millis()
    );
    ExitCode::SUCCESS
}
