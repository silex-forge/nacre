# Essai de nacre sous Silex : tubes avec des programmes (`std-enfant` de
# Pyrite : produce <n> écrit n octets, sum les compte et les additionne, cat
# copie, prefix lit tout puis écrit « E: » et le texte, head lit un octet).
# Sortie attendue : tubes.attendu ; code de sortie : 0.
e() { std-enfant "$@"; }
echo "1 $(std-enfant produce 5000 | std-enfant sum)"
echo "2 $(std-enfant produce 5000 | std-enfant cat | std-enfant sum)"
x=$(std-enfant quick); echo "3 $x"
std-enfant quick | { read -r l; echo "4 $l"; }
echo abc | std-enfant sum
echo salut | std-enfant prefix
# Erreur et sortie dans le même tube, ou la sortie seule.
std-enfant inconnu |& std-enfant prefix | { read -r l; echo "7 ${l%% mode*}"; }
std-enfant inconnu 2> /dev/null | std-enfant sum
# Codes de retour.
std-enfant produce 10 | std-enfant inconnu 2> /dev/null; echo "9 $?"
std-enfant inconnu 2> /dev/null | std-enfant sum > /dev/null; echo "10 $? ${PIPESTATUS[*]}"
set -o pipefail
std-enfant inconnu 2> /dev/null | std-enfant sum > /dev/null; echo "11 $?"
set +o pipefail
# Le lecteur part le premier : l'écrivain sans fin s'arrête (3 : BrokenPipe).
std-enfant produce 0 | std-enfant head | std-enfant sum; echo "12 ${PIPESTATUS[*]}"
# Gros volumes.
std-enfant produce 3000000 | std-enfant sum
std-enfant produce 3000000 | std-enfant cat | std-enfant sum
# Par une fonction, un groupe, un sous-shell : le programme écrit plus que
# le tuyau ne tient avant que l'étage suivant ne soit lancé.
e produce 200000 | e sum
{ std-enfant produce 200000; echo fin; } | std-enfant sum
( std-enfant produce 200000 ) | std-enfant cat | std-enfant sum
# Du shell vers un programme, plus que le tuyau ne tient.
i=0; while [ $i -lt 5000 ]; do echo "ligne numero $i"; i=$((i + 1)); done | std-enfant sum
# D'un programme vers le shell.
nacre --norc --noprofile -c 'i=0; while [ $i -lt 3000 ]; do echo "l $i"; i=$((i + 1)); done' | {
    n=0; while read -r a b; do n=$((n + 1)); d=$b; done; echo "19 $n $d"; }
y=$(nacre --norc --noprofile -c 'echo un; echo deux'); echo "20 $y"
# Document en ligne et chaîne en entrée d'un programme.
std-enfant prefix <<FIN
doc $x
FIN
std-enfant sum <<< abc
# Le programme lancé après `read` hérite du tube et y trouve la suite : le
# shell n'a pas lu plus loin que la ligne (11 octets, de 0 au saut de ligne).
std-enfant produce 5000 | { read -r l; std-enfant sum; }
# Deux écrivains du même tube, dans l'ordre.
{ echo avant; std-enfant quick; echo apres; } | std-enfant prefix
# Substitution dans un tube, et tube dans une substitution.
echo "25 $(echo abc | std-enfant cat | { read -r l; echo "$l$l"; })"
