#!/bin/sh
# Affiche la section d'une version dans CHANGELOG.md, texte de sa release GitHub.
# Usage : sh tools/notes_version.sh 0.1.0      (échoue si la section manque ou est vide)
set -eu
cd "$(dirname "$0")/.."
notes=$(awk -v title="## $1" '$0 == title { on = 1; next } /^## / { on = 0 } on' CHANGELOG.md)
if [ -z "$(printf %s "$notes" | tr -d '[:space:]')" ]; then
    echo "CHANGELOG.md : aucune section « ## $1 »" >&2
    exit 1
fi
printf '%s\n' "$notes" | sed '/./,$!d'
