# Journal de Nacre

Versions du port de brush sur Silex (crate `nacre`). Le journal de brush
lui-même est `CHANGELOG.md`, tenu par l'amont.

## 0.2.1 — 2026-12-25 · « Les avis de licence accompagnent le binaire »

- `LICENCES-TIERCES.txt` : nom, version, expression SPDX, dépôt et textes de
  licence des crates liées dans `nacre` (arbre de cargo filtré pour
  `x86_64-unknown-silex`) et de la bibliothèque standard de Rust avec ses
  dépendances. Trois crates n'ont pas de fichier de licence dans leur archive
  et sont listées à part.
- `scripts/silex/avis-licences.sh` l'écrit, sans réseau, et refuse une licence
  inconnue ou seulement GPL ; la part de la std
  (`scripts/silex/licences-std.txt`) se récrit avec `avis-licences.sh std`
  et un dépôt de Pyrite.
- La CI vérifie que le fichier est à jour.

## 0.2.0 — 2026-12-25 · « Les tubes passent aux programmes »

- **Tubes** (`sys/silex/pipes.rs`) : `a | b | c`, `x=$(a)`, `|&`, `pipefail`,
  d'un programme vers une commande intégrée et retour, documents en ligne et
  chaînes vers un programme. En mémoire entre commandes intégrées, tube du
  noyau (std de Pyrite 0.23.0) dès qu'un programme en tient un bout. Le shell
  n'écrit jamais en attendant le lecteur, qui peut être une de ses tâches ; un
  étage fait de commandes intégrées laisse partir la suite du tube, et finit
  avec 141 si son lecteur est parti ; `read -t` tient son délai sur un tube.
- **Nom** : `SHELL`, `$0`, `--help` et l'invite par défaut disent `nacre` ;
  `--version` dit la version de Nacre et celle de brush.
- **`^C`** arrête un script qui enchaîne des programmes (130), ou lance son
  piège `INT`, aussi dans `( … )`, `$( … )` et un étage de tube ; tapé pendant
  une ligne interactive, il en abandonne le reste. Limite : un programme qui
  sort de lui-même avec 130 a le même effet.
- **Sous-shells** : `( … )` et `$( … )` laissent au shell les signaux qui lui
  sont destinés, et n'exécutent que leurs propres pièges ; `kill -USR1 $$` et les autres signaux levés par le shell
  chez lui-même lancent leur piège.
- **Terminal** : le shell interactif remet les réglages trouvés à son
  démarrage quand il reprend le premier plan (un programme interrompu en mode
  brut ne laisse plus le terminal sans écho).
- **`fg`** hors de Silex : retour au comportement de brush.
- **Scripts imbriqués** : un shell lancé par le shell reçoit la moitié de la
  mémoire restante, 13 Mio au moins ; `SILEX_CHILD_QUOTA` se lit aussi dans
  l'environnement de la commande, et une valeur illisible est une erreur.
- Fautes : 139 (137 pour un programme tué), aussi après `exec`. Une commande
  sans fil pour l'attendre est refusée au lieu de faire tomber le shell (essayé
  avec soixante-dix `cmd &`). `kill -s EXIT` vaut `kill -s 0`, comme bash.
  Actions de signaux et reprises du premier plan manquées : tracées.
