#!/usr/bin/env bash
# Builds Insulr and installs it for the current user with the Makefile and
# PREFIX=~/.local: the binaries in ~/.local/bin, and the desktop entry,
# icons, AppStream file, translations, manual pages, completions and
# licenses in ~/.local/share.
# The static insulr and insulrd that `insulr host install` sends to other
# machines go in ~/.local/lib/insulr/hosts, for each processor whose Rust
# target is installed (see `make hosts`).
# Then `insulr daemon install` installs the insulrd user service. Install
# the dependencies first, which docs/guide/install.md lists.
#
# --no-service skips the user service: the app then starts insulrd itself
# while it runs. The service is also skipped where systemd's user manager
# isn't on the session bus, where insulrd would ask it for each terminal's
# scope.
#
# --dry-run prints each command the script would run, and make's own
# commands under it, and runs none of them.
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
  echo "Usage: scripts/install.sh [--no-service] [--dry-run]"
}

service=1
dry=0
for arg; do
  case $arg in
    --no-service) service=0 ;;
    --dry-run) dry=1 ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "install.sh: unknown option '$arg'. The options are --no-service and --dry-run" >&2
      exit 2
      ;;
  esac
done

show() {
  printf '+'
  printf ' %q' "$@"
  printf '\n'
}

# Prints a command, then runs it, or in a dry run doesn't.
run() {
  show "$@"
  ((dry)) || "$@"
}

# make, which prints its own commands as it runs them, and in a dry run
# prints those it would run.
run_make() {
  show make "$@"
  if ((dry)); then
    make --dry-run --no-print-directory "$@" | sed 's/^/    /'
  else
    make "$@"
  fi
}

# Whether systemd's user manager is on the bus the service would have: the
# one its environment names, else the one in its runtime directory. MANAGED
# in crates/insulr-core/src/units.rs, which insulr checks, is the same.
managed() {
  local env bus dir
  env=$(systemctl --user show-environment 2>/dev/null) &&
    bus=$(printf "%s\n" "$env" | sed -n "s/^DBUS_SESSION_BUS_ADDRESS=//p") &&
    dir=$(printf "%s\n" "$env" | sed -n "s/^XDG_RUNTIME_DIR=//p") &&
    busctl --address="${bus:-unix:path=${dir:-/run/user/$(id -u)}/bus}" status org.freedesktop.systemd1 >/dev/null 2>&1
}

# Whether a directory is on the PATH, with or without a slash at its end.
on_path() {
  local entry entries
  IFS=: read -ra entries <<<"$PATH"
  for entry in "${entries[@]}"; do
    [[ ${entry%/} != "${1%/}" ]] || return 0
  done
  return 1
}

prefix=$HOME/.local
bindir=${BINDIR:-$prefix/bin}
# A relative one is in the checkout, where make runs.
[[ $bindir == /* ]] || bindir=$PWD/${bindir#./}
run_make
run_make hosts
run_make install-bin install-desktop install-translations install-man install-completions install-licenses install-hosts PREFIX="$prefix" BINDIR="$bindir"
# debug builds run as dev.insulr.Insulr.Devel and look up that icon name
icons=$prefix/share/icons/hicolor
run install -Dm644 data/icons/hicolor/scalable/apps/dev.insulr.Insulr.svg "$icons/scalable/apps/dev.insulr.Insulr.Devel.svg"
run gtk-update-icon-cache -q -t "$icons" 2>/dev/null || true
# GNOME Shell reads search providers from the system's data directories
# alone, which need root.
provider=gnome-shell/search-providers/dev.insulr.Insulr.search-provider.ini
if [[ ! -e /usr/local/share/$provider && ! -e /usr/share/$provider ]]; then
  echo "GNOME Shell's search finds Insulr once its search provider is installed. To install it, run:"
  echo "  sudo install -Dm644 data/dev.insulr.Insulr.search-provider.ini /usr/local/share/$provider"
fi
if ((service)); then
  if managed; then
    run "$bindir/insulr" daemon install
    if ((dry)); then
      echo "    writes insulrd.service and insulrd.socket in ${XDG_DATA_HOME:-$HOME/.local/share}/systemd/user, then enables and starts the socket"
    fi
  else
    echo "systemd's user manager isn't on the session bus, so the insulrd service isn't installed. The app starts insulrd itself."
    echo "To have the service, install the session bus, such as dbus-user-session on Debian and Ubuntu, then run: insulr daemon install"
  fi
fi
if ! on_path "$bindir"; then
  dir=${bindir%/}
  [[ $dir != "$HOME"/* ]] || dir="\$HOME/${dir#"$HOME"/}"
  line="export PATH=\"$dir:\$PATH\""
  how="To add it for the shells you start from now on, run:"
  shell=${SHELL:-}
  case ${shell##*/} in
    bash) line="echo ${line@Q} >> ~/.bashrc" ;;
    zsh) line="echo ${line@Q} >> \"\${ZDOTDIR:-\$HOME}/.zshrc\"" ;;
    fish) line="fish_add_path \"$dir\"" ;;
    *) how="To add it, put this line in the file your shell reads as it starts, such as ~/.profile:" ;;
  esac
  echo "$bindir isn't on your PATH, so your shell doesn't look for insulr there. $how"
  echo "  $line"
fi
