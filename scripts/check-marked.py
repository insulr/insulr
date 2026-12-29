#!/usr/bin/env python3
"""Checks that the texts Insulr's windows show are marked for translation.

  scripts/check-marked.py

It fails on a text that's written in the source where a widget, a dialog, a
notice or a screen reader gets it, such as .label("Close"), without gettext or
another of the calls i18n.rs has. SHOWS below lists the calls it knows. One
that's the same in every language is a Text::Same("Kitty"), or has a comment
on the line before it that starts with "Not translated:" and says why. It fails as well on a marked text that isn't
in po/insulr.pot, since xgettext doesn't look into every macro, and on a
gettext of something other than a text.

It reads the source without parsing it, so a text that gets to a widget
through a variable or a function of its own isn't seen.
scripts/check-translated.sh finds those, where a story shows them.
"""

import bisect
import os
import pathlib
import re
import sys

SOURCE = pathlib.Path("crates/insulr-gtk/src")
TEMPLATE = pathlib.Path("po/insulr.pot")
# What shows a text it's given, and which of its arguments that is: all of
# them where it's None.
SHOWS = [
    (
        re.compile(
            r"(?:\.(?:set_)?(?:label|title|subtitle|text|markup|tooltip_text|tooltip_markup|placeholder_text|heading|body"
            r"|description|dropdown_tooltip|button_label|accept_label|initial_name)|\b(?:with_label|toast)|\bset_name\(\s*Some"
            r"|\badd_responses|\b(?:Label|AlertDialog|Toast|WindowTitle|StringList|ColumnViewColumn|Notification)::new"
            r"|\bDropDown::from_strings|\bProperty::(?:Label|Description|RoleDescription|Placeholder|ValueText))\("
        ),
        None,
    ),
    (re.compile(r"\.append(?:_section|_submenu)?\((?=\s*Some\()|\.add_button\(|\bMenuItem::\w+\("), 0),
    (re.compile(r"\b(?:a11y::(?:name|describe|say)|add_response|set_response_label)\("), 1),
    (re.compile(r'\b(?:set_)?property\((?=\s*"(?:label|title|subtitle|description|tooltip-(?:text|markup)|placeholder-text)")'), 1),
]
MARKS = re.compile(r"\b(?:p?gettext(?:!|_noop)?|ngettext!|said!|headed!|Text::Same)\(")
# The names that stay as they are.
SAME = re.compile(r"\b(?:Host|Insulr|insulrd?)\b")
STRING = re.compile(r'"((?:[^"\\]|\\.)*)"', re.DOTALL)
# A comment, a raw string or a character, whose quotes start no string, or a
# string.
QUOTED = re.compile(r'//[^\n]*|\bb?r(#*)".*?"\1|b?\'(?:\\[^\']+|[^\\\'\n])\'|(?P<string>%s)' % STRING.pattern, re.DOTALL)
# An action by its name, such as win.new-tab.
ACTION = re.compile(r"[a-z]+\.[a-z0-9{}_-]+")


class File:
    """A source file, up to its tests, with where each string in it is."""

    def __init__(self, path):
        self.path = path
        self.text = re.split(r"#\[cfg\(test\)\]\s*(?:pub )?mod tests\b", path.read_text(encoding="utf-8"))[0]
        self.lines = self.text.split("\n")
        self.strings = []
        # The code alone: what's in strings and comments left out, so that
        # its brackets match.
        code = []
        at = 0
        for found in QUOTED.finditer(self.text):
            code.append(self.text[at : found.start()])
            blank = re.sub(r"[^\n]", " ", found[0])
            if found["string"]:
                self.strings.append((found.start(), found.end(), unescaped(found[0][1:-1])))
                blank = f'"{blank[1:-1]}"'
            code.append(blank)
            at = found.end()
        code.append(self.text[at:])
        self.code = "".join(code)
        self.starts = [start for start, _, _ in self.strings]

    def line(self, at):
        return self.text.count("\n", 0, at) + 1

    def end(self, start):
        """Where the bracket that's open at `start` closes."""
        depth = 1
        for i in range(start, len(self.code)):
            depth += (self.code[i] in "([{") - (self.code[i] in ")]}")
            if depth == 0:
                return i
        return len(self.code)

    def opened(self, at):
        """What follows the bracket that `at` is in."""
        depth = 0
        for i in range(at - 1, -1, -1):
            depth += (self.code[i] in ")]}") - (self.code[i] in "([{")
            if depth < 0:
                return i + 1
        return 0

    def argument(self, start, which):
        """Where argument `which` of the call that's open at `start` is, or
        all of them when it's None."""
        end = self.end(start)
        if which is None:
            return start, end
        depth = 0
        for i in range(start, end):
            depth += (self.code[i] in "([{") - (self.code[i] in ")]}")
            if depth == 0 and self.code[i] == ",":
                if which == 0:
                    return start, i
                which -= 1
                start = i + 1
        return (start, end) if which == 0 else (end, end)

    def within(self, start, end):
        """The strings from `start` to `end`."""
        return self.strings[bisect.bisect_left(self.starts, start) : bisect.bisect_left(self.starts, end)]

    def exempt(self, at):
        """Whether the comment before the line at `at` says so."""
        line = self.line(at) - 2
        while line >= 0 and self.lines[line].lstrip().startswith("//"):
            if re.search(r"// Not translated: *\w", self.lines[line]):
                return True
            line -= 1
        return False

    def says(self, at, end, text):
        """Whether a string where a text is shown is one, and not a key, a
        name for the code or what a call in between looks up."""
        words = SAME.sub("", re.sub(r"\{[^{}]*\}|</?[a-z][^<>]*>", "", text))
        if not re.search(r"[A-Za-z]{2}", words) or ACTION.fullmatch(text):
            return False
        if re.match(r"\s*(?:=>|\|[^|]|\))?\s*(?:=>|\|[^|])", self.code[end:]):
            return False
        before = self.code[:at].rstrip().rstrip("&").rstrip()
        # The first of a pair names it for the code, as a response's id does.
        if re.search(r"[\[,]\s*\($", before):
            return False
        # A shortcut, whose keys go after a tooltip.
        if before.endswith(",") and re.search(r"\bhinted\($", self.code[: self.opened(at)]):
            return False
        call = re.search(r"([\w:.]+!?)\($", before)
        if call and call[1] not in ("Some", "format!", "String::from"):
            return any(shows.search(call[0]) for shows, _ in SHOWS)
        return not re.search(r"(?:==|!=|\bconcat!\()$", before)


