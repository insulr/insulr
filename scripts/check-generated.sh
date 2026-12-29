#!/bin/sh
# Checks the manual pages and completions that `make` generates with
# `insulr generate`, as the code generates them now: groff reads each page,
# and data/man/insulrd.1, without a warning, and bash, zsh and fish each
# parse their completions. It builds insulr (debug) and generates them into
# target/check-generated. It needs groff, bash, zsh and fish.
set -eu
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
out=$target/check-generated
cargo build -q --locked -p insulr
"$target/debug/insulr" generate "$out"

status=0
pages=0
for page in "$out"/man/*.1 data/man/insulrd.1; do
	warnings=$(groff -man -ww -z -Tutf8 "$page" 2>&1)
	pages=$((pages + 1))
	if [ -n "$warnings" ]; then
		echo "check-generated: groff warns about $page:" >&2
		echo "$warnings" | sed 's/^/  /' >&2
		status=1
	fi
done
bash -n "$out/completions/insulr.bash" || status=1
zsh -n "$out/completions/_insulr" || status=1
fish --no-execute "$out/completions/insulr.fish" || status=1
if [ "$status" = 0 ]; then
	echo "check-generated: $pages manual pages and the completions for bash, zsh and fish are well formed"
fi
exit $status
