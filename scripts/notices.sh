#!/bin/sh
# Writes THIRD-PARTY-NOTICES, the licenses of what Insulr's programs are
# built from: the Rust crates, as cargo-about finds them with the settings
# and template in packaging/notices, and the license files of those
# published without them, kept there too; Rust's standard library, and what
# the static programs have from Rust besides, whose license files are in
# packaging/notices/std; the syntax definitions from bat that two-face builds
# into the viewers; and the files in crates/insulr-gtk/vendor. Run it after
# changing the dependencies or the vendored files.
#
#   scripts/notices.sh           write the file
#   scripts/notices.sh --check   compare it instead, and exit with 1 when
#                                the one here isn't what would be written, or
#                                Rust's library has a crate not named below
#
# It needs the network and cargo-about, at the version CI checks with, as
# another may word the file differently:
#
#   cargo install cargo-about@0.9.3 --locked --features cli
set -eu
cd "$(dirname "$0")/.."

check=false
case ${1:-} in
"") ;;
--check) check=true ;;
*) echo "notices: unknown option $1" >&2; exit 2 ;;
esac
if ! command -v cargo-about >/dev/null 2>&1; then
	echo "notices: needs cargo-about: cargo install cargo-about@0.9.3 --locked --features cli" >&2
	exit 2
fi
work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-notices.XXXXXX")
trap 'rm -r "$work"' EXIT

rule=--------------------------------------------------------------------------------

# vendored DIR NAME URL
vendored() {
	printf '%s\n%s, %s, in crates/insulr-gtk/vendor/%s\n\n' "$rule" "$2" "$3" "$1"
	cat "crates/insulr-gtk/vendor/$1/LICENSE"
	printf '\n'
}

# repository FILE CRATES URL
repository() {
	printf '%s\n%s, %s\n\n' "$rule" "$2" "$3"
	cat "packaging/notices/$1"
	printf '\n'
}

# library FILE NAME URL
library() {
	repository "std/$1.LICENSE" "$2" "$3"
}

# The crates of Rust's library, by the names its files have: its own, those
# from elsewhere that Insulr's programs have code of, whose licenses are
# written below, and those they have none of. cfg_if is a macro, getopts is
# for tests, and rustc_literal_escaper is for procedural macros.
#
# The licenses are those of Rust 1.101, and MIT's where there's a choice. Look
# at them again when a newer Rust has a crate that isn't here, which this
# script says, and add it to the names, and to the licenses if the programs
# have code of it. A program linked with -Clink-arg=-Wl,-Map=FILE lists that
# in FILE. The static ones, which rust-lld links by itself (see `make hosts`),
# take -Clink-arg=-Map=FILE. In Rust's repository, library/Cargo.lock has the
# crates' versions, REUSE.toml the parts of the library that come from others,
# and src/ci/docker/scripts/musl.sh the version of musl, which this script
# doesn't look at.
crates="alloc compiler_builtins core panic_abort panic_unwind proc_macro
	profiler_builtins rustc_std_workspace_alloc rustc_std_workspace_core
	rustc_std_workspace_std std std_detect sysroot test unwind
	addr2line adler2 gimli hashbrown libc memchr miniz_oxide object rustc_demangle
	cfg_if getopts rustc_literal_escaper"
unknown=
for file in "$(rustc --print target-libdir)"/lib*.rlib; do
	[ -e "$file" ] || continue
	crate=$(basename "$file" | sed 's/^lib//; s/-[0-9a-f]*\.rlib$//')
	echo "$crates" | grep -qw "$crate" || unknown="$unknown $crate"
done

# For the whole workspace, as the tests' build has it built already.
cargo build -q --locked --workspace --example syntax-licenses
syntaxes=${CARGO_TARGET_DIR:-target}/debug/examples/syntax-licenses

