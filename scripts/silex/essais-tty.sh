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
    # Commandes de fichiers : `ls` en colonnes, `cat` qui prend le clavier
    # (correction, `^D`), `^C` pendant sa lecture et pendant une copie sans
    # fin entre commandes intégrées.
    'tape=mkdir /Documents/t; cd /Documents/t; touch un deux trois; ls\r'
    'attendre=\ndeux   trois  un'
    'attendre=silex$ '
    'tape=cat > note\r'
    'bloque'
    'tape=premierx\x7f\rfin\r'
    'attendre=premier'
    'attendre=\nfin\r\n'
    'bloque'
    'tape=\x04'
    'attendre=silex$ '
    'tape=wc note; cat note\r'
    'attendre=\n 2  2 12 note'
    'attendre=\npremier\r\nfin'
    'attendre=silex$ '
    'tape=cat\r'
    'bloque'
    'tape=perdu\x03'
    'attendre=silex$ '
    'tape=echo lecture $?\r'
    'attendre=\nlecture 130'
    'attendre=silex$ '
    # `t` dit `tic` de temps en temps : le travail tourne encore.
    'tape=t() { i=0; while :; do echo y; i=$((i + 1)); [ $((i % 200)) != 0 ] || echo tic >&2; done; }\r'
    'attendre=silex$ '
    'tape=t | cat | wc; echo jamais\r'
    'attendre=\ntic'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo tube $?\r'
    'attendre=\ntube 130'
    'attendre=silex$ '
    # Un travail d'arrière-plan n'entend pas `^C` : `cat`, qui a déjà écrit
    # `debut`, attend la suite pendant le `^C`, puis la reçoit ; `feu` ne
    # vient qu'après.
    'tape=g() { echo debut; until [ -e $1 ]; do :; done; echo fin; }\r'
    'attendre=silex$ '
    'tape={ g feu | cat > fond; echo ${PIPESTATUS[*]} > code; } &\r'
    'attendre=silex$ '
    'tape=until [ -s fond ]; do :; done; echo actif\r'
    'attendre=\nactif'
    'attendre=silex$ '
    'tape=std-terminal boucle\r'
    'attendre=boucle: ready'
    'tape=\x03'
    'attendre=silex$ '
    'tape=[ -e code ] || echo vivant $(cat fond); touch feu; wait; echo $(cat fond code)\r'
    'attendre=\nvivant debut'
    'attendre=\ndebut fin 0 0'
    'attendre=silex$ '
    # Remis au premier plan par `fg`, il finit bien si rien ne l'interrompt :
    # le `^C` d'avant n'était pas pour lui.
    'tape=g feu2 > fond2 &\r'
    'attendre=silex$ '
    'tape=std-terminal boucle\r'
    'attendre=boucle: ready'
    'tape=\x03'
    'attendre=silex$ '
    # `fg` dit la ligne du travail une fois qu'il l'a mis au premier plan :
    # `marque` la reçoit, et `feu2` ne vient qu'après.
    'tape={ until [ -s marque ]; do :; done; touch feu2; } & fg %1 > marque; echo fini $? $(cat fond2)\r'
    'attendre=\nfini 0 debut fin'
    'attendre=silex$ '
    # Et `^C`, tapé après cette ligne et un signe du travail, l'arrête : une
    # copie sans fin d'abord.
    'tape=wait; t | cat > /dev/null &\r'
    'attendre=silex$ '
    'tape=fg; echo non\r'
    'attendre=\nt |cat > /dev/null'
    'attendre=\ntic'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo copie $?\r'
    'attendre=\ncopie 130'
    'attendre=silex$ '
    # Une boucle de programmes, le premier déjà parti (`pret` a sa ligne).
    'tape=for i in 1 2 3; do std-terminal boucle < /dev/null > pret; done &\r'
    'attendre=silex$ '
    'tape=until [ -s pret ]; do :; done; fg; echo non\r'
    'attendre=\nfor i in'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo programmes $?\r'
    'attendre=\nprogrammes 130'
    'attendre=silex$ '
    # Le travail a lancé un programme, qui a fini avant `fg` ; ce qui reste
    # est à lui.
    'tape={ std-terminal sortie < /dev/null > /dev/null; echo parti > parti; t > /dev/null; } &\r'
    'attendre=silex$ '
    'tape=until [ -s parti ]; do :; done; fg; echo non\r'
    'attendre=\n{ '
    'attendre=\ntic'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo reste $?\r'
    'attendre=\nreste 130'
    'attendre=silex$ '
    # Un programme lancé et fini après `fg` : le terminal revient au shell.
    'tape={ until [ -s marque2 ]; do :; done; std-terminal sortie < /dev/null > /dev/null; t > /dev/null; } & fg > marque2; echo non\r'
    'attendre=\ntic'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo ensuite $?\r'
    'attendre=\nensuite 130'
    'attendre=silex$ '
    'tape=rm *; cd /; rmdir /Documents/t; ls /Documents/t\r'
    'attendre=ls: cannot access'
    'attendre=silex$ '
    'tape=exit 5\r'
)
code=0
out="$(cd "$pyrite" && PYRITE_PROGRAMMES="nacre=$nacre std-terminal=$rel/std-terminal" \
    scripts/silex-run.sh "$rel/std-tty" "${interactif[@]}" -- nacre --norc --noprofile 2>&1)" || code=$?
if [[ $code == 5 ]]; then echo "ok   interactif : ^C abandonne la ligne, commandes de fichiers au clavier"; else
    echo "ÉCHEC interactif (code $code, 5 attendu)"
    grep -E '^ecran: |^faux terminal' <<< "$out" | tail -15 || true
    fail=1
fi
# 5. Le terminal refuse désormais tout changement de premier plan : `fg` le dit
#    et rend la main au lieu d'attendre un travail qui n'entendrait pas `^C`.
refus=(
    'env=PS1=silex$ '
    'delai=90'
    'attendre=silex$ '
    'tape=cd /Documents; std-terminal boucle < /dev/null > pret &\r'
    'attendre=silex$ '
    'tape=until [ -s pret ]; do :; done; echo actif\r'
    'attendre=\nactif'
    'attendre=silex$ '
    'refuser'
    'tape=fg; echo retour $?\r'
    'attendre=\nretour 1'
    'attendre=silex$ '
    # Un programme que le travail ne peut lancer pour la même raison : le
    # reste du travail entend encore `^C`.
    'tape=t() { i=0; while :; do i=$((i + 1)); [ $((i % 200)) != 0 ] || echo tic >&2; done; }\r'
    'attendre=silex$ '
    'tape={ until [ -s marque ]; do :; done; std-terminal sortie < /dev/null; t; } & fg > marque; echo non\r'
    'attendre=\ntic'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo ensuite $?\r'
    'attendre=\nensuite 130'
    'attendre=silex$ '
    'tape=kill %1; exit 5\r'
)
code=0
out="$(cd "$pyrite" && PYRITE_PROGRAMMES="nacre=$nacre std-terminal=$rel/std-terminal" \
    scripts/silex-run.sh "$rel/std-tty" "${refus[@]}" -- nacre --norc --noprofile 2>&1)" || code=$?
if [[ $code == 5 ]]; then echo "ok   premier plan refusé : fg le dit, ^C reste entendu"; else
    echo "ÉCHEC premier plan refusé (code $code, 5 attendu)"
    grep -E '^ecran: |^faux terminal' <<< "$out" | tail -15 || true
    fail=1
fi
exit "$fail"
