#!/bin/sh
# Checks docs/public/install.sh, which insulr.dev serves, and installs
# nothing: shellcheck reads it, a dry run on each system below shows the
# commands it should or says why there are none, and cut off after any of its
# lines, or within the last, it runs nothing. Each is tried with sh, bash,
# dash and busybox's sh, those of them that are installed. They see the
# os-release given here and a PATH of stand-ins, where sudo runs nothing.
#
# The commands in docs/install, which the docs show, have to be the ones the
# script shows.
#
#   scripts/check-install.sh           check them, which needs shellcheck
#   scripts/check-install.sh --write   write docs/install from the script
set -eu
cd "$(dirname "$0")/.."
script=docs/public/install.sh

write=false
case ${1:-} in
"") shellcheck "$script" scripts/check-install.sh ;;
--write) write=true ;;
*) echo "check-install: unknown option $1" >&2; exit 2 ;;
esac

shells=''
for shell in sh bash dash busybox; do
	path=$(command -v $shell) || continue
	[ $shell != busybox ] || path="$path sh"
	shells="$shells$path
"
done
status=0
work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-install.XXXXXX")
trap 'rm -r "$work"' EXIT
mkdir "$work/bin" "$work/empty"
for tool in cat rm sed tail; do
	ln -s "$(command -v $tool)" "$work/bin/$tool"
done
for tool in id paru sudo uname wget; do
	# shellcheck disable=SC2016
	printf '#!/bin/sh\necho "$%s"\nexit "${%s_status:-0}"\n' $tool $tool >"$work/bin/$tool"
	chmod +x "$work/bin/$tool"
done
# busybox's sh may run its own id and uname, whatever the PATH.
sed "s|/etc/os-release|$work/os-release|g; s|/run/ostree-booted|$work/ostree-booted|; s|/usr/local|$work/local|
	s|id -u|$work/bin/id|; s|uname -m|$work/bin/uname|" "$script" >"$work/install.sh"
unset SUDO_USER DOAS_USER
export id=1000 uname=x86_64 sudo_status=0 HOME="$work/home"
option=--dry-run

# try NAME SAYS LINE...: with these lines in os-release, it says SAYS.
try() {
	name=$1 says=$2
	shift 2
	printf '%s\n' "$@" >"$work/os-release"
	while read -r shell; do
		[ -n "$shell" ] || continue
		# shellcheck disable=SC2086
		said=$(PATH=$work/bin exec $shell "$work/install.sh" $option 2>&1) || true
		case $said in
		*"$says"*) ;;
		*)
			printf 'check-install: on %s, %s should say "%s", and says:\n%s\n' "$name" "$shell" "$says" "$said" >&2
			status=1
			;;
		esac
	done <<-END
		$shells
	END
}

# shown FILE: docs/install/FILE has the commands that the last try showed.
shown() {
	printf '%s\n' "$said" | sed -n '/runs*:$/,$p' | sed 1,2d >"$work/shown"
	if [ $write = true ]; then
		mkdir -p docs/install
		cp "$work/shown" "docs/install/$1"
	elif ! diff -u "docs/install/$1" "$work/shown" >&2; then
		echo "check-install: docs/install/$1 isn't what install.sh shows; scripts/check-install.sh --write writes it" >&2
		status=1
	fi
}

