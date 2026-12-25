#!/usr/bin/env bash
# Démonstration : nacre interactif sous Silex, piloté par le faux
# terminal de Pyrite (exemples/faux-terminal, std-tty) : ^C pendant le
# premier `read` (le shell survit), taper une commande, voir l'écho et la
# sortie, ^C sur une boucle (au premier plan dans son groupe), un enfant
# qui lit le terminal, ^C sur une commande redirigée (`< /dev/null`, au
# premier plan quand même), un enfant qui ignore SIGINT (^C ne le tue pas,
# ^\ si : 131), `kill -KILL` d'un travail (137), `fg` d'un travail avant
# qu'il ait un processus (il a le premier plan, puis le shell le reprend),
# kill d'un travail absent, trap INT sur `kill -INT $$` (le piège tourne, le
# travail d'arrière-plan n'est pas touché), kill vers ce travail, un
# travail & qui finit pendant qu'une commande lit (elle garde le clavier),
# un pipeline imbriqué dans l'étage d'un pipeline (le premier étage garde le
# clavier), un coprocessus et des substitutions de processus qui survivent
# à leur commande (sans premier plan), une erreur de lastpipe (le shell
# reprend le clavier tout de suite), `exec` d'une commande qui lit le
# clavier (la session finit avec elle), un programme arrêté en mode brut (le
# shell remet les réglages du terminal), l'invite sans PS1 (« nacre$ »).
# Usage : PYRITE=<dépôt de Pyrite> scripts/silex/demo-tty.sh
# Prérequis : ceux de lancer.sh, plus `scripts/std.sh exemples/terminal` et
# `exemples/faux-terminal` dans Pyrite. PYRITE_SANS_KVM=1 pour l'émulation.
set -euo pipefail
pyrite="${PYRITE:?PYRITE : chemin du dépôt de Pyrite}"
pyrite="$(cd "$pyrite" && pwd)"
root="$(cd "$(dirname "$0")/../.." && pwd)"
nacre="${CARGO_TARGET_DIR:-$root/target/silex-cible}/x86_64-unknown-silex/release/nacre"
rel="$pyrite/target/exemples/x86_64-unknown-silex/release"
script=(
    'env=PS1=silex$ '
    'delai=180'
    'attendre=silex$ '
    "tape=read -p 'li''s> ' x\\r"
    'attendre=lis> '
    'tape=\x03'
    'tape=suite\r'
    'attendre=silex$ '
    'tape=echo vivant\r'
    'attendre=\nvivant'
    'attendre=silex$ '
    'tape=echo bonjour depuis nacre\r'
    'attendre=\nbonjour depuis nacre'
    'attendre=silex$ '
    # Historique en mémoire : flèche haut, puis Entrée, rejoue la commande.
    'tape=echo histoire\r'
    'attendre=\nhistoire'
    'attendre=silex$ '
    'tape=\x1b[A'
    'pause=300'
    'tape=\r'
    'attendre=\nhistoire'
    'attendre=silex$ '
    'tape=std-terminal boucle\r'
    'attendre=boucle: ready'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo code $?\r'
    'attendre=\ncode 130'
    'attendre=silex$ '
    'tape=std-terminal lire\r'
    'attendre=lire: ? '
    "tape=depuis l'enfant\\r"
    'attendre=lire: got'
    'attendre=silex$ '
    'tape=std-terminal boucle < /dev/null\r'
    'attendre=boucle: ready'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo redirige $?\r'
    'attendre=\nredirige 130'
    'attendre=silex$ '
    'tape=std-terminal sourd\r'
    'attendre=sourd: ready'
    'tape=\x03'
    'attendre=sourd: ignored ^C'
    'attendre=sourd: still here'
    'tape=\x1c'
    'attendre=silex$ '
    'tape=echo quitte $?\r'
    'attendre=\nquitte 131'
    'attendre=silex$ '
    'tape=std-terminal sourd &\r'
    'attendre=silex$ '
    'tape=kill -KILL %1; wait %1; echo tue $?\r'
    'attendre=\ntue 137'
    'attendre=silex$ '
    'tape=std-terminal tard &\r'
    'attendre=silex$ '
    'tape=fg\r'
    'attendre=tard: in the foreground true'
    'attendre=silex$ '
    'tape=echo rendu\r'
    'attendre=\nrendu'
    'attendre=silex$ '
    'tape=kill -TERM %9; echo absent $?\r'
    'attendre=\nabsent 1'
    'attendre=silex$ '
    "tape=trap 'echo piege INT' INT\\r"
    'attendre=silex$ '
    'tape=std-terminal boucle &\r'
    'attendre=silex$ '
    'tape=kill -INT $$; echo signale $?\r'
    'attendre=piege INT'
    'attendre=silex$ '
    'tape=kill -TERM %1; wait %1; echo fond $?\r'
    'attendre=\nfond 143'
    'attendre=silex$ '
    'tape=std-terminal tard &\r'
    'attendre=silex$ '
    'tape=std-terminal lire\r'
    'attendre=lire: ? '
    'attendre=tard: in the foreground false'
    'pause=1000'
    "tape=apres le travail\\r"
    'attendre=lire: got [apres le travail]'
    'attendre=silex$ '
    'tape=std-terminal deux > /dev/null | while true; do std-terminal sortie < /dev/null > /dev/null; echo imbrique $?; break; done\r'
    'attendre=imbrique 0'
    'attendre=deux: ? '
    "tape=dans le tuyau\\r"
    'attendre=deux: got [dans le tuyau]'
    'attendre=silex$ '
    # Un coprocessus est un travail : il ne prend pas le premier plan. Ses
    # descripteurs 3 et 4 restent au shell, qu'un processus Silex ne reçoit
    # pas : fermés pour les commandes externes, puis pour de bon.
    'tape=coproc { std-terminal boucle < /dev/null > /dev/null 3>&- 4>&-; }\r'
    'attendre=silex$ '
    'tape=std-terminal tard 3>&- 4>&-\r'
    'attendre=tard: in the foreground true'
    'attendre=silex$ '
    'tape=kill %1; wait %1; echo coproc $?; exec 3>&- 4>&-\r'
    'attendre=\ncoproc 143'
    'attendre=silex$ '
    # Une substitution qui survit à sa commande ne reprend pas le clavier
    # de la suivante.
    'tape=echo x > >(std-terminal tard < /dev/null > /dev/null)\r'
    'attendre=silex$ '
    'tape=std-terminal lire\r'
    'attendre=lire: ? '
    'pause=4500'
    "tape=apres la substitution\\r"
    'attendre=lire: got [apres la substitution]'
    'attendre=silex$ '
    # Une substitution qui lit le clavier : refusée, la commande au premier
    # plan le garde.
    'tape=true <(std-terminal lire 1>&2)\r'
    'attendre=silex$ '
    'tape=std-terminal tard\r'
    'attendre=tty: FAILED read'
    'attendre=tard: in the foreground true'
    'attendre=silex$ '
    # Un programme arrêté par `^C` pendant qu'il tient le terminal sans écho
    # ni lignes (scripts/silex/brut) : le shell remet les réglages
    # du terminal en le reprenant, la commande suivante a l'écho et lit sa
    # ligne.
    'tape=nacre-brut\r'
    'attendre=brut: ready'
    'tape=\x03'
    'attendre=silex$ '
    'tape=echo brut $?\r'
    'attendre=\nbrut 130'
    'attendre=silex$ '
    'tape=std-terminal lire\r'
    'attendre=lire: ? '
    "tape=apres le mode brut\\r"
    'attendre=lire: got [apres le mode brut]'
    'attendre=silex$ '
    # Mort d'une faute dans le même état, sur la même ligne que la commande
    # suivante : l'éditeur de ligne n'a pas repassé entre les deux, c'est
    # bien le shell qui remet l'écho et les lignes. Code 139.
    'tape=nacre-brut faute; echo "faute $?"; std-terminal lire\r'
    'attendre=\nfaute 139'
    'attendre=lire: ? '
    "tape=apres la faute\\r"
    'attendre=apres la faute\r\nlire: got [apres la faute]'
    'attendre=silex$ '
    # La dernière étape (lastpipe) échoue : le shell reprend le clavier
    # tout de suite, la première étape continue sans premier plan.
    'tape=set +m; shopt -s lastpipe\r'
    'attendre=silex$ '
    'tape=for i in 1; do std-terminal boucle < /dev/null > /dev/null; done | true < /inexistant\r'
    'attendre=silex$ '
    'tape=echo libre\r'
    'attendre=\nlibre'
    'attendre=silex$ '
    'tape=std-terminal tard\r'
    'attendre=tard: in the foreground true'
    'attendre=silex$ '
    # Sans PS1, l'invite porte le nom du shell.
    'tape=unset PS1\r'
    'attendre=nacre$ '
    'tape=PS1="silex$ "\r'
    'attendre=silex$ '
    # `exec` au shell meneur : la commande a le premier plan, lit le
    # clavier, et la session finit avec elle.
    'tape=exec std-terminal lire\r'
    'attendre=lire: ? '
    "tape=depuis l'enfant\\r"
    "attendre=lire: got [depuis l'enfant]"
)
cd "$pyrite"
scripts/std.sh "$root/scripts/silex/brut" >&2
PYRITE_GARDER=1 PYRITE_PROGRAMMES="nacre-brut=$rel/nacre-brut nacre=$nacre std-terminal=$rel/std-terminal std-enfant=$rel/std-enfant" \
    exec scripts/silex-run.sh "$rel/std-tty" "${script[@]}" -- nacre --norc --noprofile
