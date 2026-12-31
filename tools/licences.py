"""Rassemble les licences des composants livrés dans le paquet .deb (V01).

Usage : python3 tools/licences.py SORTIE. Lit seulement les sources déjà présentes.
"""

import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
CACHE = Path.home() / ".cache/edwin-granola"
ENGINES = [("whisper.cpp", CACHE / "t02/whisper.cpp/LICENSE"),
           ("llama.cpp", CACHE / "s05/llama.cpp/LICENSE")]
MODELS = [("DTLN-aec (modèle)", ROOT / "crates/zveno-dtln/LICENSE")]
NAMES = ("license", "licence", "copying", "notice", "copyright", "unlicense", "ofl")


def shipped(metadata):
    """Paquets liés à l'exécutable : ni outils de compilation, ni dépendances de test."""
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    root = next(p["id"] for p in metadata["packages"] if p["name"] == "zveno")
    seen, todo = set(), [root]
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        todo += [d["pkg"] for d in nodes[current]["deps"]
                 if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((p for p in metadata["packages"] if p["id"] in seen and p["source"]),
                  key=lambda p: (p["name"], p["version"]))


def texts(package):
    folder = Path(package["manifest_path"]).parent
    found = [p for p in sorted(folder.rglob("*"))
             if p.is_file() and p.name.lower().startswith(NAMES)
             and p.suffix.lower() in ("", ".txt", ".md", ".mit", ".apache")
             or p.is_file() and p.name.lower().startswith("license-")]
    return [p.read_text(errors="replace").strip() for p in found]


def main():
    metadata = json.loads(subprocess.run(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1",
         "--filter-platform", "x86_64-unknown-linux-gnu"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout)
    packages = shipped(metadata)
    # Un texte identique est écrit une fois, avec tous les composants qu'il couvre.
    groups, missing = {}, []
    for name, path in ENGINES + MODELS:
        groups.setdefault(path.read_text().strip(), []).append(name)
    for p in packages:
        label = f"{p['name']} {p['version']} ({p['license'] or 'voir le texte'})"
        found = texts(p)
        for text in found:
            owners = groups.setdefault(text, [])
            if label not in owners:
                owners.append(label)
        if not found:
            missing.append(f"{label} · {p['repository'] or 'sans dépôt'}")
    with open(sys.argv[1], "w") as out:
        out.write("Composants tiers livrés avec Zveno et leurs licences.\n")
        if missing:
            out.write("\nSans texte joint à leur source, licence déclarée :\n")
            out.writelines(f"- {m}\n" for m in missing)
        for text, owners in groups.items():
            out.write("\n" + "=" * 78 + "\n" + "\n".join(owners) + "\n" + "-" * 78 + "\n\n")
            out.write(text + "\n")
    print(f"licences · {len(packages)} paquets Rust, 2 moteurs, {len(missing)} sans texte joint")


if __name__ == "__main__":
    main()
