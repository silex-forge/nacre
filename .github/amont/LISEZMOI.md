# Automatismes de brush, désactivés dans Nacre

Ce dossier garde, sans les exécuter, les workflows GitHub Actions et la
configuration Dependabot de brush (`reubeno/brush`), tels qu'ils étaient
dans `.github/` à la révision reprise. GitHub ne lit que
`.github/workflows/` et `.github/dependabot.yml` : rien d'ici ne tourne.

Pourquoi : ils publient ou demandent ce que Nacre n'a pas (binaires de
toutes les plates-formes, image de conteneur poussée sur le registre de
brush, canaris, attestations, rapports de sécurité, bancs de mesure,
commentaires sur les demandes de fusion), et ils vérifient des plates-formes
que Nacre ne livre pas.

| Fichier | Ce qu'il faisait |
|---|---|
| `workflows/cd.yaml` | binaires de publication, canaris, attestations |
| `workflows/ci.yaml` | construction et essais sur toutes les plates-formes, bancs, API publique |
| `workflows/ci-reports.yaml` | commentaires de rapport sur les demandes de fusion |
| `workflows/codeql.yml` | analyse CodeQL, résultats dans l'onglet Sécurité |
| `workflows/devcontainer.yaml` | image de conteneur poussée sur le registre de brush |
| `workflows/docs.yaml` | documentation générée |
| `workflows/hooks.yaml` | crochets de pre-commit |
| `workflows/install-script.yaml` | script d'installation de brush |
| `workflows/shellcheck.yaml` | shellcheck sur les scripts |
| `workflows/workflow-checks.yaml` | analyse zizmor des workflows |
| `dependabot.yml` | mises à jour automatiques des dépendances |

Le seul workflow de Nacre est `.github/workflows/nacre.yml`.
