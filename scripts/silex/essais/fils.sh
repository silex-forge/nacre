# Essai de nacre sous Silex : plus de travaux que le processus n'a de fils
# (64, dont deux par travail ici). Les travaux de trop sont refusés, le shell
# continue, et retrouve ses fils quand les travaux finissent. Demande un
# quota de 350 Mio (essais.sh le donne).
export SILEX_CHILD_QUOTA=3500000
i=0; while [ $i -lt 70 ]; do std-enfant hold < /dev/null & i=$((i+1)); done 2> /erreurs.txt
std-enfant quick; echo "pendant $?"; echo a | std-enfant cat; echo "tube ${PIPESTATUS[*]}"
n=0; while read -r l; do [[ $l == *thread* ]] && n=$((n+1)); done < /erreurs.txt
i=1; k=0; while [ $i -le 70 ]; do kill -9 %$i 2> /dev/null && k=$((k+1)); i=$((i+1)); done; echo "comptes $((k + n)) $((n > 0 && k > 20))"
wait; echo "attendus $?"
std-enfant quick; echo a | std-enfant cat; echo "apres $?"
