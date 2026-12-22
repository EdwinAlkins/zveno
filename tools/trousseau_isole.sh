#!/bin/sh
# S02 · Éprouve KeyringSecrets contre un gnome-keyring jetable, sur un bus D-Bus privé.
# Le trousseau de la session n'est jamais ouvert : bus, données et sockets vivent dans un
# dossier temporaire supprimé à la fin. Aucun affichage : une invite de déverrouillage échoue.
# Usage, depuis la racine : sh tools/trousseau_isole.sh
set -eu

for tool in dbus-run-session gnome-keyring-daemon gdbus; do
    command -v "$tool" >/dev/null || { echo "Non exécuté : $tool absent." >&2; exit 2; }
done

root=$(mktemp -d "${TMPDIR:-/tmp}/zveno-trousseau.XXXXXX")
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/data" "$root/run" "$root/config"
chmod 700 "$root/run"

# Compiler hors du bus privé, pour ne mesurer que le test ensuite.
cargo test --offline --locked -p zveno --test trousseau --no-run

env -u DISPLAY -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS \
    XDG_DATA_HOME="$root/data" XDG_RUNTIME_DIR="$root/run" XDG_CONFIG_HOME="$root/config" \
    ZVENO_TROUSSEAU_ISOLE="$root/data" \
    dbus-run-session -- sh -c '
        printf "mot-de-passe-fictif" | gnome-keyring-daemon --unlock --components=secrets >/dev/null
        cargo test --offline --locked -p zveno --test trousseau -- --ignored --nocapture
    '
