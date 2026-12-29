#!/bin/sh
# Prints what CHANGELOG.md says of a version, for the notes of its release,
# and exits with 1 when it says nothing.
#
#   scripts/release-notes.sh VERSION
set -eu
if [ $# -ne 1 ]; then
	echo "Usage: scripts/release-notes.sh VERSION" >&2
	exit 2
fi
cd "$(dirname "$0")/.."
notes=$(awk -v version="$1" '/^## / { on = $2 == version; next } on' CHANGELOG.md)
if [ -z "$(printf %s "$notes" | tr -d '[:space:]')" ]; then
	echo "release-notes: CHANGELOG.md has nothing under ## $1" >&2
	exit 1
fi
printf '%s\n' "$notes" | sed '/./,$!d'
