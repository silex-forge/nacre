# Nacre : brush sur Silex — inventaire du port

Nacre est le port du shell [brush](https://github.com/reubeno/brush) (MIT,
« Copyright (c) 2024 reuben olinsky », fichier `LICENSE` gardé tel quel) sur
Silex : micro-noyau Basalte, bibliothèque standard de Rust fournie par
Pyrite. Ce document dit ce que brush demande au système, crate par crate, ce
que la `std` de Silex offre en face, et ce que le port en fait.

- Amont : `e998e37c` (brush-shell 0.5.0).
- `std` lue : Pyrite 0.21.0 (`a0002f4`), Rust 1.96.0, puis 0.23.0 (`6b1bb61`)
  pour les tubes et le quota. Lue dans le code (`library/std/src/sys/**/silex.rs`,
  `std/src/os/silex.rs`), pas seulement dans sa documentation.
- Cible : `x86_64-unknown-silex` — `target_os = "silex"`, sans
  `target_family` : ni `unix`, ni `windows`, ni `wasm`.

## 1. Origine du code

La couche Silex de ce dépôt vient d'une série de quinze correctifs écrite
pour Pyrite sur l'amont `542727c` (un commit avant `e998e37c`), appliquée
ici sans conflit. Elle ajoute `brush-core/src/sys/silex/` et touche le
reste de brush là où un `cfg` ne pouvait vivre dans `sys` : `interp.rs`,
`commands.rs`, `jobs.rs`, `shell.rs`, `shell/builder.rs`, `shell/execution.rs`,
`traps.rs`, `openfiles.rs`, `extendedtests.rs` (brush-core), `fg.rs`, `umask.rs`, `read.rs`, `mapfile.rs` (brush-builtins), `entry.rs` et
`productinfo.rs` (brush-shell). Hors de Silex, le comportement de brush ne
change pas. Rien de brush n'est copié dans un autre dépôt.

## 2. Ce que brush demande, crate par crate

### brush-parser

Rien du système : `peg`, `winnow` (option), `cached`, `bon`, `thiserror`,
`tracing`, `utf8-chars`. Se compile pour Silex sans changement.

### brush-core

