#!/usr/bin/env bash
# Construit nacre pour Silex (x86_64-unknown-silex) avec la std de Pyrite.
#
# Usage : PYRITE=<dépôt de Pyrite> scripts/silex/construire.sh [check|build|clippy] [options de cargo…]
# Résultat : target/silex-cible/x86_64-unknown-silex/release/nacre
#
# Pyrite doit avoir posé sa std corrigée (target/library, par scripts/std.sh)
# et sa getrandom corrigée (target/crates/corrigees, par scripts/crates.sh).
# La chaîne est celle que Pyrite épingle, pas celle de ce dépôt ; la std est
# reconstruite par -Zbuild-std.
#
# Rien de Pyrite n'entre dans les fichiers suivis : la getrandom corrigée
# est donnée à cargo par --config ; cargo récrit alors Cargo.lock (l'entrée
# de getrandom perd sa source), que ce script remet tel qu'il était en
# sortant (le verrou de la cible est gardé sous target/, pour information).
set -euo pipefail
pyrite="${PYRITE:?PYRITE : chemin du dépôt de Pyrite}"
pyrite="$(cd "$pyrite" && pwd)"
root="$(cd "$(dirname "$0")/../.." && pwd)"
sub="${1:-build}"
[[ $# -gt 0 ]] && shift

library="$pyrite/target/library"
getrandom="$pyrite/target/crates/corrigees/getrandom-0.4.4"
[[ -d "$library/std" ]] || {
    echo "std de Pyrite absente ($library) : lancer scripts/std.sh dans Pyrite" >&2
    exit 1
}
[[ -f "$getrandom/Cargo.toml" ]] || {
    echo "getrandom corrigée absente ($getrandom) : lancer scripts/crates.sh dans Pyrite" >&2
    exit 1
}
toolchain="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$pyrite/rust-toolchain.toml")"

out="${CARGO_TARGET_DIR:-$root/target/silex-cible}"
mkdir -p "$out"
# Une construction à la fois par dossier de sortie : deux à la fois se
# voleraient le Cargo.lock du dépôt.
exec 9> "$out/.construire.verrou"
flock 9
# Une construction tuée net n'a pas remis Cargo.lock : sa marque le dit.
if [[ -f "$out/Cargo.lock.en-cours" ]]; then
    cp "$out/Cargo.lock.depot" "$root/Cargo.lock"
    rm -f "$out/Cargo.lock.en-cours"
fi
cp "$root/Cargo.lock" "$out/Cargo.lock.depot"
touch "$out/Cargo.lock.en-cours"
restore() {
    cp "$root/Cargo.lock" "$out/Cargo.lock.cible"
    cp "$out/Cargo.lock.depot" "$root/Cargo.lock"
    rm -f "$out/Cargo.lock.en-cours"
}
trap restore EXIT

# NACRE_TAILLE=z ou s : le profil de publication (déjà LTO, une seule
# unité, symboles retirés, `panic = "abort"`) au niveau d'optimisation pour
# la taille, sans toucher au manifeste. À construire dans un autre dossier
# (CARGO_TARGET_DIR).
small=()
if [[ -n "${NACRE_TAILLE:-}" ]]; then
    small=(--config "profile.release.opt-level='$NACRE_TAILLE'")
fi

cd "$root"
# Aucun chemin de la machine de construction dans le binaire.
remap="--remap-path-prefix=$root=/nacre"
remap+=$'\x1f'"--remap-path-prefix=$pyrite=/pyrite"
remap+=$'\x1f'"--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
CARGO_TARGET_DIR="$out" RUSTC_BOOTSTRAP=1 \
    __CARGO_TESTS_ONLY_SRC_ROOT="$library" \
    CARGO_ENCODED_RUSTFLAGS="$remap" \
    rustup run "$toolchain" cargo "$sub" --manifest-path "$root/Cargo.toml" -p nacre --release \
    --target "$pyrite/toolchain/x86_64-unknown-silex.json" \
    -Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem \
    -Zjson-target-spec \
    --config "patch.crates-io.getrandom.path='$getrandom'" "${small[@]}" "$@"
