"""Vérifie l'absence de Tauri dans les paquets résolus par Cargo (ADR 001)."""

import json
from pathlib import Path
import subprocess
import sys


def main():
    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--all-features"],
        cwd=Path(__file__).resolve().parents[1],
        stdout=subprocess.PIPE,
    )
    if result.returncode:
        return result.returncode

    # Les noms Cargo restent les mêmes en cas de renommage dans le manifeste.
    packages = json.loads(result.stdout)["packages"]
    forbidden = [
        package for package in packages
        if package["name"] == "tauri" or package["name"].startswith(("tauri-", "tauri_"))
    ]
    for package in forbidden:
        print(f"ADR 001 · dépendance interdite — {package['name']} {package['version']}",
              file=sys.stderr)
    if forbidden:
        return 1
    print(f"ADR 001 · {len(packages)} paquets vérifiés, aucune dépendance Tauri")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
