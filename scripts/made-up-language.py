#!/usr/bin/env python3
"""Translates po/insulr.pot into a made-up language, on standard output.

Each letter of a text has an accent, and the text is in brackets and about a
third longer: "Close {name}" is "⟦Ĉļöšé {name} ~~~⟧". It can still be read,
and in a window shown in it, a text that isn't marked for translation has
plain letters, a text joined from pieces has several brackets, and one
without its last bracket is cut off. scripts/check-translated.sh uses it.

Its code is en_XA, which is what Android calls the same thing.
"""

import re
import sys

ACCENTED = str.maketrans(
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",
    "áƀçðéƒĝĥîĵķļɱñöþǫŕšţûṽŵẋýžÅƁÇÐÉƑĜĤÎĴĶĻṀÑÖÞǪŔŠŢÛṼŴẊÝŽ",
)
# What stays as it is: an escape, a named part, and markup and its entities.
KEPT = re.compile(r"(\\.|\{[^{}]*\}|<[^<>]*>|&\w+;)")

HEADER = r'''msgid ""
msgstr ""
"Project-Id-Version: Insulr\n"
"PO-Revision-Date: 2026-01-01 00:00+0000\n"
"Last-Translator: scripts/made-up-language.py\n"
"Language-Team: none\n"
"Language: en_XA\n"
"MIME-Version: 1.0\n"
"Content-Type: text/plain; charset=UTF-8\n"
"Content-Transfer-Encoding: 8bit\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"
'''


def made_up(text):
    """`text`, as a PO file has it between its quotes, in the language."""
    # What only puts parts together, such as "{first}, {next}", has no words.
    if not re.search("[A-Za-z]", KEPT.sub("", text)):
        return text
    # A list's semicolon and a last line's end stay last.
    text, end = re.fullmatch(r"(.*?)((?:\\n|;)*)", text, re.DOTALL).groups()
    parts = KEPT.split(text)
    longer = " ".join(["~~~"] * -(-len("".join(parts[::2])) // 12))
    parts[::2] = [part.translate(ACCENTED) for part in parts[::2]]
    return f"⟦{''.join(parts)} {longer}⟧{end}"


def main():
    with open(sys.argv[1], encoding="utf-8") as template:
        entries = template.read().split("\n\n")
    print(HEADER)
    # The first is the template's own header.
    for entry in entries[1:]:
        texts = {}
        field = None
        for line in entry.splitlines():
            if line.startswith("#,"):
                print(line)
            elif not line.startswith("#"):
                name, quoted = re.fullmatch(r'(\S+ )?"(.*)"', line).groups()
                field = name or field
                texts[field] = texts.get(field, "") + quoted
        for field in ("msgctxt ", "msgid ", "msgid_plural "):
            if field in texts:
                print(f'{field}"{texts[field]}"')
        if "msgid_plural " in texts:
            print(f'msgstr[0] "{made_up(texts["msgid "])}"')
            print(f'msgstr[1] "{made_up(texts["msgid_plural "])}"')
        else:
            print(f'msgstr "{made_up(texts["msgid "])}"')
        print()


main()
