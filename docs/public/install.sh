#!/bin/sh
# Installs Insulr (https://insulr.dev) from its packages, with either of:
#
#   curl -fsSL https://insulr.dev/install.sh | sh
#   wget -qO- https://insulr.dev/install.sh | sh
#
# On Debian, Ubuntu, Fedora, openSUSE, and systems built on them, it adds
# Insulr's repository, with the key that signs it, and installs the insulr
# package, which the system's own updates then update. On Arch Linux it
# installs the AUR's package. Anywhere else it changes nothing, and says
# where to read how Insulr is installed there.
#
# It shows the commands it would run, and asks before it runs them. Options
# go after `sh -s --`:
#
#   curl -fsSL https://insulr.dev/install.sh | sh -s -- --dry-run
#
#   --dry-run   show the commands and run none
#   --yes       run them without asking

# The shell reads to the closing brace, on the last line, before it runs any
# of this, so a download that's cut off runs nothing.
{
set -eu

# Where the packages are, in a directory for each of the systems below.
# INSULR_PACKAGES_URL names a copy of it, for testing.
packages=${INSULR_PACKAGES_URL:-https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr}
systems="Debian_13 Ubuntu_26.04 Fedora_44 Fedora_45 openSUSE_Tumbleweed openSUSE_Leap_16.1"
guide=https://insulr.dev/guide/install

fail() {
	printf '\ninstall.sh: %s\n' "$1" >&2
	exit 1
}

have() {
	command -v "$1" >/dev/null 2>&1
}

# What's in the files that $steps adds, which are in $files.
added() {
	# shellcheck disable=SC2086
	tail -n +1 /dev/null $files 2>/dev/null || :
}

# Stops before a step has finished, and says what's left of those before it.
halt() {
	[ -n "$run" ] || fail "nothing was changed."
	rm -f "${download:-}"
	if [ "$(added)" != "$before" ]; then
		left="

It has added Insulr's repository. To take it away again, run:

$undo"
	elif [ -z "$ran" ]; then
		left=" Nothing was changed."
	fi
	fail "that didn't finish, and nothing after it was run. Put right what it says above, and run this again. If it didn't find Insulr, there's no package for $name at the moment: try again tomorrow, or see $guide for other ways.${left:-}"
}

# Shows a command, or once $run is set, runs it as it was shown.
step() {
	if [ -z "$run" ]; then
		printf '%s\n' "$1"
		return
	fi
	printf '\n> %s\n' "$1"
	status=0
	eval "$1" || status=$?
	# With these, zypper has done it, and says that a restart is due (102 and
	# 103), that it left out another repository, which is down (106), or that
	# a package's own script failed (107). A snapshot is thrown away for them.
	case $restart$steps$status in
	*_steps0 | zypper_steps10[2367]) ran=1 ;;
	*) halt ;;
	esac
}

# write FILE TEXT
write() {
	step "echo '$2' | ${sudo}tee $1 >/dev/null"
}

# fetch FILE ADDRESS: as yourself, as sudo drops the address of a proxy, and
# to your home first, so that a download that fails leaves FILE as it was.
fetch() {
	get='curl -fsSLo'
	have curl || get='wget -nv -O'
	download=~/insulr.asc
	step "$get ~/insulr.asc $2 && ${sudo}install -m 644 ~/insulr.asc $1 && rm ~/insulr.asc"
}

# adds FILE...: what $steps adds, and so what takes the repository away.
adds() {
	files=$*
	undo="${sudo}rm -f $files"
}

# The key is fetched each time, as it's extended before it expires.
apt_steps() {
	key=/etc/apt/keyrings/insulr.asc
	list=/etc/apt/sources.list.d/insulr.sources
	adds $list $key
	fetch $key "$packages/$system/Release.key"
	write $list "Types: deb
URIs: $packages/$system/
Suites: /
Signed-By: $key"
	step "${sudo}apt-get update"
	step "${sudo}apt-get install -y insulr"
}