- **GitHub** : workflows et Dependabot de brush désactivés
  (`.github/amont/`) ; un seul workflow, `nacre.yml` (mise en forme, clippy,
  essais de l'hôte), sans secret ni publication. Pas encore exécuté par GitHub.
- **Documentation** : les essais de l'hôte en échec, déjà présents en 0.1.0,
  y sont dits (`README.md`, `docs/silex/port.md`) :
  `resume_pager_of_suspended_program`, comme sur brush `e998e37c` ;
  `run_in_bg_then_fg` et `run_suspend_and_fg` sans `LC_ALL=C` ; un échec
  intermittent de `brush-compat-tests`, non identifié.
- **Scripts** : `essais.sh` joue aussi `tubes.sh`, `etages.sh`, `fils.sh`, nouveau `essais-tty.sh`,
  `construire.sh` verrouillé et `NACRE_TAILLE`, cas de compatibilité refaits
  quand ils changent, dossier de travail neutralisé dans leur comparaison.
- **Taille** : 6 880 896 octets (8 268 984 en 0.1.0) ; 4 050 520 avec
  `NACRE_TAILLE=z`, qui passe `essais.sh`, `essais-tty.sh` et `demo-tty.sh`
  avec KVM.
- Essayé sous QEMU 11.1.4, noyau Basalte 0.35.0, std de Pyrite 0.23.0, sur la
  machine de développement : `essais.sh` et `essais-tty.sh` verts avec et sans
  KVM, `demo-tty.sh` avec KVM ; compatibilité (avec KVM) : 1636 cas sur 1674 comme bash, les
  mêmes 38 écarts, listés dans `docs/silex/port.md`. Une partie du gain sur la
  0.1.0 (1628) vient de la suite elle-même : dossier de travail neutralisé et
  chemins d'Unix créés vides sur le volume d'essai.
- Sur l'hôte Linux : mise en forme et clippy (hôte et cible) sans
  avertissement, essais verts avec l'exclusion ci-dessus.

## 0.1.0 — 2026-12-24 · « Le shell répond sous Silex »

- Base : brush à la révision amont `e998e37c` (brush-shell 0.5.0), MIT.
- Plateforme `target_os = "silex"` dans brush-core (`src/sys/silex/`), sur la
  bibliothèque standard de Pyrite 0.21.0 : programmes externes par
  `std::process`, `exec` simulé, tubes en mémoire entre commandes intégrées,
  `/dev/null`, `/dev/zero` et `/dev/full` simulés, programmes de l'image de
  démarrage trouvés après `PATH`, un utilisateur simulé, terminal (mode brut,
  taille, groupes, premier plan), signaux du terminal (`^C`, pièges, `kill`),
  travaux (`&`, `fg`), `tokio` sans `mio` sur un seul fil. Série de quinze
  correctifs écrite pour Pyrite, reprise telle quelle.
- Crate et binaire `nacre` ; le shell tourne sur un fil de 2 Mio de pile
  (`brush_shell::entry::run_on_shell_thread`).
- Le dépôt se construit et s'essaie sur l'hôte sans Pyrite : la `getrandom`
  corrigée pour Silex n'est plus dans le manifeste, `scripts/silex/construire.sh`
  la donne à cargo par `--config`.
- `scripts/silex/` : `construire.sh`, `lancer.sh`, `essais.sh` (`-c` et un
  script, sortie et code comparés), `compat.sh` (suite de compatibilité de
  brush, bash pour oracle), `demo-tty.sh` (interactif devant le faux terminal
  de Pyrite), `verifie-premier-plan.sh`, `verifie-mentions.sh`.
- Essayé sous QEMU 11.1.4, noyau Basalte 0.29.0 (celui que Pyrite épingle),
  sur la machine de développement : `essais.sh` vert avec et sans KVM ;
  `demo-tty.sh` vert avec et sans KVM (invite, historique, `^C`, `^\\`,
  `trap`, `kill`, `fg`, coprocessus, substitutions de processus, `exec`) ;
  compatibilité, avec KVM : 1628 cas sur 1674 comme bash.
- Quota mesuré : 13 Mio au moins pour le shell seul, 16 Mio de plus par
  programme lancé (défaut de la bibliothèque standard de Silex).
- Les 46 écarts de compatibilité, par famille : `ulimit` (23, attend le
  noyau) ; le shell qui se signale lui-même (`kill` vers `$$`, 8 : code
  `128 + n` au lieu d'une mort par signal) ; `SHELL` et `OSTYPE` (2, valeurs
  propres à Silex) ; `type -a` sur un chemin haché (2) ; `-ef` sur le même
  nœud (2) ; `exec` dans une substitution de commande (2) ; `SIGPIPE` dans
  `PIPESTATUS` (1) ; substitution de processus entre commandes intégrées
  (1) ; sorties de `cd`, `pwd`, `command -v` et `-c` (5, cause non analysée,
  sans doute le dossier de travail ou le nom du programme dans la sortie).
- Limites : aucun tube vers ou depuis un programme externe, pas de
  descripteur 3 et plus chez un enfant, ni `^Z` ni `bg`, pas de `reedline`.
