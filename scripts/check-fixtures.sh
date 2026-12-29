#!/bin/sh
# Checks that no fixture of a released file format has changed since the
# last release, the latest tag v*: a released format is read as its
# fixtures say for good, so a change to one is a new format, with a fixture
# of its own (see docs/development/formats.md). New fixtures are fine, and
# so are changes to the .loaded files beside them, which the tests check.
#
# Outside a git checkout, or in one with no release yet, there's nothing to
# compare, and it passes.
set -eu
cd "$(dirname "$0")/.."
if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
	echo "check-fixtures: not a git checkout, so there's no release to compare with"
	exit 0
fi
if ! tag=$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null); then
	echo "check-fixtures: no release tagged yet, so there's nothing to compare with"
	exit 0
fi
changed=$(git diff --no-renames --name-only --diff-filter=DM "$tag" -- ':(glob)crates/*/formats/**/*.toml')
if [ -n "$changed" ]; then
	echo "check-fixtures: these fixtures were released in $tag and have changed since:" >&2
	echo "$changed" | sed 's/^/  /' >&2
	echo "Put them back as $tag has them, and write a new format with a fixture of its own." >&2
	exit 1
fi
echo "check-fixtures: the released fixtures are as $tag has them"
