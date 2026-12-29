#!/usr/bin/env bash
# Checks that what Insulr shows can be translated, and what a translation
# does to its widgets, with the storybook's check.
#
#   scripts/check-translated.sh [STORY] [--shots DIR]
#   scripts/check-translated.sh --language LANGUAGE [STORY] [--shots DIR]
#   scripts/check-translated.sh --commands
#
# The first translates po/insulr.pot into a made-up language (see
# scripts/made-up-language.py), builds that as `make` builds every
# translation, and fails each story that shows a text that isn't in it and
# isn't the story's data, or gives a screen reader one. The second shows the
# stories in the language of po/LANGUAGE.po. Both name each translation that
# shows only in part. The third runs the app in the made-up language, and
# fails when a command of `insulr` prints a text in it (see
# scripts/check-commands.py).
#
# What follows goes to `insulr-app --storybook --check`: a story's id, or the
# start of some, and --shots, which saves pictures that show what longer
# texts do to a widget. It needs a display, msgfmt, localedef and Python 3.
set -euo pipefail
cd "$(dirname "$0")/.."

target=${CARGO_TARGET_DIR:-target}
work=$target/check-translated
mkdir -p "$work/locales"
language=
commands=
if [[ ${1:-} == --commands ]]; then
  commands=1
  shift
fi
if [[ ${1:-} == --language ]]; then
  language=${2:?"names a file in po/, such as de"}
  shift 2
  if [[ ! -f po/$language.po ]]; then
    echo "check-translated: there's no po/$language.po" >&2
    exit 2
  fi
  make --silent translations
else
  mkdir -p "$work/po"
  scripts/made-up-language.py po/insulr.pot > "$work/po/en_XA.po"
  msgfmt --check --output-file=/dev/null "$work/po/en_XA.po"
  make --silent translations PODIR="$work/po" GENERATED="$work/generated"
fi
# gettext translates nothing in the locale C, which may be all there is. In
# this one LANGUAGE says which language it shows. CI's cache of target keeps
# the directory and drops its files.
[[ -f $work/locales/en_XA.UTF-8/LC_CTYPE ]] || localedef -i en_US -f UTF-8 "$work/locales/en_XA.UTF-8"
LOCPATH=$(realpath "$work/locales")
XDG_DATA_DIRS=$(realpath "$work/generated"):${XDG_DATA_DIRS:-/usr/local/share:/usr/share}
export LOCPATH XDG_DATA_DIRS LANGUAGE=$language
export LC_ALL=en_XA.UTF-8
# As GTK's own tests have it: GTK keeps the names and descriptions a screen
# reader would be given, which it doesn't with accessibility off, so they're
# checked too. It needs no accessibility bus, and one that's there, with a
# screen reader on it, hears nothing of the stories.
export GTK_A11Y=test
if [[ -n $commands ]]; then
  exec scripts/check-commands.py
fi
cargo build --quiet --locked -p insulr-gtk
exec "$target/debug/insulr-app" --storybook --check --translated "$@"