def unescaped(text):
    """A string's text, from between its quotes in the source."""
    text = re.sub(r"\\\n\s*", "", text)
    plain = {"n": "\n", "t": "\t", "0": "\0"}
    return re.sub(
        r"\\(?:u\{([0-9a-fA-F]+)\}|(.))",
        lambda escape: chr(int(escape[1], 16)) if escape[1] else plain.get(escape[2], escape[2]),
        text,
    )


def in_template():
    """The contexts and texts of the template."""
    texts = set()
    for entry in TEMPLATE.read_text(encoding="utf-8").split("\n\n"):
        fields = {}
        for name, quoted in re.findall(r'^(msg\w+(?:\[\d\])?)((?:\s*"(?:[^"\\]|\\.)*"\n?)+)', entry, re.MULTILINE):
            fields[name] = "".join(unescaped(part) for part in STRING.findall(quoted))
        for name in ("msgid", "msgid_plural"):
            if name in fields:
                texts.add((fields.get("msgctxt"), fields[name]))
    return texts


def check(file, texts):
    marked = []
    for mark in MARKS.finditer(file.code):
        if re.search(r"(?:fn|macro_rules!)\s*$", file.code[: mark.start()]):
            continue
        end = file.end(mark.end())
        marked.append((mark.start(), end))
        if "Same" in mark[0]:
            continue
        strings = file.within(mark.end(), end)
        if not strings or file.code[mark.end() : strings[0][0]].strip():
            yield mark.start(), "is given something other than a text, which nobody can translate"
            continue
        wanted = [strings[0][2]]
        context = None
        if mark[0].startswith("pgettext"):
            context, wanted = strings[0][2], [strings[1][2]]
        elif mark[0].startswith("ngettext"):
            wanted.append(strings[1][2])
        for text in wanted:
            if text and (context, text) not in texts:
                yield mark.start(), f"{text!r} isn't in {TEMPLATE}: run scripts/translations.sh, or take it out of the macro"
    shown = set()
    for shows, which in SHOWS:
        # A property's name is in a string, which the code alone lacks.
        for call in shows.finditer(file.text if '"' in shows.pattern else file.code):
            shown.update(file.within(*file.argument(call.end(), which)))
    for start, end, text in shown:
        if any(a <= start < b for a, b in marked):
            continue
        if file.says(start, end, text) and not file.exempt(start):
            yield start, f"{text!r} is shown and isn't marked for translation"


def main():
    os.chdir(pathlib.Path(__file__).resolve().parent.parent)
    texts = in_template()
    failed = False
    for path in sorted(SOURCE.rglob("*.rs")):
        # The storybook isn't for people who use Insulr, i18n.rs has the
        # calls themselves, and closed.rs is a test.
        if "storybook" in str(path) or path.name in ("i18n.rs", "closed.rs"):
            continue
        file = File(path)
        for at, problem in sorted(check(file, texts)):
            print(f"{path}:{file.line(at)}: {problem}", file=sys.stderr)
            failed = True
    sys.exit(failed)


if __name__ == "__main__":
    main()
