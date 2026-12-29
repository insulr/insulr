#!/usr/bin/env python3
"""Checks translations for what a translator can break without noticing.

  scripts/check-translations.py po/insulr.pot po/LANGUAGE.po...

scripts/translations.sh runs it. For each text that's translated and isn't
marked fuzzy, it fails on one that:

- lacks a named part of the text it translates, such as {name}, or has one
  that the text doesn't. A form of a text that counts things can leave {n} out
  when the language uses it for one number alone;
- lacks something that's typed as it is, such as ${title}, $1, %s, --reuse,
  ~/.profile, GH_TOKEN or a command between backquotes, or has another;
- lacks a name that stays in English: Insulr, insulrd and insulr's commands,
  Host, the sidebar's entry, and the programs in NAMES below. An ending that
  the language gives a name can follow it;
- has other markup than the text, or markup that doesn't parse;
- has more line breaks or tabs than the text, or fewer;
- lacks the | that a text has where its start shows alone, or has another;
- doesn't start and end with the same spaces, or lost what the text ends in,
  such as "…", or the full stop, for which any script's own will do.

It doesn't know any other name, nor whether a translation is right. Then it
says how much of each language is translated, out of the texts the
template has. msgfmt --check does the rest: that the file can be read, and has
each form of the language's plurals.
"""

import gettext
import re
import sys
import xml.etree.ElementTree
from collections import Counter

ESCAPES = {"n": "\n", "t": "\t", "r": "\r", '"': '"', "\\": "\\"}
PART = re.compile(r"(?<!\$)\{([^{}]*)\}")
# What's typed or read by a program. Another script can stand right beside it,
# so only the letters of this one count as part of a word. An option of one
# dash is one after a space, a bracket or such a script alone, as other
# languages join words with a dash.
TYPED = re.compile(
    r"\$\{[^{}]*\}|\$[A-Za-z0-9]|%[a-z](?![A-Za-z])|`[^`]*`|\\[a-z]\+?|(?<![A-Za-z0-9]):[0-9]+"
    r"|(?<!-)--[a-z][a-z-]*|(?<![^\s(（，、：⺀-鿿])-[a-z](?![A-Za-z-])|~/(?:[A-Za-z0-9_./-]*[A-Za-z0-9])?"
    r"|(?<![A-Za-z])(?:[A-Z]+_[A-Z_]*[A-Z]|[a-z]*\.(?:toml|sh|env))(?![A-Za-z])"
)
# Names that stay in English. A long one can have an ending of the language's,
# as "Insulrs" has in German. A short one can't, as other words start with it.
NAMES = re.compile(
    r"(?<![A-Za-z])(?:"
    r"insulrd|insulr(?: (?:browser|host|open|pane|terminal)(?: (?:attach|browser|connect|editor|screenshot|viewer))?)?"
    r"|Insulr|AppIndicator|Chromium|Claude Code|Dash to Dock|Docker|Emacs|Firefox|Ghostty|GitHub|GNOME|Google|GStreamer"
    r"|Helix|Kitty|Kubernetes|Markdown|Mermaid|Neovim|Plasma|SIXEL|VSCodium|VS Code|waypipe|Wayland|WebKit|xdg-open"
    r"|(?:Host(?! name| usage)|KDE|Vim|VTE|Zed|bash|docker|fish|git|kate|perl|python3|sh|ssh|tmux|zsh"
    r"|BROWSER|EDITOR|LANG|PATH|VISUAL)(?![A-Za-z])"
    r")"
)
TAG = re.compile(r"</?[A-Za-z][^<>]*>")
# What a text can end in, and what other scripts write for it.
ENDS = {
    "…": "…",
    ".": ".。।۔։።",
    ":": ":：",
    "?": "?？؟",
    "!": "!！",
    ",": ",，、،",
    ";": ";；؛",
}
# The numbers a language's forms are tried with.
NUMBERS = [*range(201), 1_000, 1_000_000, 2_000_000]


class Entry:
    def __init__(self, line):
        self.line = line
        self.flags = set()
        self.fields = {}

    @property
    def key(self):
        return self.fields.get("msgctxt"), self.fields["msgid"]

    @property
    def forms(self):
        """Its translations, by the number of the form, those left empty not."""
        found = {}
        for name, text in self.fields.items():
            if name.startswith("msgstr") and text:
                found[int(name[7:-1] or 0) if "[" in name else 0] = text
        return found


def read(path):
    """The entries of a PO file, its header first."""
    entries = []
    entry = field = None
    with open(path, encoding="utf-8") as file:
        for number, line in enumerate(file, 1):
            line = line.strip()
            if line.startswith("#,"):
                if entry is None or entry.fields:
                    entry, field = Entry(number), None
                    entries.append(entry)
                entry.flags.update(flag.strip() for flag in line[2:].split(","))
            elif line and not line.startswith("#"):
                match = re.fullmatch(r'(?:(msg\w+(?:\[\d+\])?)\s*)?"(.*)"', line)
                if not match:
                    raise ValueError(f"{path}:{number}: this isn't a line of a PO file")
                name, text = match.groups()
                if name in ("msgctxt", "msgid") and (entry is None or name in entry.fields or "msgid" in entry.fields):
                    entry = Entry(number)
                    entries.append(entry)
                field = name or field
                if entry is None or field is None:
                    raise ValueError(f"{path}:{number}: this text belongs to nothing")
                text = re.sub(r"\\(.)", lambda escape: ESCAPES.get(escape[1], escape[0]), text)
                entry.fields[field] = entry.fields.get(field, "") + text
    return [entry for entry in entries if "msgid" in entry.fields]


