# Essai de nacre sous Silex : ce que `rm`, `cp` et `mv` refusent, et que rien
# n'y est perdu. Sortie attendue : conserve.attendu. `v` : voir fichiers.sh.
bad=0
v() {
    local want=$1 code=0; shift
    "$@" || code=$?
    [ $code = $want ] || { echo "CODE $code ($want) : $*"; bad=1; }
}
{
cd /Documents; v 0 mkdir -p nacre-c/d/s nacre-c/e; cd nacre-c
echo un > a; echo deux > b; echo d/a > d/a
v 1 rm -r d; v 1 rm -rf d a; v 1 rm d; v 1 rm -f d
for f in '' b/ d/ . .. d/.. absent/../b a/../b /; do v 1 rm "$f"; v 1 rm -f "$f"; done
v 1 rmdir absent/../e; v 1 touch absent/../n; v 1 rm absent; v 0 rm -f absent
v 1 cp -r d n; v 1 cp a; v 1 cp a b e
for c in cp mv; do
    v 1 $c '' n; v 1 $c a ''; v 1 $c a/ n; v 1 $c d n; v 1 $c d/ e; v 1 $c d/.. e
    v 1 $c absent/../a n; v 1 $c a absent/../n; v 1 $c a neuf/.; v 1 $c a b/.
    v 1 $c a e/..; v 1 $c a ..; v 1 $c a b/; v 1 $c a neuf/; v 1 $c absent n
    v 1 $c a b; v 1 $c a a; v 1 $c a d/../a; v 1 $c a d; v 1 $c a .; v 1 $c a absent/n
done
# Tout est encore là.
v 0 ls -a . d d/s e; v 0 cat a b d/a
v 0 cp a e; v 0 cp a e/n; v 0 mv e/n m; v 0 mv m d/s/.; v 0 ls . e d/s; v 0 cat a e/a d/s/m
# Un fichier ajouté à lui-même, sans fin de ligne, nommé ou redirigé.
for c in cat 'head -n 99' 'tail -n 99'; do
    printf 'x\ny' > f; v 0 $c f >> f; v 0 $c < f >> f; v 0 wc -c f
done
printf '1\n2\n3\n' > f; { read -r l; v 0 tail; } < f
{ v 0 head -n 1; v 0 tail -n 1; v 0 cat; } < f
{ v 0 head -n 1; v 0 cat; } < f
v 0 rm a b f d/a d/s/m e/a; v 0 rmdir d/s d e; cd ..; v 0 rmdir nacre-c; v 2 ls nacre-c
} 2>&1
exit $bad