none="there's no package of Insulr for"
try "Debian 13" "/insulr/Debian_13/Release.key" ID=debian VERSION_ID=13 VERSION_CODENAME=trixie
shown debian.sh
try "Debian 12" "$none Debian 12" ID=debian VERSION_CODENAME=bookworm 'PRETTY_NAME="Debian 12"'
try "Debian testing" "$none Debian forky/sid" ID=debian VERSION_CODENAME=forky 'PRETTY_NAME="Debian forky/sid"'
try "LMDE 7" "/insulr/Debian_13/" ID=linuxmint ID_LIKE=debian VERSION_CODENAME=gigi DEBIAN_CODENAME=trixie
try "Ubuntu 26.04" "/insulr/Ubuntu_26.04/" ID=ubuntu ID_LIKE=debian VERSION_CODENAME=resolute UBUNTU_CODENAME=resolute
shown ubuntu.sh
try "Ubuntu 24.04" "$none Ubuntu 24.04" ID=ubuntu ID_LIKE=debian UBUNTU_CODENAME=noble 'PRETTY_NAME="Ubuntu 24.04"'
try "Linux Mint 27" "/insulr/Ubuntu_26.04/" ID=linuxmint 'ID_LIKE="ubuntu debian"' VERSION_CODENAME=adrien UBUNTU_CODENAME=resolute
try "Fedora 45" "sudo dnf install -y insulr" ID=fedora VERSION_ID=45
shown fedora.sh
try "Fedora 43" "$none Fedora 43" ID=fedora VERSION_ID=43 'PRETTY_NAME="Fedora 43"'
try "Nobara 44" "sudo dnf install -y insulr" ID=nobara 'ID_LIKE="rhel centos fedora"' VERSION_ID=44
try "Rocky Linux 10" "$none Rocky Linux 10.2" ID=rocky 'ID_LIKE="rhel centos fedora"' VERSION_ID=10.2 'PRETTY_NAME="Rocky Linux 10.2"'
try "Tumbleweed" "/insulr/openSUSE_Tumbleweed/" ID=opensuse-tumbleweed 'ID_LIKE="opensuse suse"' VERSION_ID=20261221
shown tumbleweed.sh
try "Leap 16.1" "/insulr/openSUSE_Leap_16.1/" ID=opensuse-leap 'ID_LIKE="suse opensuse"' VERSION_ID=16.1
shown leap.sh
try "Leap 16.1 with a read-only root" "sudo transactional-update --non-interactive run" ID=opensuse-leap VERSION_ID=16.1 VARIANT_ID=transactional
try "Leap 15.6" "$none Leap 15.6" ID=opensuse-leap 'ID_LIKE="suse opensuse"' VERSION_ID=15.6 'PRETTY_NAME="Leap 15.6"'
try "MicroOS" "$none MicroOS" ID=opensuse-microos 'ID_LIKE="suse opensuse opensuse-tumbleweed"' PRETTY_NAME=MicroOS
try "Arch Linux" "paru -S --needed insulr" ID=arch
try "Manjaro" "paru -S --needed insulr" ID=manjaro ID_LIKE=arch
try "SteamOS" "$none SteamOS" ID=steamos ID_LIKE=arch PRETTY_NAME=SteamOS
try "NixOS" "on NixOS, Insulr is a flake" ID=nixos
try "Alpine" "$none Alpine" ID=alpine PRETTY_NAME=Alpine
try "no os-release" "$none this system" ''
uname=armv7l try "32-bit Raspberry Pi OS" "for x86_64 and aarch64" ID=raspbian ID_LIKE=debian VERSION_CODENAME=trixie
id=0 try "Arch Linux as root" "aren't built as root" ID=arch
id=0 try "Debian as root" "
apt-get install -y insulr" ID=debian VERSION_CODENAME=trixie
option=--yes
for sudo_status in 0 102 103 106 107; do
	try "Tumbleweed, sudo ending with $sudo_status" "Insulr is installed. Start it" ID=opensuse-tumbleweed
done
for sudo_status in 1 100 101 104 105; do
	try "Tumbleweed, sudo ending with $sudo_status" "Nothing was changed." ID=opensuse-tumbleweed
done
sudo_status=106 try "Fedora 45, sudo ending with 106" "that didn't finish" ID=fedora VERSION_ID=45
sudo_status=0 option=--dry-run
mkdir -p "$work/home/.local/bin" "$work/local/bin"
touch "$work/home/.local/bin/insulr" "$work/local/bin/insulr"
try "Fedora 45 with an earlier install" "
make uninstall PREFIX=$work/home/.local
/usr/bin/insulr daemon install" ID=fedora VERSION_ID=45
try "Fedora 45 with an earlier install for everyone" "
sudo make uninstall PREFIX=$work/local" ID=fedora VERSION_ID=45
rm "$work/home/.local/bin/insulr" "$work/local/bin/insulr"
touch "$work/ostree-booted"
mv "$work/bin/wget" "$work/bin/curl"
try "Silverblue 45" "sudo rpm-ostree install --idempotent insulr" ID=fedora VERSION_ID=45
shown fedora-atomic.sh
rm "$work/bin/paru"
try "Arch Linux with no AUR helper" "makepkg -si" ID=arch
shown arch.sh
rm "$work/bin/sudo"
try "Debian without sudo" "
apt-get install -y insulr" ID=debian VERSION_CODENAME=trixie

# Everything a cut-off script would run isn't in an empty PATH, which the
# shell then says. The last length is the whole script but its last brace.
size=$(wc -c <"$script")
last=$(tail -n 1 "$script" | wc -c)
cuts="$(LC_ALL=C awk '{ n += length($0) + 1; print n }' "$script" | sed '$d') $(seq $((size - last)) $((size - 2)))"
while read -r shell; do
	[ -n "$shell" ] || continue
	for cut in $cuts; do
		# shellcheck disable=SC2086
		said=$(head -c "$cut" "$script" | (PATH=$work/empty exec $shell -s -- --dry-run) 2>&1) || true
		case $said in
		*"not found"* | *"To install Insulr"* | *install.sh:*)
			printf 'check-install: cut off after %s bytes, %s runs some of it:\n%s\n' "$cut" "$shell" "$said" >&2
			status=1
			;;
		esac
	done
done <<END
$shells
END
if [ "$status" = 0 ]; then
	echo "check-install: install.sh does as it should with $(echo "$shells" | sed '/^$/d; s/.*\///' | paste -sd, - | sed 's/,/, /g')"
fi
exit $status
