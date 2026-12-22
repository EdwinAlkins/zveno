#!/bin/sh
# V01 · Compile les moteurs locaux pour n'importe quel PC x86-64 avec AVX2 (Intel depuis 2013,
# AMD depuis 2015), et non pour le seul processeur de ce poste. ggml vise par défaut le
# processeur qui compile : un moteur ainsi construit s'arrête net sur une autre machine.
# Usage : sh tools/moteurs.sh [cpu|vk] [whisper|llama]   (défaut : cpu, puis les deux)
#         sh tools/moteurs.sh sources [vk]   télécharge les sources, et le SDK Vulkan avec « vk »
# Sortie : MOTEURS_SORTIE, sinon target/.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${MOTEURS_SORTIE:-$root/target}
cache=${MOTEURS_CACHE:-$HOME/.cache/edwin-granola}
kind=${1:-cpu}
# Versions exactes livrées.
whisper_rev=96ec4d9823e9d0211944172da35f9f29134af990 # v1.9.6
llama_rev=f5e6915c28f10330885fcb9243a93ae98d3115ab # b12651, v1.2.0 écartée : voir docs/mises-a-jour.md
sdk=1.4.370.0
sdk_sha256=bb620dd5874ca198e07aebaff9a5824af6dc15074927dc93c43dc525bf42fdc4

# Ne touche pas à un dossier déjà présent.
sources() {
    [ -e "$3" ] && return
    git init -q "$3.tmp"
    git -C "$3.tmp" fetch -q --depth 1 "https://github.com/ggml-org/$1.git" "$2"
    git -C "$3.tmp" -c advice.detachedHead=false checkout -q FETCH_HEAD
    mv "$3.tmp" "$3"
}
if [ "$kind" = sources ]; then
    mkdir -p "$cache/t02" "$cache/s05"
    sources whisper.cpp "$whisper_rev" "$cache/t02/whisper.cpp"
    sources llama.cpp "$llama_rev" "$cache/s05/llama.cpp"
    if [ "${2:-}" = vk ] && [ ! -e "$cache/t02/vulkan-sdk/$sdk" ]; then
        archive="$cache/t02/vulkan-sdk.tar.xz"
        curl -fsSL --retry 3 -o "$archive" \
            "https://sdk.lunarg.com/sdk/download/$sdk/linux/vulkansdk-linux-x86_64-$sdk.tar.xz"
        echo "$sdk_sha256  $archive" | sha256sum -c --quiet
        mkdir -p "$cache/t02/vulkan-sdk"
        tar -xf "$archive" -C "$cache/t02/vulkan-sdk"
        rm "$archive"
    fi
    exit
fi
engines=${2:-whisper llama}
jobs=${MOTEURS_JOBS:-8}
cmake=$(command -v cmake || echo "$root/target/ia-cpu/venv/bin/cmake")
portable="-DGGML_NATIVE=OFF -DGGML_SSE42=ON -DGGML_AVX=ON -DGGML_AVX2=ON -DGGML_FMA=ON -DGGML_F16C=ON -DGGML_BMI2=ON -DGGML_AVX_VNNI=OFF -DGGML_AVX512=OFF"
vulkan=OFF suffix="" extra="" link=""
if [ "$kind" = vk ]; then
    vulkan=ON suffix="-vk" extra="-DCARNET_VULKAN" link="-l:libvulkan.so.1"
    # Le script fourni par le SDK exige bash : donner directement ses chemins.
    : "${VULKAN_SDK:=$(ls -d "$cache"/t02/vulkan-sdk/*/x86_64 | tail -1)}"
    export VULKAN_SDK PATH="$VULKAN_SDK/bin:$PATH" CMAKE_PREFIX_PATH="$VULKAN_SDK"
    # Le SDK n'apporte pas toujours la bibliothèque : lier celle du système.
    vulkanlib=$(ls /usr/lib/x86_64-linux-gnu/libvulkan.so.1 "$VULKAN_SDK"/lib/libvulkan.so.1 2>/dev/null | head -1)
    portable="$portable -DVulkan_LIBRARY=$vulkanlib"
fi
mkdir -p "$out"
for engine in $engines; do
    case $engine in
        whisper) src="$cache/t02/whisper.cpp" lib=whisper code=whisper_bench.cpp prefix=WHISPER ;;
        llama) src="$cache/s05/llama.cpp" lib=llama code=carnet_llama.cpp prefix=LLAMA ;;
        *) echo "Moteur inconnu : $engine" >&2; exit 2 ;;
    esac
    b="$src/build-portable$suffix"
    # shellcheck disable=SC2086
    "$cmake" -S "$src" -B "$b" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF $portable \
        -DGGML_VULKAN=$vulkan "-D${prefix}_BUILD_TESTS=OFF" "-D${prefix}_BUILD_EXAMPLES=OFF" \
        "-D${prefix}_BUILD_SERVER=OFF" "-D${prefix}_BUILD_TOOLS=OFF" "-D${prefix}_CURL=OFF" >/dev/null
    "$cmake" --build "$b" --target "$lib" -j "$jobs" >/dev/null
    vk=""; [ "$kind" != vk ] || vk="$b/ggml/src/ggml-vulkan/libggml-vulkan.a"
    # shellcheck disable=SC2086
    g++ -std=c++17 -O3 -Wall -Wextra -Werror $extra -I"$src/include" -I"$src/ggml/include" \
        "$root/tools/$code" "$b/src/lib$lib.a" "$b/ggml/src/libggml.a" $vk \
        "$b/ggml/src/libggml-cpu.a" "$b/ggml/src/libggml-base.a" \
        -fopenmp -pthread -ldl $link -o "$out/carnet-$engine$suffix.tmp"
    # Remplacer d'un coup : un moteur en marche garde l'ancien fichier.
    mv "$out/carnet-$engine$suffix.tmp" "$out/carnet-$engine$suffix"
    echo "$out/carnet-$engine$suffix"
done
