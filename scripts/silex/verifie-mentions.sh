#!/usr/bin/env bash
# Rien de la machine de construction dans ce que le port ajoute au dépôt :
# échoue sur un chemin absolu de dossier personnel ou temporaire, un dossier
# de travail local, une adresse du réseau local, le nom d'utilisateur de la
# machine, ou un chemin sous target/ donné comme dépendance.
set -euo pipefail
cd "$(dirname "$0")/../.."
mapfile -t publie < <(git ls-files README.md CHANGELOG-NACRE.md Cargo.toml nacre nacre-fichiers docs/silex scripts/silex \
    brush-core/src/sys/silex brush-core/src/sys/silex.rs brush-builtins/src/silex.rs)
motifs='/home/|/Users/|/tmp/|/root/|\.superpowers|scratch/|192\.168\.|10\.0\.|target/silex/|\b'"$(id -un)"'\b'
if grep -nIE "$motifs" "${publie[@]}" | grep -v '^scripts/silex/verifie-mentions\.sh:'; then
    echo "mentions de la machine dans ce qui sera publié (ci-dessus)" >&2
    exit 1
fi
echo "mentions : rien de la machine dans ${#publie[@]} fichiers publiés"
