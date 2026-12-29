#!/bin/sh
# Builds the static insulr and insulrd for other machines with `make hosts`,
# as a release does, and checks that both are there for each processor, that
# neither needs a dynamic linker or a shared library, and that those for
# this machine's processor start. It needs readelf and each processor's Rust
# target. HOST_MACHINES=x86_64 checks that one alone.
set -eu
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
machines=${HOST_MACHINES:-x86_64 aarch64}
make hosts HOST_MACHINES="$machines"

status=0
for machine in $machines; do
	built=$target/$machine-unknown-linux-musl/release
	for program in insulr insulrd; do
		# `make hosts` skips a processor whose Rust target isn't installed.
		if [ ! -f "$built/$program" ]; then
			echo "check-static: there's no $built/$program" >&2
			status=1
			continue
		fi
		headers=$(readelf -ldW "$built/$program")
		case $headers in
		*INTERP* | *"(NEEDED)"*)
			echo "check-static: $built/$program isn't static:" >&2
			echo "$headers" | grep -E 'INTERP|\(NEEDED\)' >&2
			status=1
			;;
		esac
	done
	if [ "$machine" = "$(uname -m)" ]; then
		"$built/insulr" --help >/dev/null || status=1
		"$built/insulrd" --help >/dev/null || status=1
	fi
done
if [ "$status" = 0 ]; then
	echo "check-static: insulr and insulrd are static for $machines"
fi
exit $status