| Besoin | Sous Unix, brush emploie | `std` de Silex (a0002f4) | Port |
|---|---|---|---|
| Moteur asynchrone | `tokio` : `rt-multi-thread`, `net`, `process`, `signal`, `io-util`, `macros`, `sync` (donc `mio`, `signal-hook-registry`, `socket2`, `libc`) | fils (`std::thread`, 64 au plus, pile de 256 Kio par défaut), `Mutex`, `Condvar` par futex ; pas d'attente d'événements sur des descripteurs | `tokio` avec `rt`, `sync`, `io-util`, `macros` seulement, moteur `current_thread` : **ni `mio`, ni `socket2`, ni `signal-hook-registry` dans l'arbre de la cible** (vérifié par `cargo tree`) |
| Lancer un programme | `tokio::process::Command`, `fork`/`exec` par la `std`, `pre_exec` | `std::process::Command` : `spawn`, `args`, `env`, `env_clear`, `current_dir`, `CommandExt::arg0` ; programme = nom de l'image de démarrage ou chemin lu par le service de fichiers ; ni `fork`, ni `exec`, ni `pre_exec` ; un seul lancement à la fois | `sys/silex/process.rs` : `std::process::Command`, attente sur un fil (`spawn_blocking`) |
| `exec` | `CommandExt::exec` | absent | simulé : lancer, attendre, sortir avec le code |
| Attendre un enfant | `tokio::process::Child::wait`, `waitid`/`waitpid` (`nix`), `SIGCHLD` | `Child::wait`, `try_wait`, `kill` ; pas d'attente de « n'importe quel enfant » ; code de sortie, ou faute, ou mise à mort (`ExitStatusExt::{fault, killed}`) | `Child::wait` sur un fil par commande (pile de 64 Kio) ; tué = 137, faute = 139 |
| Tubes | `std::io::pipe()` (tube du noyau), donné aux enfants par descripteur ; lecture asynchrone par `tokio::net::unix::pipe` | `std::io::pipe()`, `try_clone`, `Stdio::from(bout)` ; `PipeReaderExt::{try_read, wait_readable}` ; 128 tubes ouverts par processus | `sys/silex/pipes.rs` : en mémoire entre commandes intégrées, tube du noyau dès qu'un programme en tient un bout (voir 4) |
| Descripteurs, `dup2`, descripteurs 3 et plus | `OwnedFd`/`BorrowedFd`, `command-fds`, `fcntl` (`nix`) | aucun descripteur : un processus a trois flux nommés (`stdin`, `stdout`, `stderr`) | table de fichiers du shell en mémoire (elle existe déjà dans brush) ; une commande externe avec un descripteur 3+ ouvert est refusée |
| Fichier comme flux d'un enfant (`> f`, `< f`) | `dup2` | `Stdio::from(File)`, relayé par un fil du parent ; `File::try_clone` (position commune) | employé tel quel |
| Flux du shell donnés à un enfant (`>&2`) | héritage | `Stdio::inherit()`, `Stdio::from(io::Stdout)`, `from(io::Stderr)` ; au terminal, l'enfant y lit et écrit lui-même | employé tel quel |
| `/dev/null` | fichier | pas de `/dev` ; `Stdio::null()` | `/dev/null`, `/dev/zero`, `/dev/full` simulés par le shell ; seul `/dev/null` passe à un enfant |
| Signaux | `tokio::signal`, `nix::sys::signal` (`sigaction`, `kill`, `killpg`), `SIGTSTP`, `SIGCHLD`, `SIGCONT` | aucun dans le noyau ; le terminal en porte cinq (`HUP`, `INT`, `QUIT`, `TERM`, `WINCH`) : `tty::signal(n, Action)`, `ChildExt::{signal, signaller}` vers un enfant inscrit au même terminal | pièges (`trap`) sur ces cinq, `kill` vers les enfants et travaux du shell ; les autres signaux n'ont que leur nom |
| Groupes de processus, session, premier plan | `setpgid`, `setsid`, `tcsetpgrp`, `tcgetpgrp`, `TIOCSCTTY` (`nix`, `libc`) | groupes tenus par le terminal : `CommandExt::{tty_group, tty_new_group, tty_group_or_new, tty_foreground}`, `tty::{group, foreground, set_foreground, is_leader, end_job}` | `sys/silex/process.rs` et `front.rs` (règle du premier plan, logique pure essayée sur l'hôte) |
| Termios, taille | `nix::sys::termios`, `terminal_size`, `ttyname` | `tty::{attr, set_attr, window_size}`, `IsTerminal` ; `VMIN` 0 ou 1, `VTIME` 0 ; aucun `/dev/tty` | `sys/silex/terminal.rs` |
| Touches (`bind`) | `terminfo` | pas de base terminfo | repli de brush (`stubs/input.rs`) |
| Attente d'entrée (`read -t`) | `poll` (`nix`) | pas d'attente sur un flux | fichiers et flux du shell toujours prêts ; l'entrée du processus ne s'attend pas |
| Environnement | `std::env::vars` | table du processus, reçue au lancement | `std::env` |
| Répertoire courant | `std::env::current_dir` (brush garde le sien et le donne à chaque commande) | `current_dir`, `set_current_dir` (vérifié auprès du service de fichiers) ; `Command::current_dir` | `std` |
| Recherche dans `PATH`, droit d'exécuter | `access(X_OK)` (`nix`), `confstr(_CS_PATH)` | ni droits ni `/bin` ; `process::in_boot_image(nom)` | `PATH` d'abord, puis l'image de démarrage |
| Utilisateurs | `uzers` (`getpwnam`…) | aucun ; `home_dir()` : `None` | un compte simulé : 1000, `$USER` ou `silex` |
| Nom de machine | `hostname` (`libc`) | aucun | `silex` |
| Temps processeur (`times`) | `getrusage` (`nix`) | absent | repli de brush (zéros) |
| Aléa (`$RANDOM`, `rand`) | `getrandom` (appel système) | `std::os::silex::random::fill` | `getrandom` 0.4.4 corrigée par Pyrite |
| Dates (`jiff`) | fuseaux du système | heure UTC du noyau | `jiff` se compile ; aucune base de fuseaux sur Silex, comportement à éprouver |
| Identifiant du processus | `getpid`, `getppid`, `getpgrp` | `std::process::id` | `std` ; pas de parent connu |

### brush-builtins

| Commande | Sous Unix | Port |
|---|---|---|
| `kill` | `nix::sys::signal` | celui de brush, vers les enfants et travaux du shell |
| `suspend` | `SIGSTOP` | dit qu'il attend le noyau, échoue |
| `ulimit` | `rlimit`, `pathconf` | dit qu'il attend le noyau, échoue |
| `umask` | `umask(2)`, `procfs` | masque gardé par le shell, sans effet (Ardoise n'a pas de droits par fichier) |
| `printf` | `uucore` (`format`, `signals`) | `uucore` avec `format` seul, comme pour wasi |
| `times` | `getrusage` | zéros |
| `read -t` | `poll` | voir plus haut |
| les autres (`cd`, `export`, `declare`, `test`, `echo`, `trap`, `wait`, `jobs`, `fg`…) | `std` et brush-core | inchangées |

### brush-interactive

| Moteur de saisie | Demande | Port |
|---|---|---|
| `reedline` | `crossterm` (donc `mio`, `rustix`, `signal-hook`) | absent de la cible |
| `vt`, `basic` | mode brut, taille, lecture d'octets | offerts, sur `std::os::silex::tty` |
| `minimal` | `std::io::stdin` ligne à ligne | offert |

### brush-shell

`crossterm` (remise en état du terminal après une panique) : absent de la
cible, rien à remettre. `human-panic`, `etcetera`, `tracing-subscriber`,
`toml`, `git-version` : dans l'arbre de la cible ; `backtrace` et `sysinfo` y
tirent `libc`, seule crate de l'arbre liée à une libc, sans emploi direct
par brush sous Silex. Le shell tourne sur
un fil de 2 Mio de pile : le fil principal d'un processus Silex n'a que
256 Kio.

## 3. La piste « tokio sans mio »

Évaluée et retenue : `current_thread`, avec `rt`, `sync`, `io-util`,
`macros`. Ce que cela coûte : une étape de pipeline qui tourne dans le shell
ne peut pas bloquer son fil en attendant une autre tâche ; un tube vide rend
donc `WouldBlock` et son lecteur cède la main. `spawn_blocking` de brush y
devient « lancer et attendre la fin, ou le premier programme attendu ».
Une suite de commandes intégrées laisse leur tour aux autres tâches toutes les
256 commandes : une boucle sans fin dans un tube ou en `&` ne retient ni les
autres étages, ni la commande suivante. Pendant que l'invite attend une touche,
en revanche, le fil est pris, et un travail de commandes intégrées n'avance pas.

## 4. Les tubes, et ce qui manque aujourd'hui

Un tube entre deux commandes intégrées reste en mémoire. Dès qu'un bout va à un
programme, tout passe par un tube du noyau : `a | b` ne traverse pas le shell ;
une lecture du shell n'y prend pas un octet de plus que demandé ; un fil de
veille (pile de 64 Kio) réveille le shell quand il y a à lire. Le shell n'écrit
jamais en attendant : ce qu'il écrit part par un fil d'écriture, et la commande
suivante de la même tâche attend que ce soit parti, sans retenir les autres. Un
étage intégré dont le lecteur est parti lance son piège `PIPE` s'il en a posé
un, et sinon finit avec 141, comme par `SIGPIPE`.

Chaque sous-shell a son compte des signaux reçus : `^C` arrête `( … )`, `$( … )`
et les étages d'un tube, un sous-shell n'exécute que les pièges qu'il a posés,
et ce qu'il reçoit n'est pas pris au shell, qui lance le sien ensuite.

Ce qui manque ou diffère :

1. **Descripteurs 3 et plus** chez un enfant (`3< f cmd`, coprocessus avec
   un programme externe) : un processus Silex n'a que trois flux.
2. **Arrêt et reprise** : `^Z`, `bg`, `fg` d'un travail arrêté, `suspend`.
3. **Signaux hors du terminal** : `SIGPIPE`, `SIGCHLD`… n'arrivent jamais
   d'eux-mêmes (un écrivain sans lecteur reçoit une erreur, pas `SIGPIPE`) ;
   le shell peut se signaler lui-même (`kill -USR1 $$`) ; `trap '' INT` n'est
   pas hérité par les enfants.
4. **`^C` et le code 130** : `^C` n'atteint que la commande de premier plan.
   Un shell non interactif s'arrête donc (ou lance son piège `INT`) quand la
   commande qu'il attend finit avec 130, et ne distingue pas un `exit 130`
   voulu : un script qui lance un tel programme s'arrête là, bash continuerait.
   De même pour un travail remis au premier plan par `fg` : un de ses
   programmes qui sort avec 130 interrompt la suite du travail. Et un `^C` tapé
   après `fg`, mais avant que la commande intégrée en cours commence à
   l'attendre, peut ne pas l'arrêter : un second `^C` peut être nécessaire. Un
   programme dont le shell a abandonné l'attente (tube arrêté par une erreur)
   n'est plus joignable par `kill` depuis ce shell.
5. **Réglages du terminal** : au retour de chaque commande de premier plan,
   le shell interactif remet ceux trouvés à son démarrage. Un programme qui
   voudrait les changer pour la suite (`stty`) n'aurait pas d'effet durable.
6. **`test -r`, `-w`, `-x`** ne disent que l'existence : Silex n'a pas de bits
   de droits.
7. **Nombre de travaux** : 64 fils par processus, dont un ou deux par
   programme lancé. Soixante-dix `cmd &` : une trentaine partent, les autres
   sont refusés avec un message, et le shell continue.
8. **Quota de mémoire** : un programme reçoit 16 Mio, ou la moitié du reste ;
   un shell lancé par le shell, la moitié du reste, et 13 Mio au moins (ce
   qu'il lui faut pour répondre). `SILEX_CHILD_QUOTA` (en octets), exportée
   ou devant la commande, l'emporte ; une valeur illisible (`16M`) est une
   erreur.
9. **Des commandes externes** : l'image n'en a pas, et le shell d'une fenêtre
   de Terminal n'aurait pas le droit d'en lancer. Les commandes de fichiers
   sont intégrées (voir 4 bis).
10. `ulimit`, `times`, utilisateurs, nom de machine, fuseaux horaires :
    simulés ou absents, voir les tableaux.

## 4 bis. Les commandes de fichiers

Le shell d'une fenêtre de Terminal ne reçoit que son terminal et les fichiers
partagés : il ne peut lancer aucun programme, pas même lui-même. Les commandes
de fichiers (`ls`, `cat`, `cp`, `mv`, `rm`, `mkdir`, `rmdir`, `touch`, `head`,
`tail`, `wc`, `stat`, `clear`) sont donc intégrées, dans la crate
`nacre-fichiers`, sur `std::fs` seul. Le binaire `nacre` les ajoute par
`brush_shell::entry::ExtraBuiltins` ; `brush` ne les a pas.

`brush-coreutils-builtins`, de l'amont, a été écarté pour deux raisons : il
relance le binaire du shell pour chaque commande, ce que Terminal ne permet
pas ; et ses commandes (uutils) ne se compilent pas pour Silex (essayé pour
onze d'entre elles : `errno` et `filetime` ne connaissent pas la cible).

- **Un seul fil** : une commande lit et écrit par morceaux de 16 Kio, et laisse
  entre deux tourner le shell. Ce qu'une commande écrit dans un tuyau part avant
  la suite (`sys::poll::wait_for_output`), et `^C` est entendu entre deux
  morceaux.
- **`^C`** est attendu dès avant le premier passage de la commande. Un travail
  d'arrière-plan ne l'entend pas ; remis au premier plan par `fg`, il entend
  ceux qui viennent ensuite, même occupé par une commande intégrée ou une
  boucle. Si le terminal refuse le premier plan, `fg` échoue et le travail reste
  en arrière-plan ; si c'est au lancement d'un programme du travail, ce
  programme ne part pas et le shell continue d'entendre `^C` pour le reste. À
  l'invite, le shell lit le clavier sur son seul fil : un travail d'arrière-plan
  fait de commandes intégrées n'avance que pendant une commande.
- **Clavier** (`cat`, `cat > note`) : une lecture du terminal ne s'interrompt
  pas sous Silex. Les touches sont donc lues une à une, sans signaux ; l'écho,
  la correction (retour arrière, `^U`), `^D` et `^C` sont faits par la commande.
- **Un fichier est lu jusqu'à la taille qu'il avait à l'ouverture**, depuis sa
  position s'il est redirigé : `cat f >> f`, `head < f >> f` finissent. Ce qui
  arrive ensuite n'est pas lu. Un fichier que le système dit vide et qui se lit
  pourtant est lu comme un flux, jusqu'à sa fin. Limite : l'entrée standard que
  le shell lui-même a reçue d'un autre programme n'est pas reconnue comme
  fichier, donc pas bornée.
- **`tail`** d'un fichier, nommé ou redirigé, le lit depuis sa fin sans le
  garder. D'un tube, il garde les lignes demandées, aussi longues
  soient-elles ; faute de mémoire, il le dit et échoue.
- **`head`** d'un fichier redirigé remet la position juste après ce qu'il a
  écrit : `{ head -n 1; cat; } < f` rend tout `f`. D'un tube, ce qu'il a lu en
  trop est perdu pour la suite.
- **Noms refusés tels qu'ils sont écrits**, avant que le système les lise (la
  std de Silex prend un nom vide pour le dossier courant, et `f/` pour `f`) :
  par `rm` et comme source de `cp` et `mv`, le nom vide, `.` et tout nom fini
  par `/` ; comme destination, le nom vide, et une fin en `/` ou `/.` après ce
  qui n'est pas un dossier ; par `rmdir`, le nom vide et `.`.
- **`..` refusé partout dans le nom** par `rm`, `rmdir`, `touch`, `cp` et `mv`
  (source et destination) : la std de Silex lit `absent/../f` comme `f`, que
  `absent` existe ou non. `cd` d'abord, ou un chemin absolu.
- **Les refus valent par opérande** : `rm bon dossier` supprime `bon`, puis
  refuse `dossier`. De même pour `rmdir`, `mkdir` et `touch`.
- **`rm`** ne supprime que des fichiers ordinaires, avec ou sans `-f` ; un
  dossier, un lien symbolique et `-r` sont refusés.
- **`cp` et `mv`** prennent un seul fichier ordinaire, vers un nom qui n'existe
  pas ou dans un dossier où son nom est libre (`.` compris). Ils refusent un
  dossier, un lien symbolique (source ou destination), une destination qui
  existe, plusieurs sources et, pour `cp`, `-r`. Le chemin des dossiers
  traversés, lui, est résolu par le système.
- **`cp`** crée sa destination neuve (`create_new`), avec sous Unix les droits
  de la source. Il ne la supprime jamais : si la copie échoue, si la source
  finit avant sa taille ou à `^C`, la copie incomplète reste, `cp` le dit
  (`incomplete copy left at …`) et échoue. Une source de taille nulle qui se
  lit pourtant est refusée.
- **Entre la vérification et l'action**, un autre programme peut changer ce
  que le nom désigne ; la std n'a pas d'opération qui fasse les deux d'un coup.
  `mv` remplacerait un fichier créé à cet instant sous le nom de destination ;
  `rm` supprimerait ce qui a pris la place du fichier vérifié ; `rmdir`, pour
  qui la std de Silex vérifie puis supprime, de même.
- **Pas encore** : `-r` et le remplacement d'une destination.
- **`wc -w`** sépare les mots aux blancs ASCII, tabulation verticale comprise,
  comme la locale C.
- **Noms** : les caractères de commande d'un nom de fichier s'affichent `?`,
  sauf par `*` et `echo`, qui les écrivent tels quels.
- **`ls -l`** : type, lecture et écriture (`drw`), taille, date en temps
  universel, nom. Silex n'a ni propriétaire, ni autres droits.
- **`touch`** d'un fichier qui existe échoue : la std de Silex ne pose pas de
  date (`Operation not supported`).
- **`/dev/null`** n'existe que pour les redirections et `test` : `cat < /dev/null`
  marche, `cat /dev/null` non.
- **`ls ..` depuis `/`** échoue : pour le service de fichiers, `/..` n'existe
  pas. `cd ..` y marche, le shell résout le chemin lui-même.

## 5. Ce que la configuration perd par rapport à brush complet

- l'éditeur de ligne `reedline` (historique recherché, complétion en menu,
  coloration à la frappe) : restent `vt` (édition de ligne en mode brut),
  `basic` et `minimal` ;
- le contrôle des tâches par signaux d'arrêt (`^Z`, `bg`) ;
- les descripteurs hérités au-delà de trois ;
- le parallélisme : un seul fil pour l'interprète.

## 6. Construire et essayer

### Essais sur l'hôte

Rien de Silex n'est demandé : `cargo build`, `cargo test`, comme brush. Deux
choses à savoir :

- `resume_pager_of_suspended_program` (`brush-interactive-tests`) échoue, à
  l'identique sur brush `e998e37c` : `.github/workflows/nacre.yml` l'exclut
  par son nom. `run_in_bg_then_fg` et `run_suspend_and_fg` lisent la sortie de
  programmes de l'hôte et échouent aussi si la langue n'est pas l'anglais :
  lancer avec `LC_ALL=C`.
- `brush-compat-tests` a échoué une fois sur un cas parmi 3627, non
  identifié, dans une passe sur plusieurs : échec intermittent, cause inconnue.

### Pour Silex

Avec un dépôt de Pyrite (0.23.0 au moins) qui a posé sa `std`
corrigée (`scripts/std.sh`), sa `getrandom` corrigée (`scripts/crates.sh`)
et les prérequis de `scripts/silex-run.sh` :

| Commande (`PYRITE=<dépôt de Pyrite>` devant chacune) | Ce qu'elle fait |
|---|---|
| `scripts/silex/construire.sh [check\|build\|clippy]` | `nacre` pour `x86_64-unknown-silex`, chaîne épinglée par Pyrite, `-Zbuild-std` ; la `getrandom` corrigée est donnée par `--config`, et `Cargo.lock` est remis tel qu'il était |
| `scripts/silex/lancer.sh <arguments>` ou `--script <fichier>` | `nacre` sous QEMU, avec `std-enfant` de Pyrite comme programme externe |
| `scripts/silex/essais.sh` | `-c 'echo bonjour'`, puis `essais/script.sh` : variables, `cd`, redirections, boucles, fonctions, `&&`/`||`, `export`, programme externe (arguments, environnement, dossier, entrée et sorties vers des fichiers, code de retour), commande absente (127), scripts imbriqués, noms du shell, signaux du shell à lui-même ; puis `essais/tubes.sh` : tubes avec des programmes, substitutions, `pipefail`, gros volumes ; `essais/etages.sh` : étages faits de commandes intégrées, sans fin ou sans lecteur, `read -t` ; `essais/fichiers.sh` : commandes de fichiers, cas d'erreur compris, et tubes plus gros que la mémoire du shell ; `essais/conserve.sh` : ce que `rm`, `cp` et `mv` refusent, et `>>` sur le fichier lu ; `essais/fils.sh` : plus de travaux que de fils |
| `scripts/silex/essais-tty.sh` | `^C` pendant un script non interactif (boucle, sous-shell, substitution, étage d'un tube) : arrêt avec 130, ou piège `INT` ; en interactif, abandon du reste de la ligne ; `ls` en colonnes, `cat` au clavier, `^C` pendant sa lecture et pendant un tube sans fin ; travail d'arrière-plan qui n'entend pas `^C`, puis l'entend après `fg` ; terminal qui refuse le premier plan |
| `scripts/silex/compat.sh` | les cas de compatibilité de brush que bash mène sans outil externe, comparés à bash |
| `scripts/silex/demo-tty.sh` | `nacre` interactif devant le faux terminal de Pyrite : invite, historique, `^C`, `^\`, `trap`, `kill`, `fg`, coprocessus, substitutions, réglages du terminal après un programme interrompu, `exec` |
| `scripts/silex/verifie-premier-plan.sh`, `verifie-mentions.sh` | contrôles de sources (sans Pyrite) |

`NACRE_TAILLE=z` (ou `s`) devant `construire.sh` optimise pour la taille.

Résultats de chaque version : voir `CHANGELOG-NACRE.md`.

### Compatibilité (0.3.0) : 1623 cas sur 1674 comme bash

La suite prend les 1674 cas de brush que bash mène sans outil externe, sur les
3097 vus. Le dossier de travail est neutralisé dans les deux sorties, et les
chemins `/usr`, `/bin/sh`, `/etc/os-release`, que des cas supposent, sont
créés vides sur le volume d'essai. Les 51 écarts :

| Nombre | Cas | Cause |
|---|---|---|
| 13 | `type ls`, `command -v cat`, `exec cat`, `ls -d`… | voulu : bash y mène ces cas sans outil et ne trouve ni `ls` ni `cat` ; ici ils sont intégrés |
| 23 | `ulimit` | Silex n'a pas de limites de ressources par processus |
| 8 | `kill` du shell par lui-même | bash meurt du signal ; ici le shell sort avec 128 + n, Silex n'ayant pas de mort par signal |
| 2 | `type -a` d'une commande mise en mémoire par `hash -p` | écart de brush, le même sous Linux avec ce `PATH` sans outil |
| 2 | `$(exec echo hi)`, `$(exec true)` | écart de brush : `exec` y prend la commande intégrée faute de programme ; le même sous Linux |
| 1 | `printf` vers un tube sans lecteur | 141 attendu : Silex n'a pas `SIGPIPE` |
| 2 | `OSTYPE`, `SHELL` | voulus : `silex`, `nacre` |

## 7. Suites

Contrôle des tâches (`fg`/`bg` d'un travail arrêté), complétion, édition de
ligne riche : pas traités ici.
