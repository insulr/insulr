# Compatibility

What a new release of Insulr can change, and the escape sequences that the terminal understands.

Insulr hasn't reached 1.0. Until it does, any release can change or remove anything on this page, so read the release notes before you upgrade if you have scripts or hooks that use Insulr. From 1.0 on, a breaking change to what's [stable](#stable-from-1-0) comes only with a new major version, such as 2.0.

A newer Insulr reads the files that an older one wrote, before 1.0 too. The other way round doesn't always work (see [Going back to an older Insulr](/reference/configuration#going-back-to-an-older-insulr)).

## Stable from 1.0

- The commands of [`insulr`](/reference/insulr), their arguments, options, and [exit codes](/reference/insulr#exit-codes)
- What a command prints with `--json`, and the lists it prints to a pipe or a file
- The [kinds of events](/reference/events) and their fields
- The keys and values of the [configuration files](/reference/configuration), [layout files](/reference/layout-files), and [connection sources](/reference/connection-sources)
- The `INSULR_*` variables in [Environment variables](/reference/environment), except those below
- The [OSC sequences](#osc-sequences) below

A release can still add to these: columns at the end of a list's lines, fields in JSON and events, and kinds of events. In a script, take a column by its number from the left and a field by its name, and skip what you don't know.

## Experimental

These can change in any release, after 1.0 too. The pages that describe them say so.

- The [`insulr browser`](/reference/insulr#insulr-browser) commands
- [`insulr host`](/reference/insulr#insulr-host), `--host`, `INSULR_HOST`, and connections that keep their shell on the other machine, with `--keep there`
- [`OSC 7501`](#osc-7501). [`insulr agent state`](/reference/insulr#insulr-agent-state) says the same and isn't experimental
- `forward`, `waypipe`, and `sound` in [connections and their sources](/reference/connection-sources#programs-on-the-machine)

## Outside the promise

- What goes over insulrd's socket. Use `insulr` instead
- The wording of errors and of text for people, such as that of `insulr debug info`
- `INSULR_COMPOSITOR_*`, `INSULR_CAPTURE`, `INSULR_COMPLETE`, `INSULR_FIXTURES`, and `INSULR_RELEASE`, which are for building and testing Insulr and for its completions
- The terminal properties `vte.ext.insulr.sized`, `vte.ext.insulr.copied`, and `vte.ext.insulr.alternate`

## OSC sequences

Programs in the built-in terminal can use these. Each starts with `ESC ]` and ends with `ESC \` or a BEL.

| Sequence | What it does |
|---|---|
| `OSC 0`, `OSC 2` | sets the terminal's title |
| `OSC 7` | says which directory the shell is in, as a `file:` URL |
| `OSC 8` | makes the text after it a link |
| `OSC 9 ; TEXT` | sends a [notification](/guide/notifications) |
| `OSC 9 ; 4 ; STATE ; PERCENT` | shows [how far the program is](/panes/terminals), as in ConEmu. ConEmu's others, 1 to 12, do nothing |
| `OSC 10`, `OSC 11` | sets the color of the text or the background, or with `?` asks for it |
| `OSC 52` | [copies text to the clipboard](/panes/terminals). Asking what's there gets no answer |
| `OSC 99` | sends a notification with a title and text, as in Kitty. Icons, buttons, sounds, urgency, and closing are ignored, and [asking what's supported](https://sw.kovidgoyal.net/kitty/desktop-notifications/#querying-for-support) is answered |
| `OSC 133 ; A`, `B`, `C`, `D` | marks where a prompt and a command's output start and end, as [shell integration](/panes/terminals) does |
| `OSC 666 ; vte.ext.insulr.usage=…` | reports a machine's usage, as the script [`insulr script usage-reporter`](/guide/resources) prints does |
| `OSC 777 ; notify ; TITLE ; TEXT` | sends a notification with a title and text |
| `OSC 7501` | [says what an agent or another program is doing](#osc-7501) |

`OSC 9`, `52`, `99`, `777`, and `7501` work only while Keep panes when Insulr closes, on the Terminals page of Preferences, is on, as it is by default.

### OSC 7501

[Experimental](#experimental): this may change or go in any release, and the release notes say when.

A program [reports its state](/automation/agents) with this, over ssh too. It isn't Insulr's own: other terminals read it as well, and its specification is at revision 0.4.

```text
ESC ] 7501 ; state=working : app=NAME : msg=BASE64 ESC \
```

It's written without the spaces, as `key=value` pairs with colons between:

| Key | What it holds |
|---|---|
| `state` | `working`, `blocked`, `done`, `idle`, or `error`, or `clear` to stop reporting |
| `kind` | with `blocked`, what it waits for: `permission`, `question`, or `auth` |
| `app` | the program's name, up to 32 characters, such as `claude-code` |
| `msg` | what it said, in base64, up to 2,048 bytes before that |
| `title` | what it's working on, in base64, up to 192 bytes before that |
| `progress` | how far it is, from 0 to 100 |
| `id` | a sub-agent's id: up to eight parts of letters, digits, and `-_.+`, with slashes between. Its state doesn't show on the pane |

Send `done` when a turn ends, which marks the pane until you look at it, and `idle` when it's stopped halfway, which marks nothing.

The whole report is dropped when it's longer than 4,096 bytes, when a value is longer than the table says, or when a title or message has a line break or another control character. A pair that isn't letters, digits, and `_.,+/=-` is skipped. `ESC ] 7501 ; ? ESC \` asks whether the terminal reads these, and Insulr answers.

A state goes when the shell gets the terminal back, except for `done` and `error`, which stay until you look at the pane. One that the shell itself reports, as from a function, stays until it reports another or `clear`.
