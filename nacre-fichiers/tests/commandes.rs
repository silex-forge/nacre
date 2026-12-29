//! Essais des commandes de fichiers, lancées par un vrai shell dans un
//! dossier neuf : code de retour, sortie, erreurs et effet sur le disque.

#![cfg(test)]
#![allow(clippy::panic_in_result_fn, clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result};
use brush_builtins::{BuiltinSet, ShellBuilderExt as _};
use brush_core::openfiles::OpenFiles;

/// Ce qu'un script a rendu.
#[derive(PartialEq, Eq)]
struct Ran {
    status: u8,
    out: Vec<u8>,
    err: String,
}

impl Ran {
    /// La sortie, quand elle est du texte.
    fn text(&self) -> &str {
        std::str::from_utf8(&self.out).unwrap()
    }
}

impl std::fmt::Debug for Ran {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let out: String = self.out.escape_ascii().to_string();
        let shown: String = out.chars().take(300).collect();
        let (status, length) = (self.status, self.out.len());
        write!(f, "code {status}, {length} octets : {shown}\n{}", self.err)
    }
}

/// Le résultat attendu d'un script.
fn ran(status: u8, out: impl AsRef<[u8]>, err: &str) -> Ran {
    Ran {
        status,
        out: out.as_ref().to_vec(),
        err: err.into(),
    }
}

/// Lance `script` dans `dir`, avec les commandes de fichiers et celles de brush.
async fn run(dir: &Path, script: &str) -> Result<Ran> {
    let mut shell = brush_core::Shell::builder()
        .default_builtins(BuiltinSet::BashMode)
        .build()
        .await?;
    for (name, registration) in nacre_fichiers::file_builtins() {
        shell.builtins_mut().register(name, registration);
    }
    shell.set_working_dir(dir)?;

    let captured = tempfile::tempdir()?;
    let (out, err) = (captured.path().join("out"), captured.path().join("err"));
    let mut params = shell.default_exec_params();
    params.set_fd(OpenFiles::STDIN_FD, brush_core::openfiles::null()?);
    params.set_fd(OpenFiles::STDOUT_FD, fs::File::create(&out)?.into());
    params.set_fd(OpenFiles::STDERR_FD, fs::File::create(&err)?.into());
    // Une commande qui ne finit pas échoue, sans remplir le disque.
    let source = brush_core::SourceInfo::default();
    let ended = shell.run_string(script, &source, &params);
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), ended)
        .await
        .with_context(|| format!("sans fin : {script}"))??;
    Ok(Ran {
        status: result.exit_code.into(),
        out: fs::read(out)?,
        err: String::from_utf8(fs::read(err)?)?,
    })
}

/// Un dossier neuf avec ces fichiers (un nom qui finit par `/` : un dossier).
fn tree(files: &[(&str, &str)]) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    for (name, content) in files {
        let path = dir.path().join(name);
        if name.ends_with('/') {
            fs::create_dir_all(path)?;
        } else {
            fs::write(path, content)?;
        }
    }
    Ok(dir)
}

/// Les lignes de ces numéros.
fn numbered(numbers: std::ops::RangeInclusive<u32>) -> String {
    let lines: Vec<_> = numbers.map(|n| format!("ligne {n}\n")).collect();
    lines.concat()
}