# rpm_repository FILE DIRECTORY KEY
rpm_repository() {
	write "$1" "[insulr]
name=Insulr
baseurl=$packages/$2/
enabled=1
autorefresh=1
skip_if_unavailable=1
gpgcheck=1
repo_gpgcheck=1
pkg_gpgcheck=1
gpgkey=$3"
}

# dnf puts Fedora's version in place of $releasever, so an upgrade of Fedora
# takes Insulr's packages for the new version.
# shellcheck disable=SC2016
dnf_steps() {
	repo=/etc/yum.repos.d/insulr.repo
	adds $repo
	rpm_repository $repo 'Fedora_$releasever' "$packages/Fedora_\$releasever/repodata/repomd.xml.key"
	step "${sudo}dnf install -y insulr"
}

# rpm-ostree, on Silverblue and the like, only takes a key from a file.
# shellcheck disable=SC2016
ostree_steps() {
	repo=/etc/yum.repos.d/insulr.repo
	key=/etc/pki/rpm-gpg/RPM-GPG-KEY-insulr
	adds $repo $key
	fetch $key "$packages/$system/repodata/repomd.xml.key"
	rpm_repository $repo 'Fedora_$releasever' file://$key
	step "${sudo}rpm-ostree install --idempotent insulr"
}

# A Leap with a read-only root installs in a snapshot, which it restarts in,
# and which is thrown away when either command fails.
zypper_steps() {
	repo=/etc/zypp/repos.d/insulr.repo
	adds $repo
	rpm_repository $repo "$system" "$packages/$system/repodata/repomd.xml.key"
	refresh='zypper --non-interactive --gpg-auto-import-keys refresh insulr'
	install='zypper --non-interactive install insulr'
	if [ -n "$restart" ]; then
		step "${sudo}transactional-update --non-interactive run sh -c '$refresh && $install'"
		return
	fi
	# zypper keeps the key, which this names by its last eight digits.
	undo="$undo
${sudo}rpm -e gpg-pubkey-4016ebeb"
	step "$sudo$refresh"
	step "$sudo$install"
}

# The helper asks what it always does, and runs sudo itself.
aur_steps() {
	files='' ran=1
	step "$helper -S --needed ${yes:+--noconfirm }insulr"
}

