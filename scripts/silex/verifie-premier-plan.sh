#!/usr/bin/env bash
# Les appels qui changent le premier plan du terminal dans nacre : ceux que
# liste l'en-tête de brush-core/src/sys/silex/front.rs, et aucun autre.
# Échoue si un appel apparaît, disparaît ou change de fichier.
set -euo pipefail
cd "$(dirname "$0")/../.."
attendu='brush-core/src/sys/silex/process.rs set_foreground 2
brush-core/src/sys/silex/process.rs tty_foreground 2
brush-core/src/sys/silex/terminal.rs set_foreground 2'
trouve=$(
    grep -rnoE '(set_foreground|tty_foreground)\(' --include='*.rs' . |
        grep -v '^\./brush-core/src/sys/silex/front\.rs:' |
        sed -E 's#^\./([^:]+):[0-9]+:(set_foreground|tty_foreground)\(#\1 \2#' |
        sort | uniq -c | awk '{print $2, $3, $1}'
)
if [[ "$trouve" != "$attendu" ]]; then
    echo "appels qui changent le premier plan : la liste de front.rs n'est plus juste" >&2
    diff <(echo "$attendu") <(echo "$trouve") >&2 || true
    exit 1
fi
echo "premier plan : appels conformes à front.rs"
