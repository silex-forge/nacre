#!/usr/bin/env bash
# La suite de compatibilité de brush sous Silex : le sous-ensemble des cas
# que bash mène sans outil externe (compat/gen.py, bash de l'hôte pour
# oracle), lancé par un porteur (compat/porteur, programme std construit par
# scripts/std.sh de Pyrite) qui donne chaque script à nacre sur son entrée.
#
# Usage : PYRITE=<dépôt de Pyrite> scripts/silex/compat.sh [premier cas] [nombre]
# Prérequis : ceux de lancer.sh ; python3 avec yaml, bash. PYRITE_SANS_KVM=1
# pour l'émulation.
set -euo pipefail
pyrite="${PYRITE:?PYRITE : chemin du dépôt de Pyrite}"
pyrite="$(cd "$pyrite" && pwd)"
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
nacre="${CARGO_TARGET_DIR:-$root/target/silex-cible}/x86_64-unknown-silex/release/nacre"
rel="$pyrite/target/exemples/x86_64-unknown-silex/release"
# cases.bin et le dossier de travail de gen.py sont produits, pas suivis :
# refaits quand un cas ou gen.py est plus récent.
cases="$root/brush-shell/tests/cases/compat"
if [[ ! -f "$here/compat/cases.bin" ]] ||
    [[ -n "$(find "$cases" "$here/compat/gen.py" -newer "$here/compat/cases.bin" -print -quit)" ]]; then
    python3 "$here/compat/gen.py" "$cases" "$here/compat/cases.bin" >&2
fi
cd "$pyrite"
scripts/std.sh "$here/compat/porteur" >&2
PYRITE_DELAI=${PYRITE_DELAI:-2400} PYRITE_PROGRAMMES="nacre=$nacre" \
    exec scripts/silex-run.sh "$rel/brush-compat" nacre /Documents "$@"
