# Translations

Insulr shows its windows in your desktop's language when there's a translation into it, and in English otherwise. The translations that come with Insulr were made by a machine. A translation is one file, `po/LANGUAGE.po`, and nothing else lists the languages.

These are translated: what the app's windows show and tell a screen reader, its notifications and its tray icon's menu, the entry in the desktop's app grid, and what software centers show. What `insulr` prints, its help and manual pages, the logs, and what insulrd says are in English for everyone, since scripts and agents read them. An error from one of those shows in English inside a translated sentence. What you type, such as a command or a setting's name in `gui.toml`, is the same in every language.

## Correcting one

When a translation is wrong or reads badly, say so in the [issue tracker](https://github.com/insulr/insulr/issues), with:

- the language
- the text as Insulr shows it, and where. The file has it as a `msgstr`, under the English as its `msgid`
- what it should say

To see a correction in its place first, change it in `po/LANGUAGE.po` and [try it](#trying-one).

## Adding one

[gettext](https://www.gnu.org/software/gettext/) makes the file from the template, `po/insulr.pot`, which has every text. The language is named as a locale is, such as `de` or `pt_BR`:

```sh
msginit --input=po/insulr.pot --output-file=po/de.po --locale=de
```

It leaves `nplurals=INTEGER; plural=EXPRESSION;` in the header for a language whose plurals it doesn't know. Chinese is one, and has one form for any number, so in `zh_CN.po` make that `nplurals=1; plural=0;`.

Then give each text its translation, in a text editor or in one for these files, such as Poedit. In the file:

- A name in braces, such as `{name}`, is replaced by a name, a number, or the like. It can go anywhere in the translation, and its own name stays as it is.
- A text that counts things has a form for each that the language has, and `{n}` is the number. A form for one number alone, as "One pane" is, can leave `{n}` out. In French and Portuguese the first form is for 0 as well as 1, so it keeps `{n}`.
- `msgctxt` says what a short text is about, where the same word can need another translation elsewhere. "Close" with `an action` is on a button or in a menu, and `a heading` is over a group of settings.
- A line that starts with `#. Translators:` explains the text under it.
- What's typed stays as it is, such as `${title}`, `$1`, `%s`, and a command or a file's name. The comment says which part that is, where it isn't plain.
- Markup, as in `<code>gh</code>`, stays round the same words.
- A text that ends in "…" or in a full stop does so in the translation too, with the full stop your language has. "…" is one character, and means that something more is asked before anything happens.
- A `|` ends the start of a text that's shown alone where there's little room, as in "Quit|: close every window". Put one in the translation where its own start ends. The `|` never shows.
- A text left empty shows in English.

Each text stands alone in the file, in the order of the source's files. `git grep` for a few of its words shows where the app has it, with the texts round it.

GLib and GTK have translations of their own, for the names of keys and the menu of a text entry, say. Those show in your language whatever Insulr has, so they aren't in the file. Where a text of Insulr's names a key, such as Escape, give it the name GTK shows for it in your language.

## How it should read

The English is plain and short. It says what something does in a few words, and speaks to the reader as "you" without being chatty. Keep to that: use the everyday word, the form of address that the desktop's own settings use, and no more words than the English has where the language allows it. Most texts are in a button, a menu, a header, or a tooltip, where a longer one is cut off or makes the window wider.

A few names stay in English:

- Insulr, insulrd, and the names of other programs
- Host, the entry in the sidebar for this computer
- commands and their options, environment variables, files, and the names and values of settings as files have them

### What the parts stand for

Most say it by their name. These come up often:

| Part | Stands for |
|---|---|
| `{n}` | a number of things, or a pane's number |
| `{name}` | the name someone gave a thing, or that of a program |
| `{pane}` | a pane by its title, or a kind of pane as another text has it, such as "a terminal" |
| `{keys}`, `{key}` | keys, such as Ctrl+Shift+T, in your language already |
| `{error}`, `{why}` | what the system, a program, or insulrd said, often in English |
| `{machine}`, `{host}` | another computer, by its name |
| `{program}`, `{command}` | a program's name, and a whole command line |
| `{path}`, `{file}`, `{directory}` | where something is on disk |
| `{time}`, `{age}` | how long something took or has waited, such as "5 min" or "5m", or a time of day, as a comment says |

A kind of pane has a text for each way it's used: "a terminal", "another terminal", "the terminal", and "this terminal". The context of each is one of the texts it goes in, such as `Split left with {pane}`, so give it the form that fits there. A pane type's name can go in the same place, and never changes its form. Where the words round it would ask for one, put a colon before it: "Split left: {pane}".

### Insulr's own words

These name the parts of Insulr. Pick one word for each and use it everywhere, since the docs, the menus, and the messages all refer to each other by them. Where your language's terminals, browsers, or desktop have a word already, take that one.

| Word | What it means |
|---|---|
| workspace | a project's own set of tabs, with its directory and environment, listed in the sidebar on the left. It has nothing to do with the desktop's workspaces |
| profile | workspaces and preferences kept apart from the others, such as one set for work and one for home. A browser profile, which keeps sign-ins and history, is another thing |
| pane | one terminal, browser, application, viewer, editor, or connection in a tab, with a header |
| tab | what holds one pane or several that show together, as in a browser |
| child tab | a tab indented under another in the list of tabs, which is its parent. A sibling tab is under the same parent |
| split | to divide a pane's place in two, with a new pane in one half |
| stack | several panes in one place, one in front and the others behind it. Also a verb: to put a pane there |
| arrangement | the way a tab places its panes: Scroll Sideways, Main and Stack, Main and Deck, Grid, Monocle, or Manual. To arrange is to pick one |
| strip | the row of columns that a tab's panes stand in when it scrolls sideways, wider than the window |
| layout | tabs and panes written down in a file, to open again in a workspace |
| peek | a pane over the window, in no tab, for a program used for a moment. It hides and comes back |
| preview | a look at a pane that's somewhere else, over the window, without going there |
| queue | the panes that wait for someone, those that need an answer first |
| history | the notifications said before |
| expo | every tab of the window's workspaces drawn small at once, to pick a pane from |
| cheatsheet | the card that shows which keys go where, while they're held |
| prefix | a key that's pressed before another, as in tmux |
| connection | a terminal somewhere else, over ssh or in a container, and the command that opens it |
| source | a command that lists connections to pick from |
| pane type | a kind of pane that someone made, such as one that runs lazygit |
| trigger | what acts on a line that a terminal prints, by a pattern |
| chip | a small label in a pane's header, such as SYNC |
| agent | a program that writes code by itself in a terminal, such as Claude Code. It needs you, is working, is done, or has failed |
| to archive | to take a workspace out of the sidebar while its terminals keep running |

## Trying one

`make translations` makes the files the app reads, in `target/generated/locale`, where a build in the repository finds them. `LANGUAGE` names the language to show, whatever the desktop's:

```sh
make translations
LANGUAGE=de cargo run --bin insulr-app
```

It does nothing when the locale is `C` or `C.UTF-8`. With [the storybook](/development/#the-storybook), `LANGUAGE=de cargo run --bin insulr-app -- --storybook` shows each widget by itself.

An installed Insulr looks in `../share/locale` from the directory `insulr-app` is in, then in `locale` in each of the desktop's data directories, such as `~/.local/share` and `/usr/share`. It takes the first of your languages that one of them has a file for, `LANGUAGE/LC_MESSAGES/insulr.mo`. `make translations` makes one for English too once there's a translation, so that someone whose languages are English and then German gets English.

## Checking one

```sh
scripts/translations.sh --check
scripts/check-translated.sh --language de --shots /tmp/shots
```

The first says how much of each language is translated, and fails when a translation has one of these mistakes, with the line it's on:

- a name in braces that's missing, changed, or added, in any of the forms of a text that counts
- something typed that was changed: `${title}`, `$1`, `%s`, what's between backquotes, an option such as `--reuse` or `-e`, a path from `~/`, a port such as `:5173`, a variable with an underscore in its name, and a file that ends in `.toml`, `.sh`, or `.env`
- a name that has to stay and is gone: Insulr, insulrd, a command of `insulr`, Host, and the other programs and variables listed in `scripts/check-translations.py`
- other markup, more or fewer line breaks or tabs, or no `|` where the text has one
- a space at the start or the end that was lost, or an ending such as "…"
- a file or a header that can't be read

It knows nothing else, such as a program that isn't in its list, a key, or a translation that says something else than the text. When a translation that names a part wrongly is installed anyway, the app shows that text in English.

The second has the storybook show every widget in the language. It names each translation that's cut off, and `--shots` saves a picture of each widget, which shows what else a longer text does. Some are meant to be cut off, such as the hint in a narrow entry. It needs what the check in [the made-up language](#the-made-up-language) does.

## Marking a text

A text the app shows is marked in the source where it's written, by the call that looks it up. The start of `crates/insulr-gtk/src/i18n.rs` has them all:

```rust
gettext("Close the pane")
gettext!("Close {name}", name = title)
ngettext!("{n} pane", "{n} panes", count)
pgettext("an action", "Close")
```

- A sentence is one text with named parts, and isn't put together from pieces, as its words go in another order elsewhere. Whole sentences go one after another with `sentences`, and names in a list with `list`, since not every language has a space or a comma there.
- A number of things goes through `ngettext!`, even where the English is the same for one and for many.
- A figure with decimals is written by `decimal`, a share by `percent`, and a large number by `thousands`, which have the marks of the language.
- A text in a `const` or a `static` is a `gettext_noop("…")`, which is looked up as it's shown, by `get`. `said!("…")` keeps the English beside the translation, for what a window shows and `insulr` prints too.
- A text that says what something does in short and then more, for places with room for the short part alone, is a `headed!("Quit|: close every window")`.
- A short text gets what it's about with `pgettext`, or a comment that starts with `Translators:`. The comment goes on the line right before the text itself, inside the call when the text has a line of its own. Anywhere else it doesn't reach the template.
- A name that's the same in every language is a `Text::Same("Kitty")`, or has a comment before its line that starts with `Not translated:` and says why.

`scripts/check-marked.py` fails on a text that's written where a widget, a dialog, a menu, a notification, or a screen reader gets it, without one of these, and on a marked one that isn't in the template. It knows the calls listed at its start. It doesn't see a text that gets there through a variable or a function, which the check in the made-up language finds where a story shows it.

## When a text changes

`scripts/translations.sh`, without `--check`, writes the template again from the source, and brings each translation up to it. A new text is added with no translation. One that changed a little keeps its translation, marked `fuzzy`, and shows in English until someone has gone over it and removed the mark. CI fails while the template isn't what the source has now, so run the script after changing a text the app shows. It needs Python 3, and gettext 0.24 or later, the first that reads Rust, which Debian 13 and Ubuntu 26.04 don't have. Building Insulr with its translations takes any version.

## The made-up language

`scripts/check-translated.sh` translates the template into a made-up language, with an accent on every letter, brackets round each text, and a third added to its length. It then has the storybook check every story in it. A story fails when it shows a text that isn't in the made-up language, or gives a screen reader a name or a description that isn't, unless the text is the story's own data, such as a tab's name. So a text no one marked for translation shows up. It names each translation that's cut off as well. It doesn't read what a screen reader is told as something happens, by `a11y::say`.

```sh
scripts/check-translated.sh cheatsheet --shots /tmp/shots
```

A story's id, or the start of one, checks those stories alone. `--shots` saves a picture of each, which shows what longer texts do to a widget. The script needs a display, `localedef`, which comes with the C library, and Python 3.

`scripts/check-translated.sh --commands` runs the app itself in the made-up language, in a sandbox, and gives it commands. It fails when `insulr` prints a text in that language, since what it prints is in English for everyone. A pane's or a tab's title, which a command prints and a window shows, is a `Said` in the source, which has both.

GTK lays its widgets out from right to left when the locale's language is written that way, whether or not there's a translation. `GTK_DEBUG=invert-text-dir` does it in any locale.
