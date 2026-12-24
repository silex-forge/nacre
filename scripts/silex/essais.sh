#!/usr/bin/env bash
# Essais de nacre sous Silex (QEMU) : `-c 'echo bonjour'`, puis le script
# scripts/silex/essais/script.sh, sortie et code de retour comparés.
# Usage : PYRITE=<dépôt de Pyrite> scripts/silex/essais.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
fail=0
# Les lignes du banc de Pyrite (« banc : … ») ne sont pas celles de nacre.
run() { "$here/lancer.sh" "$@" 2>&1 | grep -v '^banc : '; return "${PIPESTATUS[0]}"; }

code=0; out="$(run --norc --noprofile -c 'echo bonjour')" || code=$?
if [[ "$out" == bonjour && $code == 0 ]]; then echo "ok   echo bonjour"; else
    echo "ÉCHEC echo bonjour (code $code) : $out"; fail=1; fi

code=0; out="$(run --script "$here/essais/script.sh")" || code=$?
if [[ "$out" == "$(cat "$here/essais/script.attendu")" && $code == 5 ]]; then echo "ok   script"; else
    echo "ÉCHEC script (code $code, 5 attendu)"; diff <(echo "$out") "$here/essais/script.attendu" || true; fail=1; fi
exit "$fail"
