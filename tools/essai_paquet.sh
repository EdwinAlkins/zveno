#!/bin/sh
# V01 · Installe, lance, met à niveau et désinstalle le paquet dans des Ubuntu vierges (Docker).
# Rien n'est installé sur ce poste. Réseau requis pour les dépendances. Aucun micro, aucun modèle.
# Usage : sh tools/essai_paquet.sh [PAQUET.deb]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
deb=$(realpath "${1:-$(ls -t "$root"/target/deb/zveno_*_amd64.deb | head -1)}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$deb" "$work/zveno.deb"
# Même contenu, version suivante, pour la mise à niveau.
fakeroot sh -c "dpkg-deb -R '$deb' '$work/x' && sed -i 's/^Version: .*/&+essai/' '$work/x/DEBIAN/control' && dpkg-deb -b '$work/x' '$work/suivant.deb'" >/dev/null
rm -rf "$work/x"
chmod -R a+rX "$work"

cat > "$work/lancer.sh" <<'IN'
set -eu
cd "$HOME"
export XDG_RUNTIME_DIR="$HOME/run" CARNET_ICONE=0 LIBGL_ALWAYS_SOFTWARE=1
mkdir -p "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
Xvfb :9 -screen 0 1200x780x24 -nolisten tcp 2>/dev/null & x=$!
sleep 1
DISPLAY=:9 dbus-run-session -- sh -c 'zveno & p=$!; sleep 6; kill -0 $p && echo "fenêtre ouverte 6 s"; kill $p' 2>&1 | tail -5
kill $x
grep -h "base.ouverte\|application.prete\|ERREUR" "$HOME"/.local/state/zveno/*.log | tail -3
for m in carnet-whisper carnet-llama carnet-whisper-vk carnet-llama-vk; do
    code=0; "/usr/lib/zveno/$m" >/dev/null 2>&1 || code=$?
    # 2 : aide affichée. 127 : bibliothèque absente. 132 : instruction inconnue.
    echo "$m sort avec $code (2 attendu)"; [ "$code" = 2 ]
done
IN
cat > "$work/noble.sh" <<'IN'
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -qq -y --no-install-recommends /p/zveno.deb >/tmp/apt 2>&1 || { tail -20 /tmp/apt; exit 1; }
echo "installé : $(dpkg-query -W -f '${Version} ${Status}' zveno)"
# Outils de l'essai, après coup : ils ne doivent pas masquer une dépendance oubliée.
for l in libEGL.so.1 libGL.so.1 libwayland-client.so.0 libwayland-egl.so.1 libX11.so.6 libX11-xcb.so.1 libXcursor.so.1 libXi.so.6 libxkbcommon.so.0 libxkbcommon-x11.so.0; do
    ldconfig -p | grep -q "$l" || { echo "bibliothèque absente : $l"; exit 1; }
done
for c in pactl parec pacat xdg-open; do command -v $c >/dev/null || { echo "commande absente : $c"; exit 1; }; done
apt-get install -qq -y --no-install-recommends xvfb dbus-daemon dbus-x11 >/dev/null 2>&1
useradd -m essai
su essai -c "sh /p/lancer.sh"
base=/home/essai/.local/share/zveno/carnet.sqlite3
before=$(sha256sum $base)
apt-get install -qq -y /p/suivant.deb >/dev/null 2>&1
echo "mis à niveau : $(dpkg-query -W -f '${Version}' zveno)"
su essai -c "sh /p/lancer.sh" | grep "fenêtre ouverte"
apt-get remove -qq -y zveno >/dev/null 2>&1
[ ! -e /usr/lib/zveno ] && [ ! -e /usr/bin/zveno ] && [ -s $base ] && echo "désinstallé, notes gardées"
IN
cat > "$work/jammy.sh" <<'IN'
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
if apt-get install -y --no-install-recommends /p/zveno.deb >/tmp/apt 2>&1; then
    echo "installé à tort sur un système trop ancien"; exit 1
fi
echo "refusé comme prévu : $(grep -m1 'libc6' /tmp/apt | sed 's/^ *//')"
IN
essai() {
    docker run --rm --cap-drop NET_RAW -v "$work:/p:ro" "ubuntu:$1" sh "/p/$2.sh" >"$work/$2.log" 2>&1
}
essai 24.04 noble & a=$!
essai 22.04 jammy & b=$!
ok=0
wait $a || ok=1
wait $b || ok=1
echo "== Ubuntu 24.04"; cat "$work/noble.log"
echo "== Ubuntu 22.04"; cat "$work/jammy.log"
exit $ok
