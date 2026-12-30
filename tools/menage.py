"""Efface de target/ les anciennes compilations, que Cargo garde pour toujours.

Usage : python3 tools/menage.py [--simuler]

Chaque changement de dépendance, de version ou de profil recompile tout à côté de l'ancien.
Pour les paquets du projet, seules les dernières compilations de chaque cible restent. Celles des
dépendances ne sont effacées que si le paquet n'est plus utilisé. Le reste de target/ (moteurs,
modèles, paquets .deb, captures) n'est jamais touché. Au pire, Cargo recompile.
"""

import argparse
import fcntl
from pathlib import Path
import re
import shutil
import sys

ROOT = Path(__file__).resolve().parents[1]
# Vérification, essais et exécution d'une même cible sont des compilations distinctes.
KEPT = 3
HASH = re.compile(r"[0-9a-f]{16}")


def size(path):
    return sum(f.lstat().st_blocks * 512 for f in path.rglob("*") if not f.is_dir())


def units(package):
    """Compilations d'un paquet, par cible : (date, dossier)."""
    found = {}
    for folder in package.iterdir():
        # Un dossier d'une autre forme n'est pas à nous.
        if folder.is_symlink() or not folder.is_dir() or not HASH.fullmatch(folder.name):
            continue
        marks = sorted((folder / "fingerprint").glob("*.json"))
        date = max((f.stat().st_mtime for f in (folder / "fingerprint").glob("*")),
                   default=folder.stat().st_mtime)
        found.setdefault(marks[0].stem if marks else "", []).append((date, folder))
    return found


def stale(profile, ours, known):
    """Dossiers à effacer dans un profil (debug ou release)."""
    build = profile / "build"
    for package in sorted(build.iterdir()) if build.is_dir() else []:
        if package.is_symlink() or not package.is_dir():
            continue
        keep = KEPT if package.name in ours else None if package.name in known else 0
        if keep is None:
            continue
        for group in units(package).values():
            yield from (f for _, f in sorted(group, reverse=True)[keep:])
    incremental, groups = profile / "incremental", {}
    for folder in incremental.iterdir() if incremental.is_dir() else []:
        name = folder.name.rpartition("-")[0]
        if name and folder.is_dir() and not folder.is_symlink():
            groups.setdefault(name, []).append((folder.stat().st_mtime, folder))
    for group in groups.values():
        yield from (f for _, f in sorted(group, reverse=True)[KEPT:])


def names(lock):
    """Paquets du projet (sans source) et tous les paquets de Cargo.lock."""
    ours, known = set(), set()
    for entry in lock.split("[[package]]")[1:]:
        name = re.search(r'^name = "(.+)"', entry, re.M)[1]
        known.add(name)
        if not re.search(r"^source = ", entry, re.M):
            ours.add(name)
    return ours, known


def clean(target, lock, simulate=False):
    """Rend les octets libérés et les profils laissés à une compilation en cours."""
    ours, known = names(lock)
    freed, busy = 0, []
    for profile in (target / "debug", target / "release"):
        locks = [open(p, "rb") for p in sorted(profile.glob(".cargo*lock"))]
        try:
            # Cargo prend ces mêmes verrous.
            for held in locks:
                fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            for folder in list(stale(profile, ours, known)):
                freed += size(folder)
                if not simulate:
                    shutil.rmtree(folder)
        except BlockingIOError:
            busy.append(profile.name)
        finally:
            for held in locks:
                held.close()
    return freed, busy


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--simuler", action="store_true", help="compter sans effacer")
    simulate = parser.parse_args().simuler
    freed, busy = clean(ROOT / "target", (ROOT / "Cargo.lock").read_text(), simulate)
    print(f"target · {freed / 1e9:.1f} Go {'à libérer' if simulate else 'libérés'}")
    for name in busy:
        print(f"target/{name} · compilation en cours, laissé tel quel", file=sys.stderr)


if __name__ == "__main__":
    main()
