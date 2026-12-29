# Essai de nacre sous Silex : les commandes de fichiers intégrées, sur le
# volume du service de fichiers. Sortie attendue : fichiers.attendu. `v` vérifie
# aussitôt le code d'une commande, `p` ceux d'un tube ; un seul faux fait
# échouer l'essai.
bad=0
v() {
    local want=$1 code=0; shift
    "$@" || code=$?
    [ $code = $want ] || { echo "CODE $code ($want) : $*"; bad=1; }
}
p() { [ "$2" = "$1" ] || { echo "CODES $2 ($1)"; bad=1; }; }
{
v 0 ls /; ls -a / | head -n 2; p '0 0' "${PIPESTATUS[*]}"
cd /Documents; v 0 mkdir nacre-f; cd nacre-f
v 0 mkdir a; v 1 mkdir a; v 0 mkdir -p b/c/d; v 1 mkdir x/y; v 1 mkdir -p ''; v 0 ls
echo un > a/1; echo "deux mots" > a/2; v 0 cat a/1 a/2; v 0 cat a/1 - a/2 < a/2
v 1 cat a; v 1 cat absent; v 0 cat a/1 >> a/1; v 0 wc a/1 a/2; v 0 wc -l < a/1
v 0 cp a/1 b; v 0 cat b/1; v 0 mv b/1 b/n; v 0 ls b; v 0 rm b/n
v 0 touch a/3; v 0 ls a; v 0 wc -c a/3; v 1 touch x/y
v 1 touch a/2; v 1 cat /dev/null; v 0 cat < /dev/null
v 1 rmdir b; v 1 rmdir ''; v 1 rmdir b/c/..; v 0 rmdir b/c/d/ b/c; v 0 ls b
v 0 ls -la a > l; while read -r t s d h n; do echo "$t $s $n"; done < l
stat a/2 | head -n 4; p '0 0' "${PIPESTATUS[*]}"; v 1 stat absent
i=0; while [ $i -lt 2000 ]; do echo "ligne $i"; i=$((i + 1)); done > gros
v 0 head -n 2 gros; v 0 tail -n 2 gros; cat gros | tail -n 1; p '0 0' "${PIPESTATUS[*]}"
{ v 0 head -n 1; v 0 head -n 1; v 0 cat; } < gros | wc; p '0 0' "${PIPESTATUS[*]}"
i=0; while [ $i -lt 3 ]; do
    v 0 cat gros gros gros gros > g; v 0 rm gros; v 0 mv g gros; i=$((i + 1))
done
v 0 wc -c gros; cat gros | cat | wc -l; p '0 0 0' "${PIPESTATUS[*]}"
cat gros | head -n 1; p '141 0' "${PIPESTATUS[*]}"
# Une commande qui écrit plus que la mémoire du shell.
cat $(printf 'gros %.0s' {1..45}) | wc -c; p '0 0' "${PIPESTATUS[*]}"
v 0 cp gros gros2; cat gros2 | std-enfant sum; p '0 0' "${PIPESTATUS[*]}"
std-enfant quick | cat; p '0 0' "${PIPESTATUS[*]}"
v 0 tail -n 1 gros2; v 0 tail -n 1 < gros2
tail -n 100000 < gros2 | wc -l; p '0 0' "${PIPESTATUS[*]}"
v 2 head -n; v 2 tail -n deux gros
v 0 rm a/1 a/2 a/3 l gros gros2; v 0 rmdir a b; cd ..; v 0 rmdir nacre-f
v 2 ls nacre-f; clear | wc -c; p '0 0' "${PIPESTATUS[*]}"
} 2>&1
exit $bad
