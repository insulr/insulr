#!/usr/bin/env bash
# Builds a release of Insulr for this machine's processor, and packs what
# `make install` puts in /usr as insulr-VERSION-linux-MACHINE.tar.xz in DIR,
# in a directory named as the tarball is.
#
#   scripts/app-tarball.sh DIR
#
# The release workflow publishes the tarball, and Arch's insulr-bin installs
# it. A build needs libraries as new as those it was made with, so the
# workflow runs this on Debian 13, which has the oldest that Insulr
# supports. It needs xz, gettext, and what building Insulr needs.
set -euo pipefail

if [[ $# -ne 1 || $1 == -* ]]; then
  echo "Usage: scripts/app-tarball.sh DIR" >&2
  exit 2
fi
mkdir -p "$1"
out=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."

work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-app.XXXXXX")
trap 'rm -r "$work"' EXIT

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
name=insulr-$version-linux-$(uname -m)

# The programs for other machines stay out, if `make hosts` built them: a
# release's `insulr host install` fetches them.
make INSULR_RELEASE=1
make install INSULR_RELEASE=1 HOST_MACHINES= DESTDIR="$work/$name" PREFIX=/usr

tar -C "$work" --sort=name --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX \
  -c "$name" | xz -T0 > "$out/$name.tar.xz"
echo "$out/$name.tar.xz"
