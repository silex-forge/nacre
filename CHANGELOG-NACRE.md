# Journal de Nacre

Versions du port de brush sur Silex (crate `nacre`). Le journal de brush
lui-même est `CHANGELOG.md`, tenu par l'amont.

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
