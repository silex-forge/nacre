# Essai de nacre sous Silex : étages d'un tube faits de commandes intégrées,
# qui écrivent beaucoup, ne finissent pas ou perdent leur lecteur.
# Le shell écrit vers un programme dont le lecteur est lui-même une tâche du
# shell : plus que les deux tuyaux ne tiennent.
{ std-enfant quick; i=0; while [ $i -lt 20000 ]; do echo "ligne $i"; i=$((i + 1)); done; } |
    std-enfant cat | { n=0; while read -r l; do n=$((n + 1)); d=$l; done; echo "26 $n $d"; }
# Un étage sans fin, fait de commandes intégrées, laisse partir la suite, et
# finit avec elle (141, comme `SIGPIPE` ailleurs).
while :; do echo y; done | std-enfant head; echo " 27 ${PIPESTATUS[*]}"
std-enfant tagged 97 0 | while read -rn 100 l; do echo "$l"; done | std-enfant head
echo " 28 ${PIPESTATUS[*]}"
{ std-enfant quick; while :; do echo y; done; } | std-enfant head; echo " 29 ${PIPESTATUS[*]}"
# Le même avec son propre piège `PIPE`, puis avec celui de son parent, qu'il
# n'exécute pas.
( trap 'exit 5' PIPE; while :; do echo y; done ) | std-enfant head; echo " 37 ${PIPESTATUS[*]}"
trap 'echo parent >&2' PIPE; while :; do echo y; done | std-enfant head; echo " 38 ${PIPESTATUS[*]}"
trap - PIPE
# `read -t` sur un tube dont le programme n'écrit rien tant qu'on ne lui
# parle pas.
coproc { std-enfant cat 3>&- 4>&-; }
read -t 1 x <&3; echo "30 $?"
read -t 0 x <&3; echo "31 $?"
echo parle >&4; read -t 5 x <&3; echo "32 $? $x"
exec 3>&- 4>&-; kill %1
# Un document plus gros que le tuyau, lu par deux commandes ; une grosse
# écriture du shell avant celle d'un programme.
gros=$(std-enfant tagged 97 25)
{ read -rn 3 a; std-enfant sum; } <<< "$gros"
{ echo "$gros"; std-enfant quick; } | std-enfant cat | { read -r l; read -r m; echo "34 ${#l} $m"; }
# Le lecteur part le premier pendant que le programme écrit encore.
std-enfant produce 100000 | { read -rn 1 l; echo lu; }; echo "36 ${PIPESTATUS[*]}"
# Un travail sans fin de commandes intégrées ne retient pas le shell.
while :; do :; done &
std-enfant quick; echo "35 $?"
exit 0
