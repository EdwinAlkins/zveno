"""Écrit versions.json, lu par Zveno pour annoncer une mise à jour.

Usage : gh api repos/PROPRIETAIRE/DEPOT/releases | python3 tools/versions_site.py > site/versions.json

Seules les releases publiées comptent : un brouillon annoncerait un paquet introuvable.
Les nouveautés viennent de CHANGELOG.md, sans la partie Install.
"""

import json
from pathlib import Path
import re
import sys

KEPT = 20  # l'application refuse un fichier trop gros


def notes(changelog, version):
    """Section d'une version, sans sa partie Install."""
    section = re.search(rf"^## {re.escape(version)}\n(.*?)(?=^## |\Z)", changelog, re.M | re.S)
    if not section:
        return ""
    return re.sub(r"^### Install\n.*?(?=^### |\Z)", "", section[1], flags=re.M | re.S).strip()


def catalog(releases, changelog):
    versions = []
    for release in releases:
        version = release["tag_name"].removeprefix("v")
        if release["draft"] or release["prerelease"] or not re.fullmatch(r"\d+\.\d+\.\d+", version):
            continue
        package = next(
            (a for a in release["assets"] if a["name"] == f"zveno_{version}_amd64.deb"), None
        )
        if package is None:
            continue
        versions.append({
            "version": version,
            "date": release["published_at"][:10],
            "notes": notes(changelog, version),
            "url": package["browser_download_url"],
            "sha256": (package.get("digest") or "").removeprefix("sha256:"),
        })
    versions.sort(key=lambda v: [int(n) for n in v["version"].split(".")], reverse=True)
    if not versions:
        raise SystemExit("aucune release publiée avec un paquet")
    return {"latest": versions[0]["version"], "versions": versions[:KEPT]}


if __name__ == "__main__":
    text = (Path(__file__).resolve().parents[1] / "CHANGELOG.md").read_text(encoding="utf-8")
    json.dump(catalog(json.load(sys.stdin), text), sys.stdout, ensure_ascii=False, indent=1)
    print()
