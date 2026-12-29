#!/usr/bin/env bash
# Écrit les avis de licence de tout ce que le binaire nacre lie.
#
# Usage :
#   scripts/silex/avis-licences.sh
#       écrit LICENCES-TIERCES.txt : les crates de l'arbre de `nacre` pour
#       x86_64-unknown-silex, lues dans les sources locales de cargo, puis
#       scripts/silex/licences-std.txt. Sans réseau ni Pyrite.
#   PYRITE=<dépôt de Pyrite> scripts/silex/avis-licences.sh std
#       récrit scripts/silex/licences-std.txt (bibliothèque standard liée) ;
#       à relancer quand Pyrite ou sa chaîne changent. La std corrigée doit
#       être posée (scripts/std.sh de Pyrite).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
mode="${1:-nacre}"
case "$mode" in
nacre | std) ;;
*)
    echo "usage : $0 [std]" >&2
    exit 2
    ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Ce que cargo lit de la cible pour filtrer les dépendances ; le nom du
# fichier fait le nom de la cible.
spec="$work/x86_64-unknown-silex.json"
cat > "$spec" <<'JSON'
{
  "arch": "x86_64",
  "data-layout": "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128",
  "llvm-target": "x86_64-unknown-none-elf",
  "os": "silex",
  "panic-strategy": "unwind",
  "target-pointer-width": 64
}
JSON

sysroot=
if [[ "$mode" == nacre ]]; then
    output="$root/LICENCES-TIERCES.txt"
    # RUSTC_BOOTSTRAP : la cible décrite en JSON est une option instable.
    run_cargo() {
        RUSTC_BOOTSTRAP=1 cargo "$@" --manifest-path "$root/Cargo.toml" \
            --locked --offline -Zjson-target-spec
    }
    run_cargo tree -p nacre --target "$spec" -e normal,no-proc-macro \
        --prefix none --format '{p}' > "$work/tree"
    run_cargo metadata --format-version 1 --filter-platform "$spec" \
        > "$work/metadata"
else
    pyrite="${PYRITE:?PYRITE : chemin du dépôt de Pyrite}"
    pyrite="$(cd "$pyrite" && pwd)"
    output="$root/scripts/silex/licences-std.txt"
    channel="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$pyrite/rust-toolchain.toml")"
    sysroot="$(rustup run "$channel" rustc --print sysroot)"
    # Le graphe de la construction réelle, std comprise, sans rien construire.
    PYRITE="$pyrite" CARGO_TARGET_DIR="$work/target" \
        "$root/scripts/silex/construire.sh" build --offline \
        -Zunstable-options --unit-graph > "$work/metadata"
    : > "$work/tree"
fi

python3 -I - "$mode" "$work/tree" "$work/metadata" "$root" "$sysroot" \
    "${pyrite:-}" > "$work/output" <<'PYTHON'
import json
import re
import sys
import tomllib
from pathlib import Path

mode, tree_path, metadata_path, root, sysroot, pyrite = sys.argv[1:]
root = Path(root)
LICENSE_FILE = re.compile(r"(?i)^(licen[cs]e|copying|notice|unlicense)")
# Licences acceptées ; une expression doit pouvoir être satisfaite avec elles
# seules (une branche GPL d'un « OR » n'est pas choisie).
ALLOWED = {
    "0BSD", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "MIT",
    "Unicode-3.0", "Unlicense", "Zlib", "Apache-2.0 WITH LLVM-exception",
}
RULE = "=" * 78


def satisfied(expression):
    expression = expression.replace("/", " OR ")
    tokens = re.findall(r"\(|\)|[^\s()]+", expression)

    def alternative(position):
        value, position = conjunction(position)
        while position < len(tokens) and tokens[position] == "OR":
            other, position = conjunction(position + 1)
            value = value or other
        return value, position

    def conjunction(position):
        value, position = atom(position)
        while position < len(tokens) and tokens[position] == "AND":
            other, position = atom(position + 1)
            value = value and other
        return value, position

    def atom(position):
        if tokens[position] == "(":
            value, position = alternative(position + 1)
            return value, position + 1
        name = tokens[position]
        position += 1
        if position < len(tokens) and tokens[position] == "WITH":
            name = f"{name} WITH {tokens[position + 1]}"
            position += 2
        return name in ALLOWED, position

    value, position = alternative(0)
    return value and position == len(tokens)


def read(path):
    text = path.read_text(encoding="utf-8", errors="replace")
    lines = text.replace("\r\n", "\n").split("\n")
    return "\n".join(line.rstrip() for line in lines).strip("\n")


def license_files(directory):
    return sorted(p for p in directory.iterdir()
                  if p.is_file() and LICENSE_FILE.match(p.name))


