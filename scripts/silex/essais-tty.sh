#!/usr/bin/env bash
# Essais de nacre au terminal de Silex (QEMU), par le faux terminal de Pyrite
# (std-tty) : un shell non interactif, lancé seul au terminal.
#
# 1. `^C` arrête un script qui enchaîne des programmes : le programme en
#    cours meurt, la boucle ne continue pas, le shell sort avec 130.
# 2. Le piège INT du script tourne, et son `exit` donne le code.
#
# Usage : PYRITE=<dépôt de Pyrite> scripts/silex/essais-tty.sh
# Prérequis : ceux de demo-tty.sh. PYRITE_SANS_KVM=1 pour l'émulation.
set -euo pipefail
pyrite="${PYRITE:?PYRITE : chemin du dépôt de Pyrite}"
pyrite="$(cd "$pyrite" && pwd)"
root="$(cd "$(dirname "$0")/../.." && pwd)"
nacre="${CARGO_TARGET_DIR:-$root/target/silex-cible}/x86_64-unknown-silex/release/nacre"
rel="$pyrite/target/exemples/x86_64-unknown-silex/release"
fail=0

# session <code attendu> <texte attendu à l'écran> <texte interdit> <script de nacre>
session() {
    local want="$1" seen="$2" never="$3" script="$4" code=0 out
    out="$(cd "$pyrite" && PYRITE_PROGRAMMES="nacre=$nacre std-terminal=$rel/std-terminal" \
        scripts/silex-run.sh "$rel/std-tty" 'delai=60' 'attendre=boucle: ready' 'tape=\x03' \
        -- nacre --norc --noprofile -c "$script" 2>&1)" || code=$?
    local screen
    screen="$(grep '^ecran: ' <<< "$out" || true)"
    if [[ $code == "$want" && "$screen" == *"$seen"* && "$screen" != *"$never"* ]]; then
        echo "ok   $script"
    else
        echo "ÉCHEC (code $code, $want attendu) $script"
        echo "$screen"
        fail=1
    fi
}

session 130 'boucle: ready' 'tour' \
    'for i in 1 2 3; do std-terminal boucle; echo tour $i; done; echo tour fini'
session 7 'piege INT' 'tour' \
    'trap "echo piege INT; exit 7" INT; for i in 1 2 3; do std-terminal boucle; done; echo tour fini'
# 3. De même quand la boucle est dans un sous-shell, dans une substitution,
#    ou en fin de tube : le sous-shell s'arrête, puis le shell. Le piège du
#    sous-shell tourne, puis celui du shell.
session 130 'boucle: ready' 'tour' \
    '( for i in 1 2 3; do std-terminal boucle; echo tour $i; done; echo tour fini ); echo tour apres'
session 130 'boucle: ready' 'tour' \
    'x=$(for i in 1 2 3; do std-terminal boucle >&2; echo tour $i >&2; done); echo tour apres'
session 130 'boucle: ready' 'tour' \
    'echo a | while read -r l; do std-terminal boucle; echo tour $l; done; echo tour apres'
session 130 'nettoyage' 'tour' \
    '( trap "echo nettoyage; exit 4" INT; std-terminal boucle; echo tour ); echo tour apres'
session 7 'parent' 'tour' \
    'trap "echo parent; exit 7" INT; ( for i in 1 2 3; do std-terminal boucle; echo tour; done ); echo tour apres'
# 4. Shell interactif : `^C` abandonne le reste de la ligne tapée (boucle,
#    fonction, commandes qui suivent), et la ligne d'après n'en garde rien.
interactif=(
    'env=PS1=silex$ '
    'delai=90'
    'attendre=silex$ '
    'tape=for i in 1 2 3; do std-terminal boucle; done; echo jamais\r'
    'attendre=boucle: ready'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo ligne $?\r'
    'attendre=\nligne 130'
    'attendre=silex$ '
    'tape=f() { while :; do std-terminal boucle; done; }; f; echo jamais\r'
    'attendre=boucle: ready'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo fonction $?\r'
    'attendre=\nfonction 130'
    'attendre=silex$ '
    'tape=echo tourne; while :; do :; done; echo jamais\r'
    'attendre=\ntourne'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo interne $?; echo suite\r'
    'attendre=\ninterne 130'
    'attendre=\nsuite'
    'attendre=silex$ '
    'tape=exit 5\r'
)
code=0
out="$(cd "$pyrite" && PYRITE_PROGRAMMES="nacre=$nacre std-terminal=$rel/std-terminal" \
    scripts/silex-run.sh "$rel/std-tty" "${interactif[@]}" -- nacre --norc --noprofile 2>&1)" || code=$?
if [[ $code == 5 ]]; then echo "ok   interactif : ^C abandonne la ligne"; else
    echo "ÉCHEC interactif (code $code, 5 attendu)"
    grep -E '^ecran: |^faux terminal' <<< "$out" | tail -15 || true
    fail=1
fi
exit "$fail"
