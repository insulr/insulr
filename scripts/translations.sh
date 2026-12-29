#!/usr/bin/env bash
# Collects what Insulr's windows, desktop entry and AppStream file show into
# po/insulr.pot, the template a translation is made from, and brings each
# translation, po/LANGUAGE.po, up to it: a text that's new is added to it, a
# text that changed is marked fuzzy, and until it's gone over shows in
# English. Run it after changing a text.
#
#   scripts/translations.sh           write the template and the translations
#   scripts/translations.sh --check   compare the template instead, and exit
#                                     with 1 when the one here isn't what
#                                     would be written, or a translation has a
#                                     mistake, such as a named part that isn't
#                                     in the text it translates
#
# Both say how much of each language is translated, and what's wrong in it
# (see scripts/check-translations.py). It needs Python 3, and gettext 0.24 or
# later, whose xgettext reads Rust. CI checks with Arch's.
set -euo pipefail
cd "$(dirname "$0")/.."

check=false
case ${1:-} in
  "") ;;
  --check) check=true ;;
  *) echo "translations: unknown option $1" >&2; exit 2 ;;
esac
if [[ $(xgettext --help 2>/dev/null) != *Rust* ]]; then
  echo "translations: needs the xgettext of gettext 0.24 or later" >&2
  exit 2
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-translations.XXXXXX")
trap 'rm -r "$work"' EXIT

# i18n.rs has the macros themselves, and the storybook isn't for people who
# use Insulr. The app's name is the same in every language.
find crates/insulr-gtk/src -name '*.rs' ! -path '*/storybook/*' ! -name storybook.rs ! -name i18n.rs |
  LC_ALL=C sort > "$work/files"
printf '%s\n' data/dev.insulr.Insulr.desktop data/dev.insulr.Insulr.metainfo.xml >> "$work/files"
# xgettext doesn't look into the braces within a macro, and a closure in
# clone! has them. Written as a function's, clone's are read as any others.
xargs cp --parents --target-directory="$work" < "$work/files"
grep '\.rs$' "$work/files" | (cd "$work" && xargs sed -i 's/\bclone!(/clone(/')
printf 'msgid "Insulr"\nmsgstr ""\n' > "$work/names.po"
# What each headed! gets as its comment.
headed="Translators: Put one | where the short form of this ends, as the text has. What's before it shows alone \
where there's little room. The | never shows."
xgettext --directory="$work" --files-from="$work/files" --exclude-file="$work/names.po" --from-code=UTF-8 \
  --keyword='gettext!' --keyword=gettext_noop --keyword='ngettext!:1,2' --keyword='said!' \
  --keyword=pgettext_noop:1c,2 --keyword="headed!:1,\"$headed\"" \
  --add-comments=Translators: --add-location=file --package-name=Insulr --copyright-holder="Insulr's authors" \
  --msgid-bugs-address=https://github.com/insulr/insulr/issues --output="$work/dated.pot"
# When it was made would make it another file each time, and it says what
# it's encoded in only once a text needs more than ASCII.
sed -e '/^"POT-Creation-Date:/d' -e 's/charset=CHARSET/charset=UTF-8/' "$work/dated.pot" > "$work/insulr.pot"

shopt -s nullglob
translations=(po/*.po)
status=0
if ! $check; then
  mkdir -p po
  cp "$work/insulr.pot" po/insulr.pot
  for po in "${translations[@]}"; do
    msgmerge --quiet --update --backup=none "$po" po/insulr.pot
  done
elif ! diff -u po/insulr.pot "$work/insulr.pot"; then
  echo "translations: po/insulr.pot isn't what the texts are now. scripts/translations.sh writes it" >&2
  status=1
fi
for po in "${translations[@]}"; do
  msgfmt --check --output-file=/dev/null "$po" || status=1
done
if ((${#translations[@]})); then
  scripts/check-translations.py po/insulr.pot "${translations[@]}" || status=1
fi
exit $status