def nacre_packages():
    linked = set()
    for line in Path(tree_path).read_text().splitlines():
        words = line.split()
        if words:
            linked.add((words[0], words[1].lstrip("v")))
    for package in json.loads(Path(metadata_path).read_text())["packages"]:
        if (package["name"], package["version"]) in linked \
                and package["name"] not in ("nacre", "nacre-fichiers"):
            yield (package, Path(package["manifest_path"]).parent,
                   package["source"] is None)


def std_packages():
    units = json.loads(Path(metadata_path).read_text())["units"]
    seen = {}
    for unit in units:
        kinds = unit["target"]["kind"]
        if not unit.get("is_std") or "custom-build" in kinds \
                or "proc-macro" in kinds:
            continue
        directory = Path(unit["target"]["src_path"]).parent
        while True:
            manifest = directory / "Cargo.toml"
            if manifest.is_file():
                data = tomllib.loads(manifest.read_text())
                if "package" in data:
                    break
            directory = directory.parent
        package = dict(data["package"])
        # Champs hérités d'un espace de travail (dépôts des projets Silex).
        parent = directory
        while any(isinstance(v, dict) and v.get("workspace")
                  for v in package.values()):
            parent = parent.parent
            manifest = parent / "Cargo.toml"
            if not manifest.is_file():
                continue
            shared = tomllib.loads(manifest.read_text()) \
                .get("workspace", {}).get("package")
            if shared:
                for key, value in package.items():
                    if isinstance(value, dict) and value.get("workspace"):
                        package[key] = shared.get(key)
        package.setdefault("license", None)
        package.setdefault("repository", None)
        local = directory.is_relative_to(Path(pyrite))
        seen[package["name"], package["version"]] = (package, directory, local)
    return seen.values()


# Les crates de la std elle-même relèvent des textes du projet Rust.
library = Path(pyrite) / "target/library" if mode == "std" else None
selected = nacre_packages() if mode == "nacre" else std_packages()

with_files, without_files, rejected, rust_crates = [], [], [], []
for package, directory, local in sorted(
        selected, key=lambda s: (s[0]["name"], s[0]["version"])):
    name, version = package["name"], package["version"]
    if library and directory.is_relative_to(library):
        rust_crates.append(f"{name} {version}")
        continue
    expression = package["license"]
    if not expression or not satisfied(expression):
        rejected.append(f"{name} {version} : {expression or 'inconnue'}")
        continue
    files = license_files(directory)
    # Crate d'un dépôt local (brush, projets Silex) : la licence est à la
    # racine du dépôt.
    parent = directory
    while local and not files and not (parent / ".git").exists() \
            and parent != parent.parent:
        parent = parent.parent
        files = license_files(parent)
    header = [f"{name} {version}", f"Licence : {expression}",
              f"Dépôt : {package['repository'] or 'non indiqué'}"]
    if files:
        with_files.append((header, files))
    else:
        without_files.append(header)

if rejected:
    sys.exit("licences refusées :\n" + "\n".join(rejected))


def section(title):
    print(f"\n{RULE}\n{title}\n{RULE}")


def emit_crates():
    for header, files in with_files:
        section("\n".join(header))
        for path in files:
            print(f"\n--- {path.name} ---\n\n{read(path)}")
    if without_files:
        section("Crates sans fichier de licence dans l'archive")
        for header in without_files:
            print("\n" + "\n".join(header))


if mode == "nacre":
    print("LICENCES TIERCES DE NACRE\n")
    print("Avis des crates liées statiquement dans le binaire nacre pour\n"
          "x86_64-unknown-silex (arbre de cargo filtré pour cette cible, sans\n"
          "les macros procédurales), puis de la bibliothèque standard.\n"
          "Fichier écrit par scripts/silex/avis-licences.sh : ne pas modifier.")
    print(f"\nCrates : {len(with_files) + len(without_files)}")
    emit_crates()
    print()
    print(read(root / "scripts/silex/licences-std.txt"))
else:
    licenses = Path(sysroot) / "share/doc/rust/licenses"
    section("BIBLIOTHÈQUE STANDARD DE RUST (corrigée par Pyrite)")
    print("\n" + "\n".join(rust_crates))
    print("\nLicence : MIT OR Apache-2.0 ; compiler_builtins : MIT AND\n"
          "Apache-2.0 WITH LLVM-exception AND (MIT OR Apache-2.0) ; tables\n"
          "Unicode de core : Unicode-3.0.\n"
          "Dépôt : https://github.com/rust-lang/rust\n"
          "\nCopyright (c) The Rust Project Contributors")
    for text in ("MIT", "Apache-2.0", "LLVM-exception", "Unicode-3.0"):
        print(f"\n--- {text} ---\n\n{read(licenses / (text + '.txt'))}")
    builtins = library / "compiler-builtins/LICENSE.txt"
    print(f"\n--- compiler-builtins/LICENSE.txt ---\n\n{read(builtins)}")
    section("Dépendances de la bibliothèque standard")
    emit_crates()
PYTHON
mv "$work/output" "$output"
chmod 644 "$output"
