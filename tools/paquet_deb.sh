#!/bin/sh
# V01 · Paquet .deb de Zveno (format choisi par le porteur le 19 décembre 2026).
# Construit target/deb/zveno_VERSION_amd64.deb à partir des binaires déjà compilés :
# carnet (cargo --release), zveno-whisper et zveno-llama (voir le README). Les modèles ne
# sont pas livrés : l'utilisateur les installe explicitement dans son dossier de données.
# Usage : sh tools/paquet_deb.sh
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/apps/desktop/Cargo.toml" | head -1)
stage="$root/target/deb/stage"
out="$root/target/deb/zveno_${version}_amd64.deb"
for bin in target/release/zveno target/zveno-whisper target/zveno-llama; do
    [ -x "$root/$bin" ] || { echo "Binaire absent : $bin" >&2; exit 1; }
done
# Un moteur compilé pour le seul processeur de ce poste s'arrêterait net ailleurs.
for bin in "$root"/target/zveno-whisper "$root"/target/zveno-llama \
    "$root"/target/zveno-whisper-vk "$root"/target/zveno-llama-vk; do
    [ -x "$bin" ] || continue
    if objdump -d "$bin" | grep -qE 'vpdpbusd|vpdpwssd|%zmm'; then
        echo "Moteur non portable : $bin. Le recompiler avec tools/moteurs.sh" >&2
        exit 1
    fi
done
rm -rf "$stage"
lib="$stage/usr/lib/zveno"
mkdir -p "$lib" "$stage/usr/bin" "$stage/usr/share/applications" \
    "$stage/usr/share/icons/hicolor/scalable/apps" "$stage/usr/share/doc/zveno" "$stage/DEBIAN"
install -m 755 "$root/target/release/zveno" "$lib/zveno"
install -m 755 "$root/target/zveno-whisper" "$lib/zveno-whisper"
[ -x "$root/target/zveno-whisper-vk" ] && install -m 755 "$root/target/zveno-whisper-vk" "$lib/zveno-whisper-vk"
install -m 755 "$root/target/zveno-llama" "$lib/zveno-llama"
[ -x "$root/target/zveno-llama-vk" ] && install -m 755 "$root/target/zveno-llama-vk" "$lib/zveno-llama-vk"
strip --strip-unneeded "$lib"/* 2>/dev/null || true
install -m 755 "$root/packaging/deb/zveno" "$stage/usr/bin/zveno"
install -m 644 "$root/packaging/deb/zveno.desktop" "$stage/usr/share/applications/zveno.desktop"
install -m 644 "$root/packaging/deb/zveno.svg" "$stage/usr/share/icons/hicolor/scalable/apps/zveno.svg"
cat > "$stage/usr/share/doc/zveno/copyright" <<TXT
Zveno
Copyright (C) 2026 William Nauroy

Zveno est un logiciel libre, distribué selon les termes de la licence publique générale
GNU Affero, version 3 (AGPL-3.0-only). Il est fourni SANS AUCUNE GARANTIE, sans même la
garantie implicite de qualité marchande ou d'adéquation à un usage particulier.
Texte complet : LICENSE.gz.

Composants : whisper.cpp, llama.cpp et modèle DTLN-aec (MIT), dépendances Rust (voir Cargo.lock).
Textes complets : composants.gz. Les modèles (Whisper, Qwen) ne sont pas livrés.
TXT
python3 "$root/tools/licences.py" "$stage/usr/share/doc/zveno/composants" >&2
gzip -9n "$stage/usr/share/doc/zveno/composants"
gzip -9nc "$root/LICENSE" > "$stage/usr/share/doc/zveno/LICENSE.gz"
chmod 644 "$stage/usr/share/doc/zveno/LICENSE.gz"
size=$(du -sk "$stage/usr" | cut -f1)
# Bibliothèques liées : dpkg calcule les paquets et leurs versions minimales, sans quoi
# l'installation réussirait sur un système trop ancien où Zveno ne démarre pas.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/debian"
printf 'Source: zveno\n\nPackage: zveno\nArchitecture: amd64\n' > "$work/debian/control"
linked=$(cd "$work" && dpkg-shlibdeps -O "$lib"/* 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
[ -n "$linked" ] || { echo "Dépendances non calculées" >&2; exit 1; }
# Bibliothèques ouvertes au démarrage par la fenêtre (winit, glutin), invisibles pour dpkg.
opened="libegl1, libgl1, libwayland-client0, libwayland-egl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6"
cat > "$stage/DEBIAN/control" <<CTL
Package: zveno
Version: $version
Architecture: amd64
Section: utils
Priority: optional
Installed-Size: $size
Maintainer: William Nauroy <william.nauroy+zveno@gmail.com>
Depends: $linked, $opened, pulseaudio-utils, xdg-utils
Conflicts: edwin-granola
Replaces: edwin-granola
Recommends: gnome-shell-extension-appindicator, xdg-desktop-portal, gnome-keyring, mesa-vulkan-drivers
Description: Local-first meeting notebook with transcription and summaries
 Meeting notes with microphone and system audio capture, local
 transcription (whisper.cpp) and summaries computed locally or by a provider
 the user chooses. Models are downloaded separately. English and French.
CTL
mkdir -p "$(dirname "$out")"
fakeroot dpkg-deb --root-owner-group --build "$stage" "$out" >/dev/null
echo "$out"
# Cargo garde toutes les compilations passées.
python3 "$root/tools/menage.py"