{
	cargo about generate --locked -c packaging/notices/about.toml packaging/notices/about.hbs
	printf 'Crates without their license files\n----------------------------------\n\n'
	printf 'These crates are published without a license file, so the MIT License\n'
	printf 'above lists them with no copyright line. Their repositories have these.\n\n'
	repository webkit6-rs.LICENSE "javascriptcore6, javascriptcore6-sys, webkit6 and webkit6-sys" \
		https://gitlab.gnome.org/World/Rust/webkit6-rs
	repository drm-fourcc-rs.LICENSE "drm-fourcc, by Daniel Franklin, whose license has no copyright line" \
		https://github.com/danielzfranklin/drm-fourcc-rs
	repository profiling.LICENSE "profiling and profiling-procmacros" \
		https://github.com/aclysma/profiling
	printf "Rust's standard library\n-----------------------\n\n"
	printf "Each program has Rust's standard library built in, with parts and crates\n"
	printf 'that come from other projects. Their licenses are these, as of Rust 1.101.\n\n'
	library rust "The standard library" \
		https://github.com/rust-lang/rust/tree/1.101.0/library
	library unicode "The standard library's Unicode tables" \
		https://github.com/rust-lang/rust/blob/1.101.0/library/core/src/unicode/unicode_data.rs
	library compiler_builtins "compiler_builtins, partly from LLVM's compiler-rt" \
		https://github.com/rust-lang/rust/tree/1.101.0/library/compiler-builtins
	library libm "libm, which is part of compiler_builtins" \
		https://github.com/rust-lang/rust/tree/1.101.0/library/compiler-builtins/libm
	library backtrace backtrace \
		https://github.com/rust-lang/backtrace-rs/tree/d902726a1dcdc1e1c66f73d1162181b5423c645b
	library crossbeam-channel "The standard library's channels, from crossbeam-channel" \
		https://github.com/crossbeam-rs/crossbeam/tree/crossbeam-channel-0.5.17/crossbeam-channel
	library addr2line "addr2line 0.27.1" https://github.com/gimli-rs/addr2line/tree/v0.27.1
	library adler2 "adler2 2.0.1, by Jonas Schievink and oyvindln, whose license has no copyright line" \
		https://github.com/oyvindln/adler2/tree/89a031a0f42eeff31c70dc598b398cbf31f1680f
	library gimli "gimli 0.34.0" https://github.com/gimli-rs/gimli/tree/v0.34.0
	library hashbrown "hashbrown 0.17.1" https://github.com/rust-lang/hashbrown/tree/v0.17.1
	library libc "libc 0.2.191" https://github.com/rust-lang/libc/tree/0.2.191
	library memchr "memchr 2.8.3" https://github.com/BurntSushi/memchr/tree/2.8.3
	library miniz_oxide "miniz_oxide 0.9.1" \
		https://github.com/Frommi/miniz_oxide/tree/4e582392df3a739d2b0dfd2c537dc33e8942be38/miniz_oxide
	library object "object 0.39.1" https://github.com/gimli-rs/object/tree/v0.39.1
	library rustc-demangle "rustc-demangle 0.1.28" \
		https://github.com/rust-lang/rustc-demangle/tree/rustc-demangle-v0.1.28
	printf 'musl and libunwind\n------------------\n\n'
	printf 'The static insulr and insulrd for other machines also have a C library and\n'
	printf 'an unwinder built in, which come with Rust. Their licenses are these, as of\n'
	printf 'Rust 1.101.\n\n'
	library musl "musl 1.2.5" https://musl.libc.org/releases/musl-1.2.5.tar.gz
	library libunwind "LLVM's libunwind, and crtbegin and crtend from its compiler-rt" \
		https://github.com/rust-lang/llvm-project/tree/92e03afdfa564c44fe05fac9cc43180df9a9859d/libunwind
	printf 'Syntax definitions\n------------------\n\n'
	printf 'The viewers highlight code with the syntax definitions that bat collects\n'
	printf '(https://github.com/sharkdp/bat), which two-face builds in. Those whose\n'
	printf 'licenses ask to be credited are these.\n\n'
	"$syntaxes"
	printf 'Files in the viewers\n--------------------\n\n'
	printf 'The viewers build in these files from other projects.\n\n'
	vendored github-markdown-css github-markdown-css https://github.com/sindresorhus/github-markdown-css
	vendored mathjax MathJax https://github.com/mathjax/MathJax
	vendored mermaid Mermaid https://github.com/mermaid-js/mermaid
	vendored octicons Octicons https://github.com/primer/octicons
	vendored starry-night starry-night https://github.com/wooorm/starry-night
} > "$work/written"
# Some license files end their lines with CRLF.
tr -d '\r' < "$work/written" > "$work/notices"
status=0
if ! $check; then
	cp "$work/notices" THIRD-PARTY-NOTICES
	echo "notices: wrote THIRD-PARTY-NOTICES"
elif diff -u THIRD-PARTY-NOTICES "$work/notices"; then
	echo "notices: THIRD-PARTY-NOTICES is current"
else
	echo "notices: THIRD-PARTY-NOTICES isn't what the dependencies and the vendored files have. scripts/notices.sh writes it again" >&2
	status=1
fi
if [ -n "$unknown" ]; then
	echo "notices: the standard library of $(rustc --version | cut -d ' ' -f 1,2) has crates that scripts/notices.sh doesn't name:$unknown. Where it lists the others, it says what to do" >&2
	if $check; then status=1; fi
fi
exit $status
