# Essai de nacre sous Silex : ce qu'un script fait sans tube vers un
# programme externe. Sortie attendue : script.attendu ; code de sortie : 5.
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
exit 5
