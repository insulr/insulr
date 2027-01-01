# Layout files

A layout file describes tabs and the panes in them, in TOML. Insulr writes one when you [save a layout](/guide/layouts), and you can write your own in `~/.config/insulr/layouts`:

```toml
[[tab]]
name = "dev"

[[tab.pane]]
command = ["npm", "run", "dev"]

[[tab.pane]]
split = "right"
kind = "browser"
url = ":5173"

[[tab.pane]]
split = "down"
of = 1
share = 30
command = ["npm", "test", "--", "--watch"]

[[tab]]
name = "agent"
under = "dev"

[[tab.pane]]
command = ["claude"]
```

This is a dev server on the left with its tests below it, its page on the right, and an agent in a second tab under the first. `insulr layout apply NAME` opens it.

| File in `~/.config/insulr/layouts` | What it is |
|---|---|
| `<name>.toml` | the layout called `<name>`: up to 64 characters, without `/` or a space at either end, and not starting with `.` |
| `workspaces/<name>.toml` | the startup layout of a workspace in the default profile |
| `workspaces/<profile>/<name>.toml` | that of a workspace in another profile |
| `workspaces/@host.toml`, `workspaces/<profile>/@host.toml` | that of a profile's Host view |

A file that Insulr saved starts with `version`. You can leave it out of yours.

## Tabs

A file has one `[[tab]]` or more, each with one `[[tab.pane]]` or more.

| Field | Default | What it is |
|---|---|---|
| `name` | none | the tab's name |
| `color` | none | the tab's color, as for a [pane](#panes) |
| `under` | none | the tab it's under in the tab tree: the name of an earlier tab in the file or of one in the workspace, or an earlier tab's number in the file, from 1 |
| `arrange` | none | how the tab [arranges its panes](/guide/tabs): `scroll`, `main_stack`, `deck`, `grid`, `monocle`, or `manual`. Without it, panes go where each split puts them |
| `main` | Preferences' | with `main_stack` or `deck`, the main pane's side: `left`, `top`, `right`, or `bottom` |
| `main_share` | Preferences' | with those, the main pane's share, from 10 to 90 percent |
| `mains` | `1` | with those, how many panes are main, from 1 to 4 |
| `grid_columns` | Preferences' | with `grid`, how many columns, from 1 to 8 |
| `scroll_columns` | Preferences' | with `scroll`, how many columns fit across, from 1 to 6 |

## Panes

| Field | Default | Which panes | What it is |
|---|---|---|---|
| `kind` | `terminal` | all | `terminal`, `browser`, `viewer`, `editor`, `connection`, or `app` |
| `type` | none | all | one of your own [pane types](/guide/panes), in place of `kind` |
| `name` | none | all | the pane's name |
| `color` | none | all | its header's color: `blue`, `teal`, `green`, `yellow`, `orange`, `red`, `pink`, `purple`, `slate`, or `#rrggbb` |
| `command` | none | `terminal`, `app` | what it runs, as `["npm", "run", "dev"]` or `"npm run dev"`. Without it, a terminal runs a shell, and an application pane shows its launcher |
| `type_in` | none | `terminal` | a command typed into the shell, in place of `command` |
| `directory` | the workspace's | all but `browser` | where it starts. A relative path is from the workspace's directory, or your home directory without one |
| `url` | none | `browser` | the page, such as `:5173` |
| `file` | none | `viewer`, `editor` | the file it opens, from `directory` |
| `connection` | none | `connection`, `app` | the connection it opens, by name, or for `connection` a command. Without it, a connection pane shows its list |
| `split` | none | after the first | the side of an earlier pane it goes on: `right`, `down`, `left`, `up`, or `stack` to go in its stack |
| `of` | the one before | after the first | the pane it splits, by its number in the tab, from 1. For a pane in a stack, it splits the whole stack |
| `share` | `50` | after the first | its part of the space it splits, from 5 to 95 percent |
| `front` | `false` | in a stack | `true` for the pane in front, which is otherwise the first |

A pane with `command` closes when the command ends well. With `type_in`, the shell stays, so <kbd>Ctrl+C</kbd> leaves you at a prompt with the command in its history.

An agent's first prompt goes in its command: `["claude", "Fix the failing test"]`.

### In a tab that arranges its panes

With `main_stack`, `deck`, `grid`, or `monocle`, the panes go in the file's order, the main one first, and need no `split`. `split`, `of`, and `share` do nothing there, except for `split = "stack"`:

```toml
[[tab]]
name = "agents"
arrange = "main_stack"
main = "right"
main_share = 60

[[tab.pane]]
command = ["claude"]

[[tab.pane]]
command = ["cargo", "watch", "-x", "check"]

[[tab.pane]]
```

With `scroll`, `right` and `left` make a new column, and `down` and `up` split one. The `share` of a column is its part of the tab's width, from 5 to 100 percent. The first pane can have a `share` there too.

## What is checked

A file with a mistake opens nothing, and the message says where the mistake is, such as `tab "dev", pane 2: needs split: right, down, left, up, or stack`. These are mistakes:

- an unknown field, or one that the kind of pane doesn't take
- a file without tabs, or a tab without panes
- a value outside its range or its list, or a `color` that isn't one
- a first pane with `split`, `of`, or `front`, or with `share` in a tab that doesn't scroll sideways
- a later pane without `split`, unless its tab arranges its panes
- `share` with `split = "stack"`
- `main`, `main_share`, or `mains` in a tab that isn't `main_stack` or `deck`
- both `kind` and `type`, or both `command` and `type_in`
- an empty `command`
- an `of` that isn't an earlier pane, or an `under` that isn't an earlier tab or one in the workspace
- a `type` that the workspace's profile doesn't have
