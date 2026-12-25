#!/usr/bin/env python3
"""Sous-ensemble des essais de compatibilité de brush pour Silex.

Garde les cas qui n'ont qu'un script sur l'entrée (`stdin`), sans
arguments, environnement, fichiers, terminal ni échec connu, et que bash
(l'oracle, sur l'hôte) mène sans outil externe : lancé avec un PATH vide, il
ne dit jamais « command not found » ni « No such file ». Écrit cases.bin :
par cas, cinq champs séparés par un octet nul (nom, script, sortie attendue,
code attendu, drapeaux : `w` pour ignorer les blancs), et le compte par fichier.

Le chemin du dossier où bash a tourné est remplacé par `@CWD@` dans la
sortie attendue (le porteur fait de même sous Silex), et le PATH est le même
des deux côtés : un dossier qui n'existe pas.

ATTENTION : les scripts des cas tournent avec le bash de l'hôte, sans bac à
sable. Le PATH ne mène à aucun outil, mais une redirection vers un chemin
absolu écrirait hors du dépôt : ne lancer que sur les cas du dépôt, relus.

Usage : gen.py <dossier tests/cases/compat de brush> <sortie cases.bin>
"""
import glob
import os
import subprocess
import sys

import yaml

ALLOWED = {"name", "stdin", "ignore_stderr", "ignore_whitespace"}
# Ce qui ne peut avoir de sens sans terminal ni signaux, quel que soit le cas.
SKIPPED_FILES = {"interactive.yaml", "prompt.yaml", "completion.yaml"}
# Le PATH de l'oracle et de nacre sous Silex : un dossier absent des deux.
NO_PATH = "/nacre-compat-sans-outil"
# Ce qui remplace le dossier de travail dans les sorties comparées.
CWD_MARK = "@CWD@"


def main():
    root, out = sys.argv[1], sys.argv[2]
    work = os.path.join(os.path.dirname(os.path.abspath(out)), "travail")
    os.makedirs(work, exist_ok=True)
    kept, seen, external, slow = [], 0, 0, 0
    for path in sorted(glob.glob(os.path.join(root, "**", "*.yaml"), recursive=True)):
        rel = os.path.relpath(path, root)
        if os.path.basename(path) in SKIPPED_FILES:
            continue
        doc = yaml.safe_load(open(path, encoding="utf-8"))
        if set(doc) - {"name", "cases"}:
            continue
        for case in doc.get("cases", []):
            seen += 1
            if set(case) - ALLOWED or "stdin" not in case:
                continue
            cwd = os.path.join(work, "cwd")
            os.makedirs(cwd, exist_ok=True)
            for entry in os.listdir(cwd):
                subprocess.run(["rm", "-rf", os.path.join(cwd, entry)], check=True)
            try:
                run = subprocess.run(
                    ["/usr/bin/bash", "--norc", "--noprofile"],
                    input=case["stdin"].encode(),
                    capture_output=True,
                    cwd=cwd,
                    env={"LC_ALL": "C", "PS1": "test$ ", "PATH": NO_PATH, "HOME": cwd},
                    timeout=5,
                )
            except subprocess.TimeoutExpired:
                slow += 1
                continue
            if b"command not found" in run.stderr or b"No such file" in run.stderr:
                external += 1
                continue
            name = f"{rel}: {case['name']}"
            flags = "w" if case.get("ignore_whitespace") else ""
            expected = run.stdout.decode("utf-8", "replace").replace(cwd, CWD_MARK)
            kept.append((name, case["stdin"], expected, str(run.returncode), flags))
    with open(out, "wb") as f:
        for fields in kept:
            for field in fields:
                assert "\0" not in field
                f.write(field.encode() + b"\0")
    print(f"{seen} cas vus, {len(kept)} gardés, {external} écartés (outil externe), "
          f"{slow} écartés (plus de 5 s)")


if __name__ == "__main__":
    main()
