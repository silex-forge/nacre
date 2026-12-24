# Nacre : brush sur Silex — inventaire du port

Nacre est le port du shell [brush](https://github.com/reubeno/brush) (MIT,
« Copyright (c) 2024 reuben olinsky », fichier `LICENSE` gardé tel quel) sur
Silex : micro-noyau Basalte, bibliothèque standard de Rust fournie par
Pyrite. Ce document dit ce que brush demande au système, crate par crate, ce
que la `std` de Silex offre en face, et ce que le port en fait.

- Amont : `e998e37c` (brush-shell 0.5.0).
- `std` lue : Pyrite 0.21.0 (`a0002f4`), correctifs `0001` à `0028`, Rust
  1.96.0. Lue dans le code (`library/std/src/sys/**/silex.rs`,
  `std/src/os/silex.rs`), pas seulement dans sa documentation.
- Cible : `x86_64-unknown-silex` — `target_os = "silex"`, sans
  `target_family` : ni `unix`, ni `windows`, ni `wasm`.

## 1. Origine du code

La couche Silex de ce dépôt vient d'une série de quinze correctifs écrite
pour Pyrite sur l'amont `542727c` (un commit avant `e998e37c`), appliquée
ici sans conflit. Elle ajoute `brush-core/src/sys/silex/` et touche le
reste de brush le moins possible (une trentaine de lignes de `cfg` hors de
`sys`). Rien de brush n'est copié dans un autre dépôt.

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
| Attendre un enfant | `tokio::process::Child::wait`, `waitid`/`waitpid` (`nix`), `SIGCHLD` | `Child::wait`, `try_wait`, `kill` ; pas d'attente de « n'importe quel enfant » ; code de sortie, ou faute, ou mise à mort (`ExitStatusExt::{fault, killed}`) | `Child::wait` sur un fil ; tué = 137 |
| Tubes | `std::io::pipe()` (tube du noyau), donné aux enfants par descripteur ; lecture asynchrone par `tokio::net::unix::pipe` | `Stdio::piped()` parent ↔ enfant seulement ; **`std::io::pipe()` : `Unsupported`** ; **`Stdio::from(ChildStdout)` : `Unsupported`** ; `try_clone` d'un bout : `Unsupported` | tubes en mémoire de la variante wasm, entre commandes intégrées ; **un tube donné à une commande externe est refusé** (« tuyaux : attend le noyau ») : voir 4 |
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
ne peut pas bloquer son fil en attendant une autre tâche ; les tubes en
mémoire de la variante wasm rendent donc `WouldBlock` sur un tube vide et
leurs lecteurs cèdent la main. `spawn_blocking` de brush y devient « lancer et
attendre la fin ».

## 4. Ce qui manque aujourd'hui

1. **Tube vers ou depuis un programme externe** : `ls | wc`, `x=$(ls)`,
   `echo a | cat`, `cmd <<< texte`, substitution de processus avec un
   programme externe. Refusés tant que la `std` ne sait ni créer un tube
   (`std::io::pipe()`), ni donner à un enfant le tube d'un autre. Les tubes
   entre commandes intégrées (`echo a | read x`, `x=$(echo a)`) marchent.
2. **Descripteurs 3 et plus** chez un enfant (`3< f cmd`, coprocessus avec
   un programme externe) : un processus Silex n'a que trois flux.
3. **Arrêt et reprise** : `^Z`, `bg`, `fg` d'un travail arrêté, `suspend`.
4. **Signaux hors du terminal** : `SIGPIPE`, `SIGCHLD`, `SIGUSR1`… ne se
   déclenchent jamais ; `trap '' INT` n'est pas hérité par les enfants.
5. **Des commandes** : ni `ls`, ni `cat`, ni `cp` dans l'image ; seules les
   commandes intégrées existent.
6. `ulimit`, `times`, utilisateurs, nom de machine, fuseaux horaires :
   simulés ou absents, voir les tableaux.

## 5. Ce que la configuration perd par rapport à brush complet

- l'éditeur de ligne `reedline` (historique recherché, complétion en menu,
  coloration à la frappe) : restent `vt` (édition de ligne en mode brut),
  `basic` et `minimal` ;
- le contrôle des tâches par signaux d'arrêt (`^Z`, `bg`) ;
- les tubes du noyau (point 1 ci-dessus) et les descripteurs hérités ;
- le parallélisme : un seul fil pour l'interprète.

## 6. Construire et essayer

Sur l'hôte, rien de Silex n'est demandé : `cargo build`, `cargo test`,
comme brush.

Pour Silex, avec un dépôt de Pyrite (0.21.0 au moins) qui a posé sa `std`
corrigée (`scripts/std.sh`), sa `getrandom` corrigée (`scripts/crates.sh`)
et les prérequis de `scripts/silex-run.sh` :

| Commande (`PYRITE=<dépôt de Pyrite>` devant chacune) | Ce qu'elle fait |
|---|---|
| `scripts/silex/construire.sh [check\|build\|clippy]` | `nacre` pour `x86_64-unknown-silex`, chaîne épinglée par Pyrite, `-Zbuild-std` ; la `getrandom` corrigée est donnée par `--config`, et `Cargo.lock` est remis tel qu'il était |
| `scripts/silex/lancer.sh <arguments>` ou `--script <fichier>` | `nacre` sous QEMU, avec `std-enfant` de Pyrite comme programme externe |
| `scripts/silex/essais.sh` | `-c 'echo bonjour'`, puis `essais/script.sh` : variables, `cd`, redirections, boucles, fonctions, `&&`/`||`, substitution de commande et tube entre commandes intégrées, `export`, programme externe (arguments, environnement, dossier, entrée et sorties vers des fichiers, code de retour), commande absente (127), code de sortie du script |
| `scripts/silex/compat.sh` | les cas de compatibilité de brush que bash mène sans outil externe, comparés à bash |
| `scripts/silex/demo-tty.sh` | `nacre` interactif devant le faux terminal de Pyrite : invite, historique, `^C`, `^\`, `trap`, `kill`, `fg`, coprocessus, substitutions, `exec` |
| `scripts/silex/verifie-premier-plan.sh`, `verifie-mentions.sh` | contrôles de sources (sans Pyrite) |

Résultats de la version 0.1.0 : voir `CHANGELOG-NACRE.md`.

## 7. Suites


Contrôle des tâches (`fg`/`bg` d'un travail arrêté), complétion, édition de
ligne riche : pas traités ici.
