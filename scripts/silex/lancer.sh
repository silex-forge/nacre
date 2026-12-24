#!/usr/bin/env bash
# Lance nacre sous Silex (QEMU), par scripts/silex-run.sh de Pyrite, avec
# nacre lui-même et `std-enfant` (exemples/enfant de Pyrite) dans l'image de
# démarrage, comme commandes externes.
#
# Usage : PYRITE=<dépôt de Pyrite> scripts/silex/lancer.sh <arguments de nacre…>
#         PYRITE=… scripts/silex/lancer.sh --script <fichier>
# (le fichier passe par -c). PYRITE_SANS_KVM=1 pour l'émulation.
# Prérequis : scripts/silex/construire.sh, et dans Pyrite ceux de
# scripts/silex-run.sh plus `scripts/std.sh exemples/enfant`.
set -euo pipefail
pyrite="${PYRITE:?PYRITE : chemin du dépôt de Pyrite}"
pyrite="$(cd "$pyrite" && pwd)"
root="$(cd "$(dirname "$0")/../.." && pwd)"
nacre="${CARGO_TARGET_DIR:-$root/target/silex-cible}/x86_64-unknown-silex/release/nacre"
rel="$pyrite/target/exemples/x86_64-unknown-silex/release"
if [[ "${1:-}" == --script ]]; then
    set -- --norc --noprofile -c "$(cat "$2")"
fi
cd "$pyrite"
PYRITE_PROGRAMMES="std-enfant=$rel/std-enfant nacre=$nacre ${NACRE_PROGRAMMES:-}" \
    exec scripts/silex-run.sh "$nacre" "$@"