def numbers_of_forms(header):
    """For each form of the language's plurals, the numbers it's for."""
    match = re.search(r"^Plural-Forms:.*\bplural\s*=([^;]*)", header, re.MULTILINE)
    try:
        form = gettext.c2py(match[1].strip()) if match else lambda n: int(n != 1)
    except ValueError:
        raise ValueError(
            f"the header's Plural-Forms has {match[1].strip()!r} where the rule of the language's plurals goes. "
            "msginit leaves it for a language it doesn't know, such as Chinese, which has "
            "nplurals=1; plural=0;"
        ) from None
    numbers = {}
    for n in NUMBERS:
        numbers.setdefault(form(n), []).append(n)
    return numbers


def named(names):
    return ", ".join(sorted(names))


def ending(text):
    """Which of `ENDS` it ends in."""
    return next((end for end, same in ENDS.items() if text and text[-1] in same), None)


def problems(text, translated, required, allowed):
    """What's wrong with `translated`, which has to have the parts `required`
    and can have those `allowed`."""
    parts = set(PART.findall(translated))
    if parts - allowed:
        yield f"has {named('{%s}' % part for part in parts - allowed)}, which the text doesn't"
    if required - parts:
        yield f"lacks {named('{%s}' % part for part in required - parts)}"
    if re.search(r"[{}]", TYPED.sub("", PART.sub("", translated))):
        yield "has a brace without its other"
    typed, translated_typed = set(TYPED.findall(text)), set(TYPED.findall(translated))
    if translated_typed - typed:
        yield f"has {named(translated_typed - typed)}, which the text doesn't"
    if typed - translated_typed:
        yield f"lacks {named(typed - translated_typed)}, which stays as it is"
    gone = set(NAMES.findall(text)) - set(NAMES.findall(translated))
    if gone:
        yield f"lacks {named(gone)}, which stays in English"
    for character, what in (("\n", "line breaks"), ("\t", "tabs")):
        if text.count(character) != translated.count(character):
            yield f"has more {what} than the text, or fewer"

    tags = Counter(TAG.findall(text))
    if tags:
        if Counter(TAG.findall(translated)) != tags:
            yield f"has other markup than the text's {named(tags)}"
        try:
            xml.etree.ElementTree.fromstring(f"<text>{translated}</text>")
        except xml.etree.ElementTree.ParseError as error:
            yield f"has markup that doesn't parse: {error}"
    elif re.search("[<&]", translated) and not re.search("[<&]", text):
        yield "has a < or an &, which the text doesn't and some places read as markup"

    def around(text):
        return re.match(r"\s*", text)[0], re.search(r"\s*\Z", text)[0]

    if text.count("|") == 1 and not re.fullmatch(r"[^|]*\w[^|]*\|[^|]*\w[^|]*", translated):
        yield "doesn't have one |, with something on each side"
    if around(text) != around(translated):
        yield "doesn't start and end with the spaces the text does"
    end, translated_end = ending(text.rstrip()), ending(translated.rstrip())
    if end != translated_end:
        if translated.rstrip().endswith("...") and "..." not in text:
            yield "ends in three full stops, where … is one character"
        elif end:
            yield f"doesn't end in {end}"
        elif translated_end == "…":
            yield "ends in …, which the text doesn't"


def check(entry, numbers):
    """What's wrong with each form of an entry's translation."""
    one, many = entry.fields["msgid"], entry.fields.get("msgid_plural")
    parts = set(PART.findall(one))
    if many is None:
        for form in entry.forms.values():
            yield from problems(one, form, parts, parts)
        return
    many_parts = set(PART.findall(many))
    for which, form in entry.forms.items():
        used_for = numbers.get(which, [])
        only_one = len(used_for) == 1
        required = parts if used_for == [1] else many_parts
        for problem in problems(many, form, required - {"n"} if only_one else required, parts | many_parts | {"n"}):
            yield f"form {which} {problem}"


def main():
    template, *translations = sys.argv[1:]
    texts = {entry.key for entry in read(template)[1:]}
    failed = False
    for path in translations:
        try:
            header, *entries = read(path)
        except (ValueError, UnicodeDecodeError) as error:
            print(error, file=sys.stderr)
            failed = True
            continue
        try:
            numbers = numbers_of_forms(header.fields.get("msgstr", ""))
        except ValueError as error:
            print(f"{path}:{header.line}: {error}", file=sys.stderr)
            failed = True
            continue
        done = fuzzy = 0
        for entry in entries:
            if not entry.forms:
                continue
            if "fuzzy" in entry.flags:
                fuzzy += 1
                continue
            done += entry.key in texts
            for problem in check(entry, numbers):
                text = entry.fields["msgid"]
                short = text if len(text) <= 60 else f"{text[:59]}…"
                print(f"{path}:{entry.line}: the translation of {short!r} {problem}", file=sys.stderr)
                failed = True
        percent = 100 * done // max(len(texts), 1)
        print(f"{path}: {done} of {len(texts)} texts translated, {percent}%, and {fuzzy} to go over again")
    sys.exit(failed)


if __name__ == "__main__":
    main()
