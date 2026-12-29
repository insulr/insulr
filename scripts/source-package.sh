#!/usr/bin/env bash
# Makes the source package of a commit, a release's tag say, in DIR: what
# the openSUSE Build Service (OBS) builds the debs and rpms from, and what
# dpkg-buildpackage and rpmbuild can. Its crates are in it, so that it
# builds without the network.
#
#   scripts/source-package.sh DIR [COMMIT]
#   scripts/source-package.sh --tarball DIR [COMMIT]
#
# With --tarball, it makes one tarball of the tree with the crates in it
# instead, which a release publishes for building without the network.
#
# The version is that of the commit's Cargo.toml. DIR gets the tarball of
# the tree, that of the crates, and from the commit's packaging directory
# the Debian files and their .dsc, the spec and OBS's _constraints. It needs
# git, cargo, xz, and the network for crates cargo hasn't fetched yet.
set -euo pipefail

tarball=false
if [[ ${1:-} == --tarball ]]; then
  tarball=true
  shift
fi
if [[ $# -lt 1 || $# -gt 2 || $1 == -* ]]; then
  echo "Usage: scripts/source-package.sh [--tarball] DIR [COMMIT]" >&2
  exit 2
fi
mkdir -p "$1"
out=$(cd "$1" && pwd)
commit=${2:-HEAD}
cd "$(dirname "$0")/.."

work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-source.XXXXXX")
trap 'rm -r "$work"' EXIT
export LC_ALL=C

version=$(git show "$commit:Cargo.toml" | sed -n 's/^version = "\(.*\)"$/\1/p' | head -n 1)
# Both kinds of package sort 0.2.0~rc.1 before 0.2.0, and a dash would end
# the version.
name=insulr_${version/-/\~}
tree=insulr-${version/-/\~}
stamp=$(git log -1 --format=%ct "$commit")

# pack FILE PATH...: the paths in $work, the same bytes for the same commit.
pack() {
  tar -C "$work" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$stamp" --mode=u=rwX,go=rX \
    -c "${@:2}" | xz -T0 > "$out/$1"
  echo "$out/$1"
}

git archive --prefix="$tree/" "$commit" | tar -x -C "$work"
$tarball || pack "$name.orig.tar.xz" "$tree"

(cd "$work/$tree" && cargo vendor --quiet --locked "$work/vendor")
# What the packages copy to .cargo/config.toml.
cat > "$work/vendor/config.toml" <<END
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
END
if $tarball; then
  mkdir "$work/$tree/.cargo"
  mv "$work/vendor/config.toml" "$work/$tree/.cargo/config.toml"
  mv "$work/vendor" "$work/$tree/vendor"
  pack "insulr-$version-vendored.tar.xz" "$tree"
  exit
fi
pack "$name.orig-vendor.tar.xz" vendor

packaging=$work/$tree/packaging
maintainer=$(sed -n 's/^Maintainer: //p' "$packaging/debian/control")
notes=https://github.com/insulr/insulr/releases/tag/v$version
cp -R "$packaging/debian" "$work/debian"
cat > "$work/debian/changelog" <<END
insulr (${name#*_}-1) unstable; urgency=medium

  * $notes

 -- $maintainer  $(git log -1 --format=%cD "$commit")
END
pack "$name-1.debian.tar.xz" debian

# What `dpkg-source -b` would write, which few machines but Debian's have.
sums() {
  local file
  for file in "$name.orig-vendor.tar.xz" "$name.orig.tar.xz" "$name-1.debian.tar.xz"; do
    echo " $("$1" < "$out/$file" | cut -d' ' -f1) $(stat -c %s "$out/$file") $file"
  done
}
{
  echo "Format: 3.0 (quilt)"
  sed '/^$/q' "$packaging/debian/control" | sed '/^$/d; /^#/d; /^Section:/d; /^Priority:/d; /^Rules-Requires-Root:/d'
  echo "Binary: insulr"
  sed -n '/^Architecture:/p' "$packaging/debian/control"
  echo "Version: ${name#*_}-1"
  echo "Checksums-Sha1:"
  sums sha1sum
  echo "Checksums-Sha256:"
  sums sha256sum
  echo "Files:"
  sums md5sum
} > "$out/$name-1.dsc"
echo "$out/$name-1.dsc"

{
  sed "s/^Version:.*/Version:        ${name#*_}/" "$packaging/rpm/insulr.spec"
  echo "* $(git log -1 --date=format:'%a %b %d %Y' --format=%cd "$commit") $maintainer - ${name#*_}-1"
  echo "- $notes"
} > "$out/insulr.spec"
cp "$packaging/obs/_constraints" "$out/"
echo "$out/insulr.spec"
echo "$out/_constraints"