/// Lance chaque script dans l'ordre et compare ce qu'il rend.
async fn check(dir: &tempfile::TempDir, cases: &[(&str, Ran)]) -> Result<()> {
    for (script, expected) in cases {
        assert_eq!(&run(dir.path(), script).await?, expected, "{script}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn every_command_is_listed_and_documented() -> Result<()> {
    let dir = tree(&[])?;
    let help = run(dir.path(), "help").await?;
    let listed: Vec<_> = help.text().split_whitespace().collect();
    for name in [
        "cat", "clear", "cp", "head", "ls", "mkdir", "mv", "pwd", "rm", "rmdir", "stat", "tail",
        "touch", "wc",
    ] {
        assert!(listed.contains(&name), "{name} : absente de help");
        let own = run(dir.path(), &format!("help {name}")).await?;
        assert_eq!(own.status, 0, "help {name}");
        assert!(own.text().contains(name), "help {name} : {own:?}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn ls_lists_by_name() -> Result<()> {
    let dir = tree(&[
        ("b", ""),
        ("a", ""),
        (".cache", ""),
        ("d/", ""),
        ("d/x", ""),
    ])?;
    check(
        &dir,
        &[
            ("ls", ran(0, "a\nb\nd\n", "")),
            ("ls -1", ran(0, "a\nb\nd\n", "")),
            ("ls -a", ran(0, ".\n..\n.cache\na\nb\nd\n", "")),
            ("ls d", ran(0, "x\n", "")),
            ("ls b a", ran(0, "a\nb\n", "")),
            ("ls d a", ran(0, "a\n\nd:\nx\n", "")),
            ("ls d d", ran(0, "d:\nx\n\nd:\nx\n", "")),
            (
                "ls absent a",
                ran(
                    2,
                    "a\n",
                    "ls: cannot access 'absent': No such file or directory\n",
                ),
            ),
        ],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn ls_long_shows_type_size_date_and_name() -> Result<()> {
    let dir = tree(&[("petit", "abc"), ("grand", &"x".repeat(1234)), ("d/", "")])?;
    let listed = run(dir.path(), "ls -la").await?;
    assert_eq!((listed.status, listed.err.as_str()), (0, ""));
    let rows: Vec<Vec<&str>> = listed
        .text()
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    let names: Vec<_> = rows.iter().map(|row| row[4]).collect();
    assert_eq!(names, [".", "..", "d", "grand", "petit"]);
    assert_eq!((rows[2][0], rows[3][0]), ("drw", "-rw"));
    assert_eq!((rows[3][1], rows[4][1]), ("1234", "3"));
    // Date et heure de modification, en temps universel.
    let now = jiff::Timestamp::now().strftime("%Y-").to_string();
    assert!(rows[4][2].starts_with(&now), "{:?}", rows[4]);
    // Les tailles sont alignées à droite.
    let ends: Vec<_> = listed
        .text()
        .lines()
        .map(|l| l.find(&now).unwrap())
        .collect();
    assert!(ends.iter().all(|end| *end == ends[0]), "{listed:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn names_with_control_characters_do_not_reach_the_terminal() -> Result<()> {
    let dir = tree(&[])?;
    check(
        &dir,
        &[(
            "ls $'a\\e[2Jb'",
            ran(
                2,
                "",
                "ls: cannot access 'a?[2Jb': No such file or directory\n",
            ),
        )],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn cat_copies_files_and_its_input() -> Result<()> {
    let dir = tree(&[("a", "un\n"), ("b", "deux"), ("d/", "")])?;
    check(
        &dir,
        &[
            ("cat a b", ran(0, "un\ndeux", "")),
            ("cat < a", ran(0, "un\n", "")),
            ("echo x | cat a - b", ran(0, "un\nx\ndeux", "")),
            ("cat a | cat | cat", ran(0, "un\n", "")),
            ("cat -- a", ran(0, "un\n", "")),
            (
                "cat absent a",
                ran(1, "un\n", "cat: absent: No such file or directory\n"),
            ),
            ("cat d", ran(1, "", "cat: d: Is a directory\n")),
            ("cat ''", ran(1, "", "cat: '': No such file or directory\n")),
            // Un fichier ajouté à lui-même ne grandit pas sans fin.
            ("cat a >> a", ran(0, "", "")),
            ("cat a", ran(0, "un\nun\n", "")),
            ("cat < a >> a", ran(0, "", "")),
            ("cat a", ran(0, "un\nun\nun\nun\n", "")),
        ],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_output_is_an_error() -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let dir = tree(&[("a", "un\n")])?;
    check(
        &dir,
        &[(
            "cat a > /dev/full",
            ran(1, "", "cat: write error: No space left on device\n"),
        )],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn head_and_tail_cut_at_lines() -> Result<()> {
    let long = numbered(1..=20000);
    let dir = tree(&[("long", &long), ("court", "a\nb"), ("vide", ""), ("d/", "")])?;
    let first = numbered(1..=10);
    let last = numbered(19991..=20000);
    check(
        &dir,
        &[
            ("head long", ran(0, &first, "")),
            ("tail long", ran(0, &last, "")),
            ("cat long | head -n 2", ran(0, "ligne 1\nligne 2\n", "")),
            (
                "cat long | tail -n 2",
                ran(0, "ligne 19999\nligne 20000\n", ""),
            ),
            ("tail -n 15000 long | head -n 1", ran(0, "ligne 5001\n", "")),
            ("head -n 0 long", ran(0, "", "")),
            ("tail -n 0 long", ran(0, "", "")),
            ("head -n 5 court", ran(0, "a\nb", "")),
            ("tail -n 1 court", ran(0, "b", "")),
            ("tail -n 5 court", ran(0, "a\nb", "")),
            ("tail vide", ran(0, "", "")),
            (
                "head -n 1 court long",
                ran(0, "==> court <==\na\n\n==> long <==\nligne 1\n", ""),
            ),
            (
                "tail absent",
                ran(
                    1,
                    "",
                    "tail: cannot open 'absent': No such file or directory\n",
                ),
            ),
            (
                "head d",
                ran(1, "", "head: error reading 'd': Is a directory\n"),
            ),
        ],
    )
    .await?;
    for command in ["head", "tail"] {
        for count in [
            "-n",
            "-n deux long",
            "-n -1 long",
            "-n 99999999999999999999 long",
        ] {
            let refused = run(dir.path(), &format!("{command} {count}")).await?;
            assert_eq!(refused.status, 2, "{command} {count} : {refused:?}");
            assert!(refused.out.is_empty() && !refused.err.is_empty());
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn wc_counts() -> Result<()> {
    let dir = tree(&[("a", "un deux\ntrois\n"), ("b", " x\ty"), ("d/", "")])?;
    check(
        &dir,
        &[
            ("wc a", ran(0, " 2  3 14 a\n", "")),
            ("wc -l a", ran(0, "2 a\n", "")),
            ("wc -w < a", ran(0, "3\n", "")),
            ("wc -c -l b", ran(0, "0 4 b\n", "")),
            ("wc -lwc b", ran(0, "0 2 4 b\n", "")),
            (
                "wc a b",
                ran(0, " 2  3 14 a\n 0  2  4 b\n 2  5 18 total\n", ""),
            ),
            (
                "wc -l absent",
                ran(1, "", "wc: absent: No such file or directory\n"),
            ),
            ("wc -l d", ran(1, "", "wc: d: Is a directory\n")),
        ],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn mkdir_and_rmdir() -> Result<()> {
    let dir = tree(&[("f", "")])?;
    check(
        &dir,
        &[
            ("mkdir a b", ran(0, "", "")),
            (
                "mkdir a",
                ran(1, "", "mkdir: cannot create directory 'a': File exists\n"),
            ),
            (
                "mkdir x/y",
                ran(
                    1,
                    "",
                    "mkdir: cannot create directory 'x/y': No such file or directory\n",
                ),
            ),
            ("mkdir -p x/y a", ran(0, "", "")),
            (
                "mkdir -p f",
                ran(1, "", "mkdir: cannot create directory 'f': File exists\n"),
            ),
            (
                "rmdir x",
                ran(1, "", "rmdir: failed to remove 'x': Directory not empty\n"),
            ),
            (
                "rmdir f",
                ran(1, "", "rmdir: failed to remove 'f': Not a directory\n"),
            ),
            ("rmdir x/y x a b", ran(0, "", "")),
            ("ls", ran(0, "f\n", "")),
        ],
    )
    .await
}

/// Un script qui échoue avec ce message.
fn fails<'a>(script: &'a str, err: &str) -> (&'a str, Ran) {
    (script, ran(1, "", &format!("{err}\n")))
}

/// Un script qui réussit sans rien dire.
fn quiet(script: &str) -> (&str, Ran) {
    (script, ran(0, "", ""))
}

/// Un script qui réussit et écrit `out`.
fn writes<'a>(script: &'a str, out: &str) -> (&'a str, Ran) {
    (script, ran(0, out, ""))
}

#[tokio::test(flavor = "multi_thread")]
async fn rm_removes_files_only() -> Result<()> {
    let dir = tree(&[("a", ""), ("b", ""), ("c", ""), ("d/", ""), ("d/f", "x")])?;
    let all = "a\nb\nc\nd\n";
    check(
        &dir,
        &[
            fails("rm -r d", "rm: -r is not supported yet"),
            fails("rm -rf d a", "rm: -r is not supported yet"),
            fails("rm -R d", "rm: -r is not supported yet"),
            fails("rm d", "rm: cannot remove 'd': Is a directory"),
            fails("rm -f d", "rm: cannot remove 'd': Is a directory"),
            // Refusés sur le nom seul, `-f` ou pas.
            fails("rm ''", "rm: refusing '': empty name"),
            fails("rm -f ''", "rm: refusing '': empty name"),
            fails("rm b/", "rm: refusing 'b/': the name ends with '/'"),
            fails("rm -f d/", "rm: refusing 'd/': the name ends with '/'"),
            fails(
                "rm absent/",
                "rm: refusing 'absent/': the name ends with '/'",
            ),
            fails("rm .", "rm: refusing '.': not a file name"),
            fails("rm d/..", "rm: refusing 'd/..': the name contains '..'"),
            // Le système peut remonter sans regarder si le dossier existe.
            fails(
                "rm absent/../b",
                "rm: refusing 'absent/../b': the name contains '..'",
            ),
            fails(
                "rm -f a/../b",
                "rm: refusing 'a/../b': the name contains '..'",
            ),
            writes("ls", all),
            writes("cat d/f", "x"),
            fails("rm", "rm: missing operand"),
            quiet("rm -f"),
            quiet("rm a"),
            // Un échec n'arrête pas la suite.
            fails("rm a b", "rm: cannot remove 'a': No such file or directory"),
            quiet("rm -f a"),
            writes("ls", "c\nd\n"),
        ],
    )
    .await
}

/// Ce que `cp` et `mv` refusent tous deux, sans rien changer.
#[tokio::test(flavor = "multi_thread")]
async fn cp_and_mv_refuse_before_touching_anything() -> Result<()> {
    for command in ["cp", "mv"] {
        let dir = tree(&[
            ("a", "un"),
            ("b", "deux"),
            ("d/", ""),
            ("d/a", "d/a"),
            ("e/", ""),
        ])?;
        let missing = "No such file or directory";
        for (arguments, reason) in [
            ("a", "missing destination after 'a'"),
            ("a b e", "one file at a time: extra operand 'e'"),
            ("'' n", "refusing '': empty name"),
            ("a ''", "refusing '': empty name"),
            ("a/ n", "refusing 'a/': the name ends with '/'"),
            ("d/ n", "refusing 'd/': the name ends with '/'"),
            (". e", "refusing '.': not a file name"),
            ("d/.. e", "refusing 'd/..': the name contains '..'"),
            (
                "absent/../a n",
                "refusing 'absent/../a': the name contains '..'",
            ),
            (
                "a absent/../n",
                "refusing 'absent/../n': the name contains '..'",
            ),
            ("a ../n", "refusing '../n': the name contains '..'"),
            ("a ..", "refusing '..': the name contains '..'"),
            ("a e/..", "refusing 'e/..': the name contains '..'"),
            ("a e/../", "refusing 'e/../': the name contains '..'"),
            // La barre finale promet un dossier.
            ("a b/", "refusing 'b/': not an existing directory"),
            ("a neuf/", "refusing 'neuf/': not an existing directory"),
            ("a neuf/.", "refusing 'neuf/.': not an existing directory"),
            ("a neuf/./", "refusing 'neuf/./': not an existing directory"),
            ("a b/.", "refusing 'b/.': not an existing directory"),
            // Une destination qui existe n'est jamais remplacée.
            ("a b", "cannot create 'b': File exists"),
            ("a a", "cannot create 'a': File exists"),
            ("a ./a", "cannot create './a': File exists"),
            ("a d", "cannot create 'd/a': File exists"),
            ("a d/", "cannot create 'd/a': File exists"),
            ("a .", "cannot create './a': File exists"),
            ("d n", "'d' is a directory: not supported yet"),
            ("d e", "'d' is a directory: not supported yet"),
            ("absent n", &format!("cannot access 'absent': {missing}")),
        ] {
            let script = format!("{command} {arguments}");
            let expected = format!("{command}: {reason}\n");
            assert_eq!(
                run(dir.path(), &script).await?,
                ran(1, "", &expected),
                "{script}"
            );
        }
        let absent = run(dir.path(), &format!("{command} a absent/n")).await?;
        assert!(absent.status == 1 && absent.err.ends_with(&format!("{missing}\n")));
        check(
            &dir,
            &[
                writes(
                    "ls -a . d e",
                    ".:\n.\n..\na\nb\nd\ne\n\nd:\n.\n..\na\n\ne:\n.\n..\n",
                ),
                writes("cat a b d/a", "undeuxd/a"),
            ],
        )
        .await?;
    }
    let dir = tree(&[("d/", ""), ("a", "un")])?;
    check(
        &dir,
        &[
            fails("cp -r d n", "cp: -r is not supported yet"),
            fails("cp -R a n", "cp: -r is not supported yet"),
            writes("ls", "a\nd\n"),
        ],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn cp_and_mv_give_a_file_a_new_place() -> Result<()> {
    let dir = tree(&[("a", "un"), ("vide", ""), ("d/", ""), ("e/", "")])?;
    check(
        &dir,
        &[
            quiet("cp a b"),
            quiet("cp a d"),
            quiet("cp vide d/"),
            quiet("cp d/a e/c"),
            writes("cat a b d/a d/vide e/c", "unununun"),
            quiet("mv b n"),
            quiet("mv n e/"),
            quiet("mv e/c d/."),
            quiet("mv d/c ."),
            writes("ls . d e", ".:\na\nc\nd\ne\nvide\n\nd:\na\nvide\n\ne:\nn\n"),
            writes("cat c e/n", "unun"),
        ],
    )
    .await
}

/// Aucun lien n'est suivi, ni supprimé, ni remplacé, barre finale ou pas.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn links_are_refused() -> Result<()> {
    use std::os::unix::fs::symlink;

    let dir = tree(&[("a", "un"), ("d/", ""), ("d/f", "x")])?;
    let at = |name: &str| dir.path().join(name);
    symlink("a", at("l"))?;
    symlink("d", at("ld"))?;
    symlink("absent", at("rompu"))?;
    check(
        &dir,
        &[
            fails("rm l", "rm: cannot remove 'l': not a regular file"),
            fails("rm ld/", "rm: refusing 'ld/': the name ends with '/'"),
            fails("cp l n", "cp: 'l' is not a regular file"),
            fails("mv l n", "mv: 'l' is not a regular file"),
            fails("cp a rompu", "cp: cannot create 'rompu': File exists"),
            fails("mv a rompu", "mv: cannot create 'rompu': File exists"),
            fails("cp a ld", "cp: cannot create 'ld': File exists"),
            fails("cp a ld/", "cp: refusing 'ld/': not an existing directory"),
            fails("mv a ld/", "mv: refusing 'ld/': not an existing directory"),
            writes("cat a d/f", "unx"),
            writes("ls . d", ".:\na\nd\nl\nld\nrompu\n\nd:\nf\n"),
        ],
    )
    .await
}

/// Ce qui ne peut être classé est refusé, et une copie n'ouvre pas une source
/// privée à d'autres.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn cp_and_mv_keep_to_the_rights() -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tree(&[("a", "un"), ("ferme/", ""), ("ferme/a", "deux")])?;
    let at = |name: &str| dir.path().join(name);
    let set = |name: &str, mode| fs::set_permissions(at(name), fs::Permissions::from_mode(mode));
    set("a", 0o700)?;
    set("ferme", 0o600)?;
    let readable = fs::metadata(at("ferme/a")).is_ok();
    let denied = "Permission denied";
    let outcome = check(
        &dir,
        &[
            fails(
                "cp a ferme/a",
                &format!("cp: cannot access 'ferme/a': {denied}"),
            ),
            fails(
                "mv a ferme/a",
                &format!("mv: cannot access 'ferme/a': {denied}"),
            ),
            fails(
                "cp ferme/a n",
                &format!("cp: cannot access 'ferme/a': {denied}"),
            ),
            fails(
                "rm -f ferme/a",
                &format!("rm: cannot remove 'ferme/a': {denied}"),
            ),
        ],
    )
    .await;
    set("ferme", 0o755)?;
    // Un administrateur a tous les droits : rien à essayer.
    if !readable {
        outcome?;
    }
    check(&dir, &[quiet("cp a n"), writes("cat ferme/a n", "deuxun")]).await?;
    assert_eq!(fs::metadata(at("n"))?.permissions().mode() & 0o777, 0o700);
    Ok(())
}

/// Un fichier que le système dit vide et qui se lit pourtant : lu comme un
/// flux, mais pas copié, sa taille n'étant pas connue.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_unknown_size_is_read_but_not_copied() -> Result<()> {
    let Ok(version) = fs::read("/proc/version") else {
        return Ok(());
    };
    let dir = tree(&[])?;
    check(
        &dir,
        &[
            ("cat /proc/version", ran(0, &version, "")),
            ("cat < /proc/version", ran(0, &version, "")),
            ("head /proc/version", ran(0, &version, "")),
            ("tail /proc/version", ran(0, &version, "")),
            fails(
                "cp /proc/version n",
                "cp: cannot copy '/proc/version': its size is not known",
            ),
            quiet("ls"),
        ],
    )
    .await
}

/// Une source qui finit avant la taille que le système en dit (`/sys` sous
/// Linux) : l'erreur est dite, et la copie incomplète reste, ce qui est dit.
#[tokio::test(flavor = "multi_thread")]
async fn cp_leaves_and_reports_an_incomplete_copy() -> Result<()> {
    let source = "/sys/class/net/lo/mtu";
    let Ok(text) = fs::read(source) else {
        return Ok(());
    };
    let dir = tree(&[])?;
    check(
        &dir,
        &[
            fails(
                &format!("cp {source} n"),
                &format!(
                    "cp: error reading '{source}': Unexpected end of file\n\
                     cp: incomplete copy left at 'n'"
                ),
            ),
            ("cat n", ran(0, &text, "")),
        ],
    )
    .await
}

/// `head` ne prend d'une entrée redirigée que ce qu'il écrit.
#[tokio::test(flavor = "multi_thread")]
async fn head_leaves_the_rest_of_its_input() -> Result<()> {
    let text = numbered(1..=20000);
    let dir = tree(&[("f", &text)])?;
    check(
        &dir,
        &[
            writes("{ head -n 1; cat; } < f", &text),
            writes("{ head -n 5000; head -n 0; cat; } < f", &text),
            writes("{ head -n 2 > /dev/null; head -n 1; } < f", "ligne 3\n"),
        ],
    )
    .await
}

/// Un nom vide n'est le nom de rien, pour aucune commande.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_name_is_nothing() -> Result<()> {
    let dir = tree(&[("f", "x")])?;
    let missing = "No such file or directory";
    for (script, status, message) in [
        ("cat ''", 1, "cat: ''"),
        ("ls ''", 2, "ls: cannot access ''"),
        ("stat ''", 1, "stat: cannot access ''"),
        ("head ''", 1, "head: cannot open ''"),
        ("tail ''", 1, "tail: cannot open ''"),
        ("wc ''", 1, "wc: ''"),
        ("touch ''", 1, "touch: cannot touch ''"),
        ("mkdir ''", 1, "mkdir: cannot create directory ''"),
        ("mkdir -p ''", 1, "mkdir: cannot create directory ''"),
    ] {
        let expected = ran(status, "", &format!("{message}: {missing}\n"));
        assert_eq!(run(dir.path(), script).await?, expected, "{script}");
    }
    check(
        &dir,
        &[
            fails("rmdir ''", "rmdir: refusing '': empty name"),
            fails("rmdir .", "rmdir: refusing '.': not a directory name"),
            fails(
                "rmdir x/..",
                "rmdir: refusing 'x/..': the name contains '..'",
            ),
            fails(
                "rmdir absent/../d",
                "rmdir: refusing 'absent/../d': the name contains '..'",
            ),
            fails(
                "touch absent/../n",
                "touch: refusing 'absent/../n': the name contains '..'",
            ),
            fails("touch f/", "touch: cannot touch 'f/': Not a directory"),
            fails(
                "touch neuf/",
                "touch: cannot touch 'neuf/': Not a directory",
            ),
            writes("ls", "f\n"),
        ],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn touch_creates_without_emptying() -> Result<()> {
    let dir = tree(&[("a", "un")])?;
    let old = std::time::SystemTime::UNIX_EPOCH;
    fs::File::options()
        .write(true)
        .open(dir.path().join("a"))?
        .set_modified(old)?;
    check(
        &dir,
        &[
            quiet("touch a n"),
            writes("ls", "a\nn\n"),
            writes("cat a n", "un"),
            (
                "touch absent/n",
                ran(
                    1,
                    "",
                    "touch: cannot touch 'absent/n': No such file or directory\n",
                ),
            ),
        ],
    )
    .await?;
    assert_ne!(fs::metadata(dir.path().join("a"))?.modified()?, old);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stat_describes() -> Result<()> {
    let dir = tree(&[("a", "un\n"), ("d/", "")])?;
    let file = run(dir.path(), "stat a").await?;
    assert_eq!(file.status, 0);
    assert!(
        file.text().starts_with(
            "  File: a\n  Type: regular file\n  Size: 3\nAccess: read-write\nModify: "
        ),
        "{file:?}"
    );
    assert!(file.text().ends_with(" UTC\n"), "{file:?}");
    assert!(
        run(dir.path(), "stat d")
            .await?
            .text()
            .contains("directory")
    );
    check(
        &dir,
        &[(
            "stat absent",
            ran(
                1,
                "",
                "stat: cannot access 'absent': No such file or directory\n",
            ),
        )],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_erases_the_screen() -> Result<()> {
    let dir = tree(&[])?;
    check(&dir, &[("clear", ran(0, "\x1b[H\x1b[2J\x1b[3J", ""))]).await
}

/// Un service qui refuse : ici, un dossier que l'utilisateur ne peut écrire.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_right_is_reported() -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tree(&[("d/", ""), ("d/f", "x")])?;
    let closed = dir.path().join("d");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o555))?;
    // Un administrateur a tous les droits : rien à essayer.
    if fs::write(closed.join("sonde"), "").is_ok() {
        return Ok(());
    }
    let outcome = check(
        &dir,
        &[
            (
                "rm d/f",
                ran(1, "", "rm: cannot remove 'd/f': Permission denied\n"),
            ),
            (
                "touch d/n",
                ran(1, "", "touch: cannot touch 'd/n': Permission denied\n"),
            ),
            (
                "mkdir d/n",
                ran(
                    1,
                    "",
                    "mkdir: cannot create directory 'd/n': Permission denied\n",
                ),
            ),
            (
                "cp d/f d/n",
                ran(1, "", "cp: cannot create 'd/n': Permission denied\n"),
            ),
            (
                "mv d/f n",
                ran(1, "", "mv: cannot move 'd/f' to 'n': Permission denied\n"),
            ),
        ],
    )
    .await;
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755))?;
    outcome
}

/// `ls -l` d'un dossier qui se lit sans se traverser : les noms, et l'échec.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn ls_long_reports_what_it_cannot_read() -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tree(&[("d/", ""), ("d/f", "x")])?;
    let closed = dir.path().join("d");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o400))?;
    let listed = run(dir.path(), "ls -l d").await?;
    let plain = run(dir.path(), "ls d").await?;
    let readable = fs::metadata(closed.join("f")).is_ok();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755))?;
    if readable {
        return Ok(());
    }
    assert_eq!(listed.status, 1, "{listed:?}");
    assert!(listed.text().starts_with("???") && listed.text().ends_with(" f\n"));
    assert_eq!(listed.err, "ls: cannot access 'd/f': Permission denied\n");
    assert_eq!(plain, ran(0, "f\n", ""));
    Ok(())
}

/// Un nom qui commence par `-` se donne après `--`.
#[tokio::test(flavor = "multi_thread")]
async fn a_double_dash_ends_the_options() -> Result<()> {
    let dir = tree(&[("-n", "un\n")])?;
    check(
        &dir,
        &[
            writes("cat -- -n", "un\n"),
            writes("head -- -n", "un\n"),
            writes("tail -- -n", "un\n"),
            writes("wc -l -- -n", "1 -n\n"),
            writes("ls -- -n", "-n\n"),
            quiet("cp -- -n -l"),
            quiet("mv -- -l -m"),
            quiet("mkdir -- -d"),
            quiet("rmdir -- -d"),
            quiet("rm -- -n"),
            writes("ls", "-m\n"),
        ],
    )
    .await
}

/// Des octets quelconques passent tels quels, autour de la taille d'un
/// morceau (16 Kio).
#[tokio::test(flavor = "multi_thread")]
async fn bytes_are_kept_around_a_chunk() -> Result<()> {
    const CHUNK: usize = 16 * 1024;
    for size in [CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK + 7] {
        // Ni texte ni fin de ligne, sauf une au milieu.
        let mut bytes: Vec<u8> = (0..size)
            .map(|n| u8::try_from(n % 251).unwrap() | 0x80)
            .collect();
        let middle = CHUNK - 3;
        bytes[middle] = b'\n';
        let dir = tree(&[])?;
        fs::write(dir.path().join("f"), &bytes)?;
        let (first, last) = bytes.split_at(middle + 1);
        check(
            &dir,
            &[
                ("cat f", ran(0, &bytes, "")),
                ("cat < f", ran(0, &bytes, "")),
                ("cat f | cat", ran(0, &bytes, "")),
                ("head -n 1 f", ran(0, first, "")),
                ("head -n 1 < f", ran(0, first, "")),
                ("tail -n 1 f", ran(0, last, "")),
                ("tail -n 1 < f", ran(0, last, "")),
                ("cat f | tail -n 1", ran(0, last, "")),
                quiet("cp f g"),
            ],
        )
        .await?;
        assert!(
            fs::read(dir.path().join("g"))? == bytes,
            "cp, {size} octets"
        );
    }
    Ok(())
}

/// Une commande qui ajoute au fichier qu'elle lit s'arrête à ce qu'il
/// contenait au départ, même sans fin de ligne, même par l'entrée standard.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_appended_to_itself_is_read_once() -> Result<()> {
    for command in ["cat", "head -n 100000", "tail -n 100000"] {
        for input in ["", "< "] {
            for content in ["un\ndeux", "un\n"] {
                let dir = tree(&[("f", content)])?;
                let script = format!("{command} {input}f >> f");
                assert_eq!(run(dir.path(), &script).await?, ran(0, "", ""), "{script}");
                let twice = content.repeat(2);
                assert_eq!(fs::read_to_string(dir.path().join("f"))?, twice, "{script}");
            }
        }
    }
    Ok(())
}

/// Un fichier redirigé se lit depuis sa position, et `tail` depuis sa fin.
#[tokio::test(flavor = "multi_thread")]
async fn a_redirected_file_is_read_from_where_it_is() -> Result<()> {
    let dir = tree(&[("f", "un\ndeux\ntrois\n")])?;
    check(
        &dir,
        &[
            writes("{ read -r l; cat; } < f", "deux\ntrois\n"),
            writes("{ read -r l; tail; } < f", "deux\ntrois\n"),
            writes("{ read -r l; tail -n 1; } < f", "trois\n"),
            writes("{ cat; cat; tail; } < f", "un\ndeux\ntrois\n"),
        ],
    )
    .await
}

/// Les mots se séparent comme dans la locale C ; un mot peut enjamber deux
/// morceaux, et la dernière ligne n'est comptée que finie.
#[tokio::test(flavor = "multi_thread")]
async fn wc_separates_words_as_the_c_locale() -> Result<()> {
    let dir = tree(&[("v", "a\u{b}b\u{c}c\rd"), ("insecable", "a\u{a0}b")])?;
    let long = "x".repeat(16 * 1024 + 5) + " y\nz";
    fs::write(dir.path().join("long"), &long)?;
    fs::write(dir.path().join("invalide"), b"\xff\xfe \x80\n")?;
    check(
        &dir,
        &[
            writes("wc -w v", "4 v\n"),
            writes("wc -w insecable", "1 insecable\n"),
            writes("wc long", "    1     3 16393 long\n"),
            writes("wc invalide", "1 2 5 invalide\n"),
        ],
    )
    .await
}
