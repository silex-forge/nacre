#!/usr/bin/env bash
# Essais de nacre sous Silex (QEMU) : `-c 'echo bonjour'`, puis les scripts de
# scripts/silex/essais/ : script.sh, tubes.sh (tubes avec des programmes),
# etages.sh (étages faits de commandes intégrées), fichiers.sh (commandes de
# fichiers), conserve.sh (ce que `rm`, `cp` et `mv` refusent), fils.sh (plus de
# travaux que de fils). Sortie et code de retour
# comparés. Un script passe par les arguments du banc : 4092 octets au plus.
# Usage : PYRITE=<dépôt de Pyrite> scripts/silex/essais.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
fail=0
# Les lignes du banc de Pyrite (« banc : … ») ne sont pas celles de nacre.
run() { "$here/lancer.sh" "$@" 2>&1 | grep -v '^banc : '; return "${PIPESTATUS[0]}"; }

code=0; out="$(run --norc --noprofile -c 'echo bonjour')" || code=$?
if [[ "$out" == bonjour && $code == 0 ]]; then echo "ok   echo bonjour"; else
    echo "ÉCHEC echo bonjour (code $code) : $out"; fail=1; fi

# essai <nom> <code attendu> : essais/<nom>.sh, comparé à essais/<nom>.attendu.
essai() {
    local out code=0
    out="$(run --script "$here/essais/$1.sh")" || code=$?
    if [[ "$out" == "$(cat "$here/essais/$1.attendu")" && $code == "$2" ]]; then echo "ok   $1"; else
        echo "ÉCHEC $1 (code $code, $2 attendu)"
        diff <(echo "$out") "$here/essais/$1.attendu" || true
        fail=1
    fi
}
essai script 143
essai tubes 0
essai etages 0
# Peu de mémoire : un tube ne doit pas y garder tout ce qui le traverse.
PYRITE_QUOTA_ENFANT=$((40 << 20)) essai fichiers 0
essai conserve 0
# De la place pour une trentaine de programmes à la fois.
export PYRITE_MEMOIRE=1024 PYRITE_RESERVE=450M PYRITE_QUOTA=400M PYRITE_QUOTA_ENFANT=$((350 << 20))
essai fils 0
exit "$fail"
