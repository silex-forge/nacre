# Essai de nacre sous Silex : ce qu'un script fait sans tube vers un
# programme externe. Sortie attendue : script.attendu ; code de sortie : 143
# (le shell finit par se signaler lui-même).
x=bonjour; echo "$x monde"
cd /Documents; pwd
echo ligne1 > nacre-essai.txt; echo ligne2 >> nacre-essai.txt
while read -r l; do echo "lu $l"; done < nacre-essai.txt
for i in 1 2 3; do
    if [ "$i" -eq 2 ]; then echo deux; else echo "i=$i"; fi
done
f() { echo "f $1"; return 3; }
f a; echo "code $?"
true && echo et
false || echo ou
y=$(echo sub; echo stitution); echo "$y"
echo $((6 * 7))
echo a | { read -r v; echo "tube interne $v"; }
export PYRITE=exporte
std-enfant quick; echo "externe $?"
std-enfant echo un deux < /dev/null > nacre-sortie.txt 2> nacre-erreur.txt; echo "externe $?"
# La dernière ligne de `std-enfant echo` n'a pas de saut de ligne.
while read -r l || [ -n "$l" ]; do
    case "$l" in relative*) ;; *) echo "> $l" ;; esac
done < nacre-sortie.txt
read -r e < nacre-erreur.txt; echo "$e"
std-enfant cat < nacre-essai.txt > nacre-copie.txt
while read -r l; do echo "copie $l"; done < nacre-copie.txt
absent-de-l-image 2> /dev/null; echo "absent $?"
# Un script qui lance un script qui lance un programme : chaque shell reçoit
# de quoi lancer à son tour.
echo 'echo "interne $1"; std-enfant quick; exit 4' > interne.sh
echo 'echo externe; nacre --norc --noprofile interne.sh arg; echo "retour $?"' > externe.sh
nacre --norc --noprofile externe.sh
nacre --norc --noprofile -c 'nacre --norc --noprofile -c "echo imbrique"'
$SHELL --norc --noprofile -c 'echo "par SHELL"'
# Le nom du shell, et celui de brush gardé dans la version.
nacre --norc --noprofile -c 'echo "nom $0 $SHELL $OSTYPE"'
v=$(nacre --version); echo "version ${v%% *}, brush ${v##*brush }"
# Le shell se signale lui-même : le piège tourne, même pour un signal que le
# terminal ne porte pas.
trap 'echo "piege USR1"' USR1; kill -USR1 $$; trap - USR1
# Un sous-shell n'exécute pas le piège du shell, qui l'exécute après lui.
trap 'echo "piege du shell"' USR1; ( kill -USR1 $$; echo "fin du sous-shell" ); trap - USR1
kill -s EXIT $$; echo "kill EXIT $?"
( SILEX_CHILD_QUOTA=16M std-enfant quick ) 2>&1 | { read -r l; echo "${l##*CHILD_}"; }
# Un signal levé dans une substitution reste au shell, qui sort (143).
z=$(kill -TERM $$; echo vu); echo "jamais $z"
exit 5