# Sets $system to the directory of this system's packages, and $steps to
# what installs them.
find_system() {
	ID='' ID_LIKE='' VERSION_ID='' VARIANT_ID='' VERSION_CODENAME='' UBUNTU_CODENAME='' DEBIAN_CODENAME='' PRETTY_NAME=''
	# shellcheck source=/dev/null
	[ ! -r /etc/os-release ] || . /etc/os-release
	name=${PRETTY_NAME:-this system}
	system='' steps=''
	# As "linuxmint/ ubuntu debian linuxmint ": its own ID, then all it's
	# built on.
	case "$ID/ $ID_LIKE $ID " in
	nixos/*)
		fail "on NixOS, Insulr is a flake that you add to your configuration. $guide says how. Nothing was changed."
		;;
	steamos/*) ;;
	*" arch "*)
		system=AUR steps=aur_steps
		;;
	*" debian "* | *" ubuntu "*)
		steps=apt_steps
		case ${UBUNTU_CODENAME:-${DEBIAN_CODENAME:-$VERSION_CODENAME}} in
		trixie) system=Debian_13 ;;
		resolute) system=Ubuntu_26.04 ;;
		esac
		;;
	*" fedora "*)
		system=Fedora_$VERSION_ID steps=dnf_steps
		[ ! -e /run/ostree-booted ] || steps=ostree_steps restart=1
		;;
	opensuse-tumbleweed/*) system=openSUSE_Tumbleweed steps=zypper_steps ;;
	opensuse-leap/*)
		system=openSUSE_Leap_$VERSION_ID steps=zypper_steps
		[ "$VARIANT_ID" != transactional ] || restart=1
		;;
	esac
	case " $systems AUR " in
	*" ${system:-none} "*) ;;
	*)
		fail "there's no package of Insulr for $name. There are packages for $(echo "$systems" | sed 's/ /, /g; s/_/ /g'), Arch Linux, and systems built on these. $guide says how to install it elsewhere. Nothing was changed."
		;;
	esac
	machine=$(dpkg --print-architecture 2>/dev/null || uname -m)
	case $machine in
	x86_64 | amd64 | aarch64 | arm64) ;;
	*) fail "Insulr's packages are for x86_64 and aarch64, and this system is $machine. Nothing was changed." ;;
	esac
}

# Sets $sudo to what goes before a command that needs root.
find_sudo() {
	sudo=''
	if [ "$(id -u)" = 0 ]; then
		[ $system != AUR ] || fail "packages from the AUR aren't built as root. Run this as yourself. Nothing was changed."
	elif have sudo; then
		sudo='sudo '
	elif have doas; then
		sudo='doas '
	elif [ $system != AUR ] && [ -z "$dry" ]; then
		fail "installing a package takes root, and there's no sudo or doas here. Run this as root, in a shell that \`su -\` opens. Nothing was changed."
	fi
}

find_helper() {
	for helper in paru yay; do
		! have $helper || return 0
	done
	fail "Insulr is in the AUR, and there's no paru or yay here to install it with. Nothing was changed. To install it, run:

sudo pacman -S --needed base-devel git
git clone https://aur.archlinux.org/insulr.git
cd insulr
makepkg -si"
}

# An Insulr built from source that hides the package's, and its removal.
find_earlier() {
	# Yours, also when you ran this with sudo.
	home=$(eval "echo ~${SUDO_USER:-${DOAS_USER:-}}")
	for prefix in "$home/.local" /usr/local; do
		[ -e "$prefix/bin/insulr" ] || continue
		as=''
		[ "$prefix" != /usr/local ] || as=${sudo:-${SUDO_USER:+sudo }}
		cat <<-END

			$prefix/bin/insulr was built from source, and your shell finds it before the
			package's. To remove it${restart:+ after the restart}, run these as yourself in the checkout it came from:

			${as}make uninstall PREFIX=$prefix
			/usr/bin/insulr daemon install
		END
	done
}

main() {
	dry='' yes='' run='' ran='' restart=''
	for option; do
		case $option in
		--dry-run) dry=1 ;;
		--yes | -y) yes=1 ;;
		*) fail "there's no option $option. The options are --dry-run and --yes." ;;
		esac
	done
	# The address goes in the commands below.
	case $packages in
	*[!A-Za-z0-9:/._-]*) fail "INSULR_PACKAGES_URL isn't an address this can use: $packages" ;;
	esac

	# What starts with the computer may have none.
	: "${HOME:=/root}"
	find_system
	find_sudo
	[ $system != AUR ] || find_helper

	printf 'To install Insulr on %s, this runs:\n\n' "$name"
	$steps
	if [ -n "$dry" ]; then
		find_earlier
		return
	fi

	before=$(added)
	trap halt INT
	input=/dev/null
	if [ -z "$yes" ]; then
		# Standard input is this script.
		input=/dev/tty
		(: <$input) 2>/dev/null || fail "there's no terminal to ask on. To run these without being asked, put \`sh -s -- --yes\` in place of \`sh\`. Nothing was changed."
		printf '\nRun them? [y/N] ' >$input
		read -r answer <$input || answer=''
		case $answer in
		[Yy] | [Yy][Ee][Ss]) ;;
		*) fail "nothing was changed." ;;
		esac
	fi

	# Files that others can read, whatever yours are.
	umask 022
	run=1
	$steps <$input

	printf '\nInsulr is installed%s. Start it from your applications, or run: insulr\n' "${restart:+ once you restart the computer}"
	find_earlier
}

main "$@"; }
