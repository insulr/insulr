# insulr

`insulr` alone opens Insulr, or brings its window forward. With a command it acts on what Insulr shows and keeps, and there's a command for everything the window's menus, dialogs, and shortcuts do. [Scripting](/automation/scripting) shows them in use.

`insulr --help` lists the commands, and `insulr pane close --help`, `insulr help pane close`, or `man insulr-pane-close` describes one. `insulr --version`, or `-V`, prints the version of `insulr` and of the insulrd running, and any error insulrd has carried on from. <kbd>Tab</kbd> completes commands, options, and the names of panes, workspaces, profiles, layouts, and actions in bash, zsh, and fish.

## What the commands take

A noun alone does what its `list` command does and takes the same options, so `insulr pane --json` is `insulr pane list --json`. `insulr browser`, `agent`, `daemon`, `script`, `debug`, and `layout startup` have no list, and need a command.

| Written as | What it is |
|---|---|
| `PANE` | a pane's number, or the id of its terminal, as [`insulr pane list`](#insulr-pane-list) prints them |
| `WORKSPACE` | a workspace's name, or its key, such as `work/app1`, when several profiles have one of that name |
| `PROFILE` | a profile's id or its name |
| `DURATION` | seconds, as `90` or `2.5`, or numbers with `ms`, `s`, `m`, or `h`, as `500ms`, `10m`, or `1h30m` |
| `COLOR` | `blue`, `teal`, `green`, `yellow`, `orange`, `red`, `pink`, `purple`, `slate`, or `#rrggbb` |
| `BOOT:SEQ` | an [event](/reference/events), by its `boot` and `seq`, as `--cursor` prints it |

A long option takes its value after a space or `=`. `--reuse=PANE` and `--xdg-open=PROGRAM` take theirs after `=` only. These go with many commands, and aren't explained again below:

| Option | What it does |
|---|---|
| `--pane PANE` | acts on that pane. Without it, a command acts on the pane it's run in |
| `--json` | prints JSON, for scripts |
| `-y`, `--yes` | answers yes to what Insulr would ask, even when that ends what's running |
| `--timeout DURATION` | how long to wait. `insulr terminal wait` and `insulr event wait` have no limit without it |
| `--host NAME` | asks [another machine's insulrd](#on-another-machine) |
| `-h`, `--help` | prints the command's help |

### Where a command acts

Run in a pane, a command acts on that pane, in its workspace. Run anywhere else, it acts on the active pane of the window used last. `insulr terminal read`, `send`, `wait`, `log`, and `kill`, and `insulr agent state`, act on a terminal insulrd keeps, so outside Insulr's terminals they need `--pane`. `insulr terminal wait` always does.

A command run in one of Insulr's terminals reads and types only in [terminals of the same workspace](/automation/scripting#which-terminals-a-command-reaches).

### What a list prints

| Printed to | Lists | JSON |
|---|---|---|
| a pipe or a file | a line for each row, with tabs between its fields | on one line |
| a terminal | columns lined up under headings | indented, and colored unless `NO_COLOR` is set |

A field with nothing to say is `-` in `pane list`, `tab list`, `window list`, and `queue list`. A later release can [add columns](/reference/compatibility) at the end of a line.

### With no window open

| Works with no window open | Needs Insulr open |
|---|---|
| `pane list`, `tab list`, `window list`, which list what shows when Insulr opens again | the rest of `pane`, `tab`, and `window`, but for `window toggle`, which opens a window |
| `terminal`, except `paste` | `terminal paste` |
| `workspace`, except `show`, `archive`, and `unarchive` | `workspace show`, `archive`, `unarchive` |
| `profile`, except `show` | `profile show` |
| `layout list` | the rest of `layout` |
| `env`, `connection`, `event`, `app`, `agent`, `host`, `daemon`, `script`, `debug` | `browser`, `queue`, `notification`, `action`, `preferences` |

`insulr open` opens Insulr when it isn't open. Those that need Insulr open work over ssh to its computer too. One that names a file or directory works only where Insulr sees the same one: on its computer, or in a container that shares the directory.

### On another machine

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

`--host NAME`, or `INSULR_HOST=NAME` in the environment, sends a command to the insulrd of another machine, through the link [`insulr host connect`](#insulr-host-connect) made:

```sh
insulr terminal list --host devbox
insulr terminal attach work --host devbox
INSULR_HOST=devbox insulr workspace list
```

`insulr daemon`, `connection`, `layout list`, and `workspace shell` refuse it, and `host`, `script`, `agent guide`, and `help` are about this machine always. While the link is down a command fails, except `insulr terminal attach`, which makes the link.

## Exit codes

| Code | Meaning | From |
|---|---|---|
| 0 | it worked, or what was waited for happened | every command |
| 1 | an error, printed on standard error after `insulr:`, or the answer was no | every command |
| 2 | a mistake in how the command is written | every command |
| 3 | the terminal isn't there, or has ended | `terminal read`, `terminal send`, `terminal wait`, `event wait --pane` |
| 4 | the agent there needs you | `terminal send --when-idle`, `terminal wait --state` |
| 5 | no agent runs there: its shell is at its prompt | `terminal send --when-idle` |
| 6 | the text was sent, and the agent didn't say it was working on it | `terminal send --when-idle` |
| 7 | nobody has [answered the question](#when-insulr-asks-a-person) Insulr or a program asks yet | `action run`, `pane close`, `pane request-access`, `daemon restart` |
| 8 | no shell is at its prompt there: an agent runs, or the shell doesn't mark its prompt | `terminal send --wait`, `terminal wait --prompt` |
| 9 | the command ended, and the shell didn't say its exit status | `terminal send --wait` |
| 124 | the time ran out | `terminal send`, `terminal wait`, `event wait` |
| 124 | Insulr didn't answer: within 30 seconds, or 5 for the terminal of a pane's number | every command that asks Insulr |
| 127 | the program couldn't be run | `open app --here` |
| 255 | the link to the host was lost or couldn't be made | `terminal attach --host` |

These exit as the program they waited for did, or with 128 and the number of the signal that stopped it: `open terminal --wait`, `open app --here`, `terminal attach`, `terminal read --follow`, `terminal send --wait`, and `terminal wait --exit`. `agent state` exits with 0 except for a mistake in how it's written.

### When Insulr asks a person

A command that opens a dialog, such as closing a pane that runs something, waits 20 seconds for the answer, or as long as `--timeout` says. It exits with 0 for yes, 1 for no or a closed dialog, and 7 when there's no answer yet. The dialog then stays up, and its text is printed on standard error.

It waits in the same way for a program in an [application pane](/panes/applications#closing), which may ask whether to save before it closes. With 7, the pane is still open. With 1, the program has closed, and its tab or window stays open, as something else was opened or used there meanwhile.

## `insulr open`

```sh
insulr open KIND [ARG] [OPTIONS]
```

Opens a pane, and Insulr when it isn't open. `open terminal` prints the terminal's id, which needs [Keep panes when Insulr closes](/panes/terminals) on, and the others print the pane's number.

| `KIND` | What opens |
|---|---|
| [`terminal`](#insulr-open-terminal) | a terminal, running a shell or a command |
| [`local`](#insulr-open-local) | a terminal on this computer, whatever the workspace's terminals connect to |
| [`browser`](#insulr-open-browser) | a browser pane |
| [`viewer`](#insulr-open-viewer) | a viewer, on a file or a directory |
| [`editor`](#insulr-open-editor) | an editor pane |
| [`app`](#insulr-open-app) | an application pane, running a program or on its launcher |
| [`connection`](#insulr-open-connection) | a connection pane, connected or on its list |
| [`type`](#insulr-open-type) | one of the profile's own [pane types](/guide/panes) |

One of these says where, for every kind. Without one, the pane opens to the right of the pane the command is run in.

| Where | What it does |
|---|---|
| `--split SIDE` | on that side of the pane: `right`, `down`, `left`, `up`, or `auto` for its longer side. In a tab that [scrolls sideways](/guide/tabs#tabs-that-scroll-sideways), `right` and `left` make a column beside the pane's, which may be out of sight or push others there, and `down` and `up` take half of the pane. In a tab that [arranges its panes](/guide/tabs), the arrangement picks the place |
| `--stack` | in front of the pane, in a stack |
| `--tab` | in a new tab |
| `--child-tab` | in a new tab under the pane's tab |
| `--sibling-tab` | in a new tab after the pane's tab |
| `--window` | in a new window |
| `--peek` | in a [peek](/guide/navigation) over the window, which closes when the program ends |

Every kind takes these too:

| Option | What it does |
|---|---|
| `--pane PANE` | opens it beside that pane, in its window and workspace |
| `--workspace WORKSPACE` | opens it in that workspace, in a new tab when it isn't this pane's |
| `-w DIR`, `--directory DIR` | starts it in `DIR`, in place of the directory you're in, or with another `--workspace`, of the workspace's |
| `-t NAME`, `--name NAME` | names the pane |
| `--label KEY=VALUE` | gives it a [label](#insulr-pane-label). Give it again for more |
| `--focus`, `--no-focus` | gives it the focus, or doesn't, whatever runs the command |
| `--json` | prints `{"pane": N, "terminal": ID}`, where `ID` can be `null` |

`browser`, `viewer`, and `editor` take `--reuse`, which shows the page or file in a pane that's open already, and opens a new one only when none can show it. `--reuse=PANE` names the pane. Neither goes with a place, `--workspace`, `-w`, or `-t`, and they print nothing without `--json`.

### Where the focus goes

A new pane takes the focus when you run `insulr open` at a prompt, in a script, or outside Insulr. Run by a program in a terminal, such as an agent or a background job, or while an agent there is working, it leaves the focus where it is: a new tab isn't shown, and a stacked pane goes behind.

| Always | |
|---|---|
| `open browser` beside a pane | leaves the focus, unless `--focus` is given |
| `open editor --wait` | takes it, unless `--no-focus` is given |
| `--window`, `--peek` | take it |

`insulr pane move`, `pane change-to`, `tab move`, `pane screenshot --show`, and `tab screenshot --show` move the focus there too, whatever runs them.

### `insulr open terminal`

```sh
insulr open terminal [OPTIONS] [-- COMMAND...]
insulr [OPTIONS] [-- COMMAND...]
```

| Option | What it does |
|---|---|
| `-- COMMAND...` | runs `COMMAND` in place of a shell, its arguments as they are |
| `-e COMMAND`, `-x COMMAND` | the same. One word is a command line, split as a shell splits it |
| `--wait` | returns once `COMMAND` ends, and exits as it did, or with 1 when you close the pane. The id is printed first. It needs the built-in terminal |

The pane closes when the command ends well. One that fails stays open and says how it ended.

`COMMAND` gets the workspace's environment, and not that of the shell you run this in. What it prints shows only in its pane, and [`insulr terminal read`](#insulr-terminal-read) can't read it once the command has ended. [`insulr pane screenshot`](#insulr-pane-screenshot) shows it while the pane of one that failed is open. To have the output, open a shell and run the command there with [`insulr terminal send --wait`](#insulr-terminal-send). That shell has the workspace's environment too.

`insulr` with `--pane`, `--workspace`, `-w`, `-t`, `-e`, `--wait`, or `--` and no command name opens a terminal in a new tab. Insulr's desktop entry tells `xdg-terminal-exec` and other programs that open a terminal to use it like this.

```sh
insulr open terminal --tab --name logs -e 'journalctl -f'
insulr --workspace app1 -w ~/src/app1 -- htop
id=$(insulr open terminal --split down -- npm run dev)
insulr open terminal --split down --wait -- cargo test && git push
```

### `insulr open local`

```sh
insulr open local [OPTIONS]
```

Opens a shell on this computer in a workspace whose terminals [connect elsewhere](/guide/workspaces). It takes no command, and prints the pane's number.

### `insulr open browser`

```sh
insulr open browser [URL] [OPTIONS]
insulr open browser --reuse[=PANE] [--replace] URL
```

| `URL` | What opens |
|---|---|
| `http://…`, `https://…`, `file://…` | that address |
| a file's path | the file |
| `:5173`, `5173`, `:5173/api` | that port on this computer |
| `example.com/docs`, `localhost:3000` | that host, over `http` |
| anything else | a search, or an error for another scheme such as `ftp://` |

| Option | What it does |
|---|---|
| `--reuse` | adds the page as a tab of a browser pane in this tab, or of the browser the profile picks |
| `--reuse=PANE` | adds it as a tab of that browser pane |
| `--replace` | with `--reuse`, shows it in place of the page the pane shows. For built-in browser panes only |
| `--xdg-open[=PROGRAM]` | with `--reuse`, for Insulr's own `xdg-open`: says which program ran it |

```sh
insulr open browser --tab https://docs.rs
insulr open browser --reuse=4 --replace :5173/login
```

### `insulr open viewer`

```sh
insulr open viewer [FILE] [OPTIONS]
insulr open viewer --reuse[=PANE] FILE
```

Opens `FILE`, a file or a directory, or the directory you're in. [Viewers](/panes/viewers#what-it-shows) lists the files it renders. `--reuse` shows it in a viewer of this tab that can show it, and `--reuse=PANE` in that viewer.

### `insulr open editor`

```sh
insulr open editor [OPTIONS] [FILE[:LINE]]
insulr open editor [OPTIONS] +LINE FILE
```

| Argument or option | What it does |
|---|---|
| `FILE` | the file, which needn't be there yet. Its directory has to be |
| `FILE:LINE`, `FILE:LINE:COLUMN`, `+LINE FILE` | opens it at that line. The column isn't used |
| `--reuse` | opens it in an editor pane of the workspace whose editor takes files: Neovim, VS Code, VSCodium, or Zed |
| `--reuse=PANE` | opens it in that editor pane |
| `--wait` | returns once the file is closed, as `EDITOR` needs, and exits with 1 when the editor failed. It opens beside the pane, so it takes no place, `--workspace`, `-w`, or `-t` |

### `insulr open app`

```sh
insulr open app [OPTIONS] [--wait | --here] [-- COMMAND...]
insulr open app --env
```

Runs `COMMAND` in an [application pane](/panes/applications). Without one, the pane opens on its launcher.

| Option | What it does |
|---|---|
| `--wait` | returns once the program ends or its pane closes: 0 when it ended well or the pane was closed, 1 otherwise |
| `--here` | runs `COMMAND` in this terminal, with each window it opens in a pane beside it. It takes `--tab`, `--window`, or `--split SIDE`, and no other place, `--workspace`, or `--connection` |
| `--connection NAME` | runs `COMMAND` on the machine that connection reaches, and `-w` is a directory there. Both machines need waypipe |
| `--env` | prints `export` lines that show every program this shell starts in panes: `eval "$(insulr open app --env)"` |

A program you [start in a terminal](/panes/applications#programs-you-start-in-a-terminal) without this shows its windows in panes too, unless a preference turns that off. One that only uses X11 opens on the desktop then. `insulr open app` shows it in a pane, where [xwayland-satellite](/panes/applications#x11-programs) is installed.

`--here` gives programs Wayland alone, so an X11-only one fails to start.

```sh
insulr open app -- gnome-calculator
insulr open app --split down --name docs -- chromium --app=https://docs.rs
insulr open app --wait -- meld a.txt b.txt
insulr open app --connection devbox -- gitg
```

### `insulr open connection`

```sh
insulr open connection [NAME] [--keep here|there] [OPTIONS]
```

Connects to `NAME`, a connection [`insulr connection list`](#insulr-connection-list) prints or its command, or opens the list. `--keep` says where its shell is kept, as for [`insulr connection save`](#insulr-connection-save).

### `insulr open type`

```sh
insulr open type NAME [OPTIONS]
```

Opens a pane of the pane type `NAME`, as Preferences lists it.

## `insulr pane`

| Command | What it does |
|---|---|
| [`insulr pane list`](#insulr-pane-list) | lists the panes of every window |
| `insulr pane focus [PANE]` | goes to the pane, in whichever window, tab, or stack it is |
| [`insulr pane close`](#insulr-pane-close) | closes a pane, or the panes a terminal opened |
| `insulr pane rename NAME` | names the pane. `NAME` can hold [`${title}` and the rest](/guide/tabs). `--clear` takes the name away |
| [`insulr pane label`](#insulr-pane-label) | gives the pane labels, for scripts to find it by |
| `insulr pane color COLOR` | gives the pane a color. `--clear` takes it away |
| [`insulr pane move`](#insulr-pane-move) | moves the pane beside another, or to another tab or window |
| `insulr pane resize SIDE [STEPS]` | moves the divider on that side of the pane, `right`, `down`, `left`, or `up`, a step or `STEPS` steps |
| `insulr pane change-to KIND` | changes the pane to another kind that [`insulr open`](#insulr-open) takes, or to a pane type. The old one stays behind it, still running |
| [`insulr pane reconnect`](#insulr-pane-reconnect) | tries a dropped connection again |
| [`insulr pane output`](#insulr-pane-output) | prints what an application pane's program wrote |
| [`insulr pane request-access`](#insulr-pane-request-access) | asks you to let agents use the pane |
| [`insulr pane screenshot`](#insulr-pane-screenshot) | saves a picture of the pane |

All but `list` take `--pane PANE`, and `focus`, `close`, `reconnect`, and `output` take the pane as an argument too, as in `insulr pane focus 4`.

In a tab that [arranges its panes](/guide/tabs), `resize` changes the main pane's share when it moves the divider beside it. Moving any other divider turns the tab Manual. In a tab that scrolls sideways, `right` and `left` change the width of the pane's column.

### `insulr pane list`

```sh
insulr pane list [--json [--cursor]] [--usage]
```

Prints a line for each pane: its number, its terminal's id, its kind, its workspace (`Host` in a Host view), its tab's number, its number in the tab as its header shows it, its agent's state, and its title. With no window open, panes have no numbers.

| Option | What it does |
|---|---|
| `--json` | prints one array of the objects below |
| `--cursor` | with `--json`, prints an object of `cursor` and `panes`. `cursor` is the event to [follow from](/automation/events) |
| `--usage` | adds the CPU, memory, and listening ports of the pane's processes, before the title. It takes half a second |

| Field | What it holds |
|---|---|
| `pane` | the pane's number, which `--pane` takes. It stays the pane's as the pane moves |
| `number` | its number in its tab, as its header shows it |
| `kind` | `terminal`, `browser`, `app`, `viewer`, `editor`, or `connection` |
| `title` | its title |
| `terminal` | the id of its terminal, or `null` |
| `workspace` | its workspace's key, or `null` in a Host view |
| `profile` | its profile's id |
| `window` | its window's number |
| `tab`, `tab_title` | its tab's number, counting from 1, and title |
| `directory` | the directory a viewer shows or a terminal is in, or else the one the pane started in |
| `focused` | whether it's the active pane of the window in use |
| `visible` | whether its tab shows and no other pane covers it. A column scrolled out of sight counts |
| `maximized` | whether it's maximized in its tab |
| `color` | its color's name or `#rrggbb`, or `null` |
| `labels` | its labels, as an object |
| `opened_by` | the id of the terminal that opened it, or `null` |
| `x`, `y`, `width`, `height` | where it is in its tab, as shares of the whole tab from 0 to 1, with the columns scrolled out of sight |
| `neighbors` | the number of the pane to its `left`, `right`, `up`, and `down`, or `null` |

These are there only when they apply:

| Field | What it holds |
|---|---|
| `url` | a browser pane's address |
| `tabs` | a built-in browser pane's tabs, each with `url`, `title`, and `selected` |
| `agents` | `true` when agents can use this browser or application pane |
| `file` | the file a viewer shows |
| `agent` | what an agent there says it's doing, with its `state` |
| `program_keys` | for an application whose program asks for every key: `asks`, or `has` once it has them |
| `sandbox` | for an application from a sandbox such as Flatpak's: `engine` and `app_id` |
| `connection` | the name of the connection the pane is on |
| `host` | the [host](#insulr-host) that keeps its terminal. `terminal` and `directory` are then that machine's |
| `reconnecting` | for a dropped connection: `trying`, `why`, `since`, and `next`, times in seconds since 1970 |
| `usage` | with `--usage`: `cpu` in percent of a core, `memory` in bytes, `processes`, `ports` (`port`, `address`, `protocol`, `pid`, `process`), and `tree` (`pid`, `name`, `command`, `cpu`, `memory`, `children`) |

With no window open, `--json` has only `kind`, `title`, `terminal`, `workspace`, `profile`, `tab`, `tab_title`, `directory`, `opened_by`, and `labels`, and `file` and `agent` when they apply.

### `insulr pane close`

```sh
insulr pane close [PANE] [--whole] [--yes | --timeout DURATION]
insulr pane close --opened-by [PANE] [--all] [--yes | --timeout DURATION]
```

Closes a pane, and [asks you first](#when-insulr-asks-a-person) while it runs something. A command that closes its own pane isn't asked about.

| Option | What it does |
|---|---|
| `--whole` | closes the whole stack the pane is in |
| `--opened-by [PANE]` | closes every pane that this pane's terminal opened, or `PANE`'s. It takes the id of a terminal that has ended too |
| `--all` | with `--opened-by`, also closes the panes you've typed or clicked in since. Without it they stay, and a line is printed for each. The text below says when they don't |
| `--yes` | closes without asking, and ends what runs there. What isn't saved in a program is lost |

A script or an agent closes what it opened with `insulr pane close --opened-by --yes`.

`--opened-by` no longer leaves a pane you've used open once the terminal that opened it has named it in an `insulr pane` or `insulr tab` command, even one that only prints, that failed, or that you said no to, or in `insulr terminal paste`. With `--yes`, it then closes the pane without asking. Lists, screenshots, and the other `insulr terminal` commands don't count.

Without `--opened-by`, a pane closes whether or not you've used it, and asks only while a command or a program, such as an editor, runs there. A shell at its prompt, a viewer, and a browser close at once.

### `insulr pane label`

```sh
insulr pane label [--pane PANE] [KEY=VALUE ...] [--remove KEY ...]
```

Sets and removes labels, or prints the pane's when given neither. Scripts mark panes with them. They show in `insulr pane list --json` and in the [`pane.opened`](/reference/events) event, and nowhere in the window.

A key is 1 to 64 letters, digits, and `-_./:`, a value is up to 1,024 bytes without control characters, and a pane has 64 labels at most.

```sh
insulr open terminal --label role=server -- npm run dev
insulr pane list --json | jq '.[] | select(.labels.role == "server") | .pane'
```

### `insulr pane move`

```sh
insulr pane move [--pane PANE] [--whole] WHERE [OTHER]
```

| `WHERE` | Where the pane goes |
|---|---|
| `tab` | a new tab, under the pane's own |
| `tab OTHER` | the tab of pane `OTHER` |
| `window` | a new window |
| `right OTHER`, `down OTHER`, `left OTHER`, `up OTHER` | that side of `OTHER`. A tab that arranges its panes turns Manual |
| `stack OTHER` | in front of `OTHER`, in a stack |
| `swap OTHER` | where `OTHER` is, and `OTHER` where it was |

`--whole` moves the whole stack the pane is in. A pane moves only among the panes of its own workspace. To move a whole tab, use [`insulr tab move`](#insulr-tab).

### `insulr pane reconnect`

```sh
insulr pane reconnect [PANE] [--stop]
```

Tries a [dropped connection](/panes/connections) again at once, and one that has ended too, and returns without waiting for it. The [event](/reference/events) `connection.back` says when it's back. `--stop` stops trying until <kbd>Enter</kbd> is pressed in the pane.

### `insulr pane output`

```sh
insulr pane output [PANE]
```

Prints the last megabyte that the program of an application pane wrote to its standard output and error. It works after the program has stopped too, until the pane runs another or closes. It doesn't work from a terminal on another machine.

### `insulr pane request-access`

```sh
insulr pane request-access [--pane PANE] [--timeout DURATION]
```

Asks you, in the pane's window, to let agents use a browser or application pane. Only you can answer. It works only in one of Insulr's terminals, for panes of the same workspace. Without `--pane`, it asks for the pane in its tab that agents can't use yet, or else the only one in the workspace.

It exits with 0 once agents may use the pane, 1 when you deny it or the pane closes, and 7 when nobody has answered in 20 seconds or the `--timeout`. `--timeout 0` doesn't wait.

Run again while the question is up, it waits for the same answer. Once you've denied it, it asks anew. `insulr pane list --json` has `agents` as `true` for a pane that agents can use, and leaves it out for one they can't.

### `insulr pane screenshot`

```sh
insulr pane screenshot [--pane PANE]... [--show] [FILE]
```

Saves a PNG of the pane, header included, and prints its path. Without `FILE` it goes in `$XDG_RUNTIME_DIR/insulr/screenshots/`. Several `--pane` make one picture of those panes, which must share a tab.

It works only in one of Insulr's terminals, for panes of the same workspace, and a browser or application pane has to let agents in. A pane that isn't showing is an error unless `--show` brings it forward first.

## `insulr tab`

| Command | What it does |
|---|---|
| [`insulr tab list`](#insulr-tab-list) | lists the tabs of every window |
| `insulr tab rename NAME` | names the tab. `NAME` can hold [`${title}` and the rest](/guide/tabs). `--clear` takes the name away |
| `insulr tab color COLOR` | gives the tab a color. `--clear` takes it away |
| `insulr tab move window [N]` | moves the tab to window `N`, or to a new one |
| [`insulr tab arrange`](#insulr-tab-arrange) | arranges the tab's panes, or prints how they are |
| `insulr tab screenshot [--show] [FILE]` | saves a PNG of the tab, as [`insulr pane screenshot`](#insulr-pane-screenshot) does of a pane. Browser and application panes that don't let agents in show only their title |

All but `list` take `--pane PANE`, and act on that pane's tab.

### `insulr tab list`

```sh
insulr tab list [--json]
```

Prints a line for each tab: its window's number, its workspace, its number in the workspace, its panes' numbers with commas between, and its title. With no window open, windows and panes have no numbers.

| Field of `--json` | What it holds |
|---|---|
| `window`, `workspace`, `profile` | where it is. `workspace` is `null` in a Host view |
| `tab` | its number in the workspace |
| `id` | the number that [events](/reference/events) have as `tab` |
| `title`, `name` | its title, and what it was named or `null` |
| `color` | its color, or `null` |
| `panes`, `active` | its panes' numbers, and its active pane's |
| `selected`, `visible`, `maximized` | whether it's the workspace's selected tab, whether it shows, and whether one of its panes is maximized |
| `arrangement` | `scroll`, `main_stack`, `deck`, `grid`, `monocle`, or `manual` |
| `main`, `main_share`, `mains` | with a main pane, its side, its share in percent, and how many are main. `null` otherwise |
| `grid_columns` | in a grid, its columns, 0 for automatic. `null` otherwise |
| `scroll_columns` | in a tab that scrolls sideways, how many fit across, 0 for as many as the window has. `null` otherwise |

With no window open, `window`, `id`, `maximized`, `panes`, `active`, `selected`, and `visible` are left out.

### `insulr tab arrange`

```sh
insulr tab arrange [--pane PANE] [NAME] [--main SIDE] [--share PERCENT] [--mains N] [--columns N]
```

`NAME` is `scroll`, `main-stack`, `deck`, `grid`, `monocle`, or `manual`, which [Tabs](/guide/tabs) describes. Without it, the options change the arrangement the tab has. With nothing at all, it prints that, such as `main-stack: main left, 55%, 1 main`.

| Option | Goes with | What it sets |
|---|---|---|
| `--main SIDE` | `main-stack`, `deck` | the main pane's side: `left`, `top`, `right`, or `bottom` |
| `--share PERCENT` | `main-stack`, `deck` | the main pane's share of the tab, from 10 to 90 |
| `--mains N` | `main-stack`, `deck` | how many panes are main, from 1 to 4 |
| `--columns N` | `grid` | the columns, from 1 to 8, or 0 for about as many as rows |
| `--columns N` | `scroll` | how many columns fit across, from 1 to 6, or 0 for as many as the window has |

## `insulr window`

| Command | What it does |
|---|---|
| `insulr window list` | prints a line for each window: its number, its profile's id, the workspace it shows or `Host`, and how many tabs that has. With `--json`, each has `window`, `profile`, `workspace`, `tabs`, `active`, `width`, and `height`. With no window open, only `profile`, `workspace`, and `tabs` |
| [`insulr window toggle`](#insulr-window-toggle) | brings Insulr forward, or hides it |

`insulr open terminal --window` opens a new window.

### `insulr window toggle`

```sh
insulr window toggle
```

Brings the window used last to the desktop workspace you're on, or hides it while it has the focus. It opens Insulr when it isn't open. Bind it to a key in your desktop's own settings where Insulr can't register [a key of its own](/guide/windows), as in Sway:

```
bindsym $mod+grave exec insulr window toggle
```

## `insulr terminal`

These act on a terminal that insulrd keeps, in a window or not.

| Command | What it does |
|---|---|
| [`insulr terminal list`](#insulr-terminal-list) | lists the terminals |
| [`insulr terminal read`](#insulr-terminal-read) | prints what a terminal shows, or writes from then on |
| [`insulr terminal send`](#insulr-terminal-send) | types text, keys, or a secret into a terminal, or runs a command there |
| [`insulr terminal paste`](#insulr-terminal-paste) | pastes files into a terminal pane |
| [`insulr terminal wait`](#insulr-terminal-wait) | waits for output, an agent, a prompt, or the end |
| [`insulr terminal log`](#insulr-terminal-log) | logs a terminal's output to a file |
| [`insulr terminal attach`](#insulr-terminal-attach) | shows a terminal in the one it's run in |
| `insulr terminal kill` | ends a terminal and what runs in it, without asking. A pane that shows it closes |

`--pane PANE` picks the terminal, by its pane's number or its own id.

### `insulr terminal list`

```sh
insulr terminal list [--json [--cursor]]
```

Prints a line for each terminal:

| Column | What it holds |
|---|---|
| id | the terminal's id |
| process | its program's process id |
| state | `attached (N)` with how many windows and `attach` commands show it, `detached`, `ended (STATUS)`, or `killed (SIGNAL)` |
| size | its columns and rows, as `120x40` |
| title | its title, or else what it runs |
| directory | the directory its program is in |
| agent | what an agent there says it's doing |
| log | the file it's logged to |

`--json` prints one array, whose objects have `id`, `pid`, `argv`, `cwd`, `size`, `title`, `attached`, `created`, `ended`, and `meta`, and `workspace`, `state`, `log`, and `hidden_input` when they apply. `--cursor` prints an object of `cursor` and `terminals`, as [`insulr pane list`](#insulr-pane-list) does.

### `insulr terminal read`

```sh
insulr terminal read [--pane PANE] [--scrollback LINES] [--json]
insulr terminal read [--pane PANE] --last-command [--with-command] [--json]
insulr terminal read [--pane PANE] --follow [--json]
```

| Option | What it does |
|---|---|
| none | prints the screen, as text |
| `--scrollback LINES` | also prints up to that many lines from above the screen |
| `--last-command` | prints what the last command printed, or the one running. It needs [shell integration](/panes/terminals) |
| `--with-command` | with `--last-command`, prints the command line first |
| `--follow` | prints each line as the program writes it, until the program ends, and exits as it did |
| `--json` | prints an object with `terminal`, `text`, and `revision`, which counts the terminal's output, and `command` with `--last-command`. With `--follow`, one object a line with `terminal`, `line`, and `text`, and a last one with `terminal`, `status`, and, when a signal stopped it, `signal` |

It exits with 3 when the terminal isn't there or its program has ended, though a pane may still show what that printed.

`--follow` prints a line once the program has gone on to the next one, without colors. It prints nothing while a full-screen program such as an editor runs. When lines come faster than they're read, some are left out, and it says how many on standard error.

```sh
insulr terminal read --pane "$id" --last-command
insulr terminal read --pane "$id" --follow | grep --line-buffered ERROR
```

### `insulr terminal send`

```sh
insulr terminal send [--pane PANE] [--paste] TEXT...
insulr terminal send [--pane PANE] --wait [--timeout DURATION] COMMAND...
insulr terminal send [--pane PANE] --when-idle [--wait] [--confirm DURATION] [--timeout DURATION] TEXT...
insulr terminal send [--pane PANE] --key KEY [--key KEY]...
insulr terminal send [--pane PANE] --secret VAR
```

| Argument or option | What it does |
|---|---|
| `TEXT...` | types the text, up to 256 KiB. `\n` and `\r` are Enter. A lone `-` reads it from standard input, and text that starts with a dash goes after `--` |
| `--paste` | pastes the text in place of typing it. `\n` stays as it is |
| `--wait` | runs the text as one command line at the shell's prompt, prints its output, and exits as it did. It waits for the prompt first. It prints no more than the last 10,000 lines or so, and doesn't say that it left some out |
| `--when-idle` | waits until the agent there isn't working and nothing is typed at its prompt, then pastes the text and presses Enter |
| `--when-idle --wait` | also waits for the agent to end its turn, and prints its state as JSON |
| `--timeout DURATION` | how long to wait. By default 10 minutes with `--when-idle`, and no limit with `--wait` |
| `--confirm DURATION` | with `--when-idle`, how long to wait for the agent to say it's working on the text. By default 10 seconds for an agent that reports its state, and otherwise 0 |
| `--key KEY` | presses a key. Give it again for more, in order |
| `--secret VAR` | pastes the value of a variable of the terminal's workspace, without printing it or pressing Enter |

`--wait` needs [shell integration](/panes/terminals), which marks where a command starts and ends. For `--when-idle`, a line you've started to type at the agent's prompt counts until you press Enter, <kbd>Ctrl+C</kbd>, or <kbd>Ctrl+U</kbd>.

| Exit code | When |
|---|---|
| the command's own | with `--wait`, once the command has ended |
| 1 | with `--when-idle --wait`, the agent failed or its turn was canceled |
| 3 | the terminal isn't there, or has ended |
| 4 | with `--when-idle`, the agent needed you until the time ran out, and nothing was typed. With `--wait` too, it may instead have stopped to ask you something in the turn this started |
| 5 | with `--when-idle`, the shell is at its prompt, as no agent runs there, and nothing was typed. With `--wait` too, the agent may have ended before its turn did |
| 6 | with `--when-idle`, the text was sent, and the agent didn't say it was working on it |
| 8 | with `--wait`, an agent runs there or the shell doesn't mark its prompt, and nothing was typed |
| 9 | with `--wait`, the command ended, and the shell didn't say how |
| 124 | the time ran out |

A `KEY` is one of these, in capitals or not:

| Key | Written as |
|---|---|
| a named key | `Enter` or `Return`, `Escape` or `Esc`, `Tab`, `BackTab`, `Backspace` or `BS`, `Space`, `Up`, `Down`, `Left`, `Right`, `Home`, `End`, `PageUp` or `PgUp`, `PageDown` or `PgDn`, `Insert`, `Delete` or `Del`, `F1` to `F12` |
| a character | itself, such as `q` or `/`, or its name in `gui.toml`, such as `semicolon`. A capital letter is <kbd>Shift</kbd> and the letter |
| with modifiers | `ctrl+left`, `<Control>Left`, or `C-Left`, with `alt`, `shift`, and `super` too, or `M-` and `S-` |

```sh
insulr terminal send --pane "$id" 'npm test\n'
insulr terminal send --pane "$id" --key C-c --key Up --key Enter
insulr terminal send --pane "$id" --wait 'cargo test' && git push
insulr terminal send --pane 3 --when-idle --wait 'Fix the failing test' --timeout 30m
```

### `insulr terminal paste`

```sh
insulr terminal paste [--pane PANE] FILE...
```

Pastes the files' paths into a terminal pane, as dropping the files on it does. In a [connection pane](/panes/connections), it copies the files to the other machine first and pastes their paths there. It works only on panes of the same workspace.

### `insulr terminal wait`

```sh
insulr terminal wait --pane PANE FORM [--timeout DURATION]
```

| `FORM` | Waits until | Prints |
|---|---|---|
| `--match REGEX` | the screen or the 200 lines above it match. `^` and `$` are the ends of a line. Text already there counts | the line |
| `--settled [DURATION]` | the terminal has shown nothing new for that long, 2 seconds by default | its screen |
| `--state STATE` | its agent is `working`, `blocked`, `done`, `idle`, or `error`, or `none` for no agent | what the agent said, as JSON |
| `--exit` | its program ends, or has ended | its `terminal.exited` event, as JSON |
| `--prompt` | its shell is at its prompt. It needs [shell integration](/panes/terminals) | nothing |

| Exit code | When |
|---|---|
| the program's own | with `--exit`, or 128 and the number of the signal that stopped it |
| 0 | it happened |
| 3 | the terminal isn't there, or has ended. With `--exit`, insulrd knows of no such terminal |
| 4 | with `--state`, the agent needs you, so it won't get to another state. Its state is printed |
| 8 | with `--prompt`, the shell doesn't mark its prompt |
| 124 | the time ran out |

```sh
insulr terminal wait --pane "$id" --match 'ready in' --timeout 60
insulr terminal wait --pane "$id" --exit > /dev/null && echo passed
```

### `insulr terminal log`

```sh
insulr terminal log [--pane PANE] [--file PATH | --off]
```

Appends what the terminal's program writes from then on to `PATH`, or to `~/.local/state/insulr/logs/<id>.log`, and prints the path. Escape sequences are written too, and so is any secret the terminal shows. `--off` stops it.

### `insulr terminal attach`

```sh
insulr terminal attach ID [OPTIONS] [COMMAND...]
```

Shows a terminal in the one you run this in, over ssh too, until its program ends. Type `~.` at the start of a line to leave it running and go, and `~~` for one `~`.

| Argument or option | What it does |
|---|---|
| `ID` | the terminal's id: 1 to 64 letters, digits, `-`, and `_` |
| `COMMAND...` | what to run when there's no terminal with that id yet, in the directory you're in and the workspace `INSULR_WORKSPACE` names. It's required then, except with `--host`, which runs your shell there |
| `--scrollback LINES` | for one started here: how many lines to keep of what scrolls out of view |
| `--leave-running` | for one started here: closing it leaves `nohup` jobs and the like running |
| `--directory DIR` | for one started here: where it starts |
| `--host NAME` | a terminal on a [host](#insulr-host), whose link is made first when it's down |
| `--take NAME` | with `--host`, for one started here: a variable it takes from the login that made the link. `NAME*` takes every one that starts so. Give it again for more |

It exits as the terminal's program did, with 0 after `~.`, and with 255 when the link to the host is lost or can't be made. A workspace's terminal can attach only to those of the same workspace.

When a host's link drops, the terminal runs on there. `attach` links again once, and then waits for <kbd>Enter</kbd> to try again or <kbd>Escape</kbd> to go. A terminal started with `--host` is a login on that machine: it has that machine's environment, and from here only `TERM`, `COLORTERM`, `LANG`, the `LC_` and `INSULR_` variables, and the login's ssh agent.

## `insulr app`

A program in an application pane keeps running when Insulr closes, while [Keep panes when Insulr closes](/panes/terminals) is on.

| Command | What it does |
|---|---|
| [`insulr app list`](#insulr-app-list) | lists those programs, in a window or not |
| `insulr app close ID` | ends one without asking. It has three seconds to stop by itself, and what isn't saved in it is lost |

### `insulr app list`

```sh
insulr app list [--json]
```

Prints a line for each, the oldest first: its id, the process id of what keeps it, and its command line. With `--json`, each has `id`, `pid`, `argv`, `socket`, `wayland` (its Wayland display), `meta`, and `protocol`, which has to be the same as Insulr's for a window to show the program again.

## `insulr browser`

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

These read and use a built-in browser pane that [lets agents in](/automation/agents). They work only in one of Insulr's terminals, on browser panes of the same workspace.

| Command | What it does |
|---|---|
| `insulr browser read` | prints the page's address, title, selected text, and text, up to 200,000 bytes of it, without what's in the fields |
| `insulr browser snapshot` | prints the links, buttons, fields, headings, and landmarks on the page, a line each, such as `- button "Save" [ref=e3]`. A password field's value is left out. The refs last until the next snapshot |
| `insulr browser click REF` | clicks what `REF` names |
| `insulr browser fill REF [TEXT...]` | puts `TEXT` in the field, in place of what's there, or picks the option with that label. Without `TEXT` it empties the field. It doesn't press Enter or send a form |
| `insulr browser eval SCRIPT...` | runs JavaScript in the page and prints the result as JSON. It awaits a promise. Statements give what they `return` |
| `insulr browser screenshot [--full] [FILE]` | saves a PNG of what shows, or with `--full` of the whole page, and prints its path. Without `FILE` it goes in `$XDG_RUNTIME_DIR/insulr/screenshots/` |
| `insulr browser console [--clear]` | prints what pages logged, their errors, and what failed to load, up to 500 lines, since agents were let in. `--clear` forgets them once printed |

`--pane PANE` picks the pane. Without it, it's the one in the terminal's tab that lets agents in, or else the only one in the workspace. Text or a script that starts with a dash goes after `--`.

## `insulr workspace`

| Command | What it does |
|---|---|
| [`insulr workspace list`](#insulr-workspace-list) | lists the workspaces |
| [`insulr workspace create`](#insulr-workspace-create) | defines a new workspace |
| `insulr workspace show NAME` | shows the workspace in the window used last. `host` in place of a name shows the Host view. `--profile PROFILE` says of which profile |
| `insulr workspace rename NAME NEW_NAME` | renames it, with its secrets and browser data |
| `insulr workspace move NAME PROFILE` | moves it to another profile, with its secrets, browser data, and startup layout. Its key changes |
| `insulr workspace directory NAME [DIR]` | sets the directory its panes start in, or prints it. `--clear` has them start in the home directory |
| `insulr workspace connection NAME [COMMAND]` | sets the command its terminals run in place of a shell on this computer, such as `"ssh devbox"`, or prints it. `--keep there` keeps them running on the machine it reaches, as for [`insulr connection save`](#insulr-connection-save), and `--keep here` stops that. Without `COMMAND`, it changes only that. `--clear` goes back to a shell here |
| `insulr workspace archive NAME` | takes it out of the sidebar, its terminals still running |
| `insulr workspace unarchive NAME` | puts it back in the sidebar |
| `insulr workspace delete NAME` | deletes the workspace's definition, and not its directory. `--everything` also deletes its browser data, stored secrets, and startup layout |
| [`insulr workspace shell`](#insulr-workspace-shell) | opens your shell with the workspace's directory and variables |

`rename`, `move`, and `delete` fail while the workspace has anything open, and say what. `--yes` closes that, and ends what runs there. [Workspaces](/guide/workspaces) describes what each does in the window.

### `insulr workspace list`

```sh
insulr workspace list [--json] [--archived]
```

Prints a line for each workspace: its key, its profile's id, its directory (empty for the home directory), and `archived` when it is. In a terminal, it prints the names of its variables and its connection too. With `--json`, each has `name`, `key`, `profile`, `directory`, `environment`, `connection`, `keep`, and `archived`. `--archived` lists only archived ones.

### `insulr workspace create`

```sh
insulr workspace create NAME [--directory DIR] [--profile PROFILE] [--connection COMMAND] [--keep here|there]
```

| Argument or option | What it is |
|---|---|
| `NAME` | up to 64 characters, without `/` and not starting with `-`, `@`, or `.` |
| `--directory DIR` | the directory its panes start in |
| `--profile PROFILE` | the profile it belongs to, the default one when left out |
| `--connection COMMAND` | what its terminals run in place of a shell on this computer |
| `--keep here`, `--keep there` | with `--connection`, keeps its terminals on this machine, the default, or on the machine they connect to, as for [`insulr connection save`](#insulr-connection-save) |

Piped, it prints the workspace's key.

### `insulr workspace shell`

```sh
insulr workspace shell NAME [OPTIONS] [-- COMMAND...]
```

Runs your shell, or `COMMAND`, on this computer in the workspace's directory, with its variables and `INSULR_WORKSPACE` set. A workspace's terminals run it.

| Argument or option | What it does |
|---|---|
| `--env VAR` | sets this variable only. Give it again for more. Without it, the shell gets those set in new terminals |
| `--no-env` | sets none of them |
| `--dotenv FILE` | also writes the variables to this file, in the workspace's directory when the path is relative |
| `-w DIR`, `--directory DIR` | starts in `DIR` when it's there |
| `-l`, `--login` | starts a login shell |
| `--integration` | turns on [shell integration](/panes/terminals) |
| `-- COMMAND...` | runs this in place of the shell, without `--login` or `--integration`. For shell code, run `sh -c` |

```sh
insulr workspace shell app1 --env GH_TOKEN --dotenv .env.local
insulr workspace shell app1 -- npm test -- --watch
```

## `insulr profile`

| Command | What it does |
|---|---|
| `insulr profile list` | prints a line for each profile: its id, its name, and its workspaces, or `-`. With `--json`, each has `id`, `name`, and `workspaces` |
| `insulr profile create NAME` | creates a profile and prints its id, such as `acme-corp` for `"Acme Corp."`. `NAME` is up to 40 characters |
| `insulr profile show PROFILE` | shows it in the window used last |
| `insulr profile rename PROFILE NEW_NAME` | renames it. Its id stays |
| `insulr profile delete PROFILE` | deletes it and its preferences. Move or delete its workspaces first. `--yes` closes what's open in its Host view. Its browser data stays in `~/.local/share/insulr/profiles/<id>` |

The default profile can't be deleted. [Profiles](/guide/profiles) says what a profile keeps apart.

## `insulr env`

| Command | What it does |
|---|---|
| `insulr env list` | prints a line for each variable: its name, `value`, `secret`, or `command`, then its text, `stored` or `no value yet`, or its command, and last `on` when new terminals get it or `off`. With `--json`, each has `name`, `default`, `source`, and `value`, `stored`, or `command` |
| [`insulr env create`](#insulr-env-create) | defines a variable, in place of any with that name |
| `insulr env set VAR` | sets its value from standard input, without the line breaks at the end |
| `insulr env delete VAR` | deletes it, and its stored value |

`--workspace WORKSPACE` picks the workspace. Without it, it's the one the command runs in. [Environment](/guide/environment) describes the kinds of value.

### `insulr env create`

```sh
insulr env create VAR [--value VALUE | --secret | --command COMMAND] [--off] [--workspace WORKSPACE]
```

| Option | What it does |
|---|---|
| `--value VALUE` | keeps this text, in plain sight in the workspace's settings |
| `--secret` | makes it a secret, whose value `insulr env set` stores apart. It's the default |
| `--command COMMAND` | takes the value from this command, run on this computer as each terminal starts |
| `--off` | leaves it out of new terminals unless they ask for it |

```sh
insulr env create RUST_LOG --value debug
insulr env create GH_TOKEN --command 'gh auth token'
insulr env create API_KEY --secret
printf %s "$KEY" | insulr env set API_KEY --workspace app1
```

## `insulr connection`

| Command | What it does |
|---|---|
| [`insulr connection list`](#insulr-connection-list) | lists the connections a connection pane offers |
| [`insulr connection save`](#insulr-connection-save) | saves a connection, or changes a saved one |
| `insulr connection delete NAME` | deletes a saved connection |
| `insulr connection enable SOURCE`, `insulr connection disable SOURCE` | turns a source on or off. `SOURCE` is its title, or a built-in one's id: `ssh`, `docker`, `podman`, `sbx`, `kubernetes`, or `shells` |

`--profile PROFILE` picks the profile, the default one when left out. They change its [`connections.toml`](/reference/connection-sources).

### `insulr connection list`

```sh
insulr connection list [--workspace WORKSPACE] [--profile PROFILE] [-w DIR] [--json]
```

Prints a line for each connection: its source's title, or `Saved`, its name, and its command as you'd type it. A source that fails says why on standard error. With `--json`, each has `source`, `name`, and `command`, which is all that runs, with what Insulr adds to find a shell and [report its usage](/guide/resources).

| Option | What it does |
|---|---|
| `--workspace WORKSPACE` | runs the sources' commands where that workspace's terminals run, and takes its profile |
| `-w DIR`, `--directory DIR` | runs them in this directory |

### `insulr connection save`

```sh
insulr connection save NAME [--command COMMAND] [OPTIONS]
```

With `--command`, it saves a new connection, or replaces the one of that name. Without it, it changes only what the options say, or saves the connection of that name that a source lists.

| Option | What it does |
|---|---|
| `--command COMMAND` | the command line it runs, such as `"ssh -t prod psql"` |
| `--detail TEXT` | what shows under its name, its command when left out |
| `--keep here`, `--keep there` | keeps its shell on this machine, the default, or on the machine it reaches, where the shell runs on when the connection drops. `there` is for a machine a source lists that has Insulr, and is [experimental](/reference/compatibility#experimental) |
| `--color COLOR`, `--clear-color` | colors its panes' headers, or stops |
| `--file-links WHAT`, `--clear-file-links` | what <kbd>Ctrl</kbd>+click on a path in its panes does: `ask`, `fetch` a copy, open the path `here`, or `copy` it. `--clear-file-links` goes back to what its source or Preferences say |
| `--profile PROFILE` | the profile to save it in |

```sh
insulr connection save prod --command "ssh -t prod" --detail "the live servers"
insulr connection save devbox --keep there
```

## `insulr layout`

A [layout](/guide/layouts) called `NAME` is the file `~/.config/insulr/layouts/NAME.toml`, in the format [Layout files](/reference/layout-files) describes.

| Command | What it does |
|---|---|
| `insulr layout list` | prints the layouts' names. With `--json`, each has `name` |
| `insulr layout apply NAME` | opens the layout as new tabs, and prints the id of each terminal in them |
| `insulr layout save NAME` | saves the tab as the layout `NAME`, in place of any with that name, and prints the file's path. `--pane PANE` picks the tab |
| `insulr layout startup save` | saves the workspace's open tabs as its startup layout, and prints the file's path |
| `insulr layout startup open` | opens the startup layout as new tabs |
| `insulr layout startup delete` | deletes the startup layout. The workspace then opens on a terminal |

`apply` and `startup` take `--workspace WORKSPACE`, and `startup` takes `host` there for the Host view.

## `insulr queue`

| Command | What it does |
|---|---|
| `insulr queue list` | prints a line for each pane in the [queue](/guide/notifications) of every profile: its number, its terminal's id, `blocked`, `error`, `done`, or `new`, its workspace, its tab, and its title |
| `insulr queue later` | puts the pane last among those like it |
| `insulr queue aside` | marks the pane seen, which takes it out of the queue |

`later` and `aside` take `--pane PANE`. With `--json`, `list` prints one array, with the panes of agents that aren't in the queue too. Each has `pane`, `terminal`, `state`, `since`, `queued`, `workspace`, `profile`, `tab`, `title`, and `agent`, and `hidden_input` when it asks for a password.

## `insulr notification`

| Command | What it does |
|---|---|
| `insulr notification list` | prints a line for each notification in the history, the newest first: its id, its time, `read` or `unread`, its workspace, and its text. `--json` prints all that's kept of each |
| `insulr notification mark-read [ID]` | marks one read, or without `ID` every one |
| `insulr notification delete ID` | deletes one |

## `insulr event`

| Command | What it does |
|---|---|
| [`insulr event list`](#insulr-event-list) | prints the events insulrd keeps, or follows them |
| [`insulr event wait`](#insulr-event-wait) | waits for one event |

[Events](/automation/events) shows how to use them, and [Event kinds](/reference/events) lists the kinds and their fields.

### `insulr event list`

```sh
insulr event list [--follow] [--json] [--kind KIND]... [--workspace WORKSPACE] [--where FIELD=VALUE]... [--after BOOT:SEQ]
```

Prints the last 4,096 events, one a line, with the time, the kind, and the rest as `name=value`.

| Option | What it does |
|---|---|
| `-f`, `--follow` | prints each event as it happens, until interrupted, or until insulrd has been gone for 30 seconds |
| `--json` | prints each event as a line of JSON |
| `--kind KIND` | prints only events of this kind. Give it again for more |
| `--workspace WORKSPACE` | prints only events of this workspace, its terminals, panes, and tabs |
| `--where FIELD=VALUE`, `--where FIELD!=VALUE` | prints only events whose `FIELD` has this value, or has another. Give it again to have each match |
| `--after BOOT:SEQ` | starts after this event |

Heartbeats and `missed` events come whatever `--kind`, `--workspace`, and `--where` say. Heartbeats show only with `--json`.

### `insulr event wait`

```sh
insulr event wait KIND [--pane PANE] [--where FIELD=VALUE]... [--after BOOT:SEQ] [--timeout DURATION]
```

Waits for the next event of that kind, and prints it as JSON.

| Option | What it does |
|---|---|
| `--pane PANE` | waits for one about that pane's terminal. For a pane without a terminal, use `--where pane=N` |
| `--where FIELD=VALUE`, `--where FIELD!=VALUE` | as for `insulr event list` |
| `--after BOOT:SEQ` | counts events since this one, those that have happened already too. It exits with 1 when insulrd no longer has them |

It exits with 3 when `--pane`'s terminal isn't there or has ended, for `command.finished` and every `terminal.` event except `terminal.opened`.

```sh
insulr event wait command.finished --where command=make --where status!=0
cursor=$(insulr pane list --json --cursor | jq -r .cursor)
insulr pane close 3
insulr event wait pane.closed --after "$cursor" --where pane=3 --timeout 5
```

## `insulr action`

| Command | What it does |
|---|---|
| [`insulr action list`](#insulr-action-list) | lists what `run` can do, with its keys |
| [`insulr action run`](#insulr-action-run) | does what a [shortcut](/reference/shortcuts) does |

### `insulr action list`

```sh
insulr action list [--json] [--all]
```

Prints a line for each action: its name, with `N` after it when it takes a number, its keys or `-`, with `changed` when they aren't the default, and what it does. `--all` adds the shortcuts that `run` can't do, marked `keys only`.

| Field of `--json` | What it holds |
|---|---|
| `name`, `title` | the action's name and what it does |
| `takes_number` | whether it takes a number from 1 to 9 |
| `pane` | the kind of pane it works in, or `null` |
| `runs` | whether `run` can do it |
| `keys`, `default_keys` | its keys and its default ones, as [`gui.toml`](/reference/configuration) has them |
| `labels` | its keys as menus show them |
| `changed` | whether its keys, or the panes they're left to, were changed |
| `left_to` | the kinds of pane its keys are left to: `terminal`, `browser`, or `app` |

### `insulr action run`

```sh
insulr action run NAME [N] [--pane PANE] [--yes | --timeout DURATION]
```

Does the action in the window used last, or on `--pane` or its tab. `N`, from 1 to 9, is for the actions that take a number, such as `go-to-tab 3`. An action that does nothing where the window is now is an error.

An action that asks [waits for your answer](#when-insulr-asks-a-person), and `--yes` gives it. For `delete-workspace`, `--yes` keeps the workspace's browser data and secrets. An action that opens a dialog to fill in, such as `new-workspace`, waits until you close it. Those have commands of their own.

It can't do the actions whose keys are held or let go:

| Action | Use this instead |
|---|---|
| `split-right`, `split-down`, `split-left`, `split-up`, `split-auto` | `insulr open KIND --split SIDE` |
| `stack-pane`, `stack-pane-under` | `insulr open KIND --stack`, `insulr pane move stack PANE` |
| `new-terminal-tab`, `new-child-tab`, `new-sibling-tab` | `insulr open KIND` with `--tab`, `--child-tab`, or `--sibling-tab` |
| `new-peek` | `insulr open KIND --peek` |
| `change-pane-kind` | `insulr pane change-to KIND` |
| `resize-pane` | `insulr pane resize SIDE` |
| `restart-daemon` | `insulr daemon restart` |
| `recent-pane` | `insulr pane focus PANE` |
| `recent-workspace`, `recent-profile` | `insulr workspace show NAME`, `insulr profile show PROFILE` |
| `recent-tab`, `cheatsheet`, `preview-go-to`, `peek-move-here`, `peek-close` | nothing: these are for the keyboard |

```sh
insulr action run go-to-tab 3
insulr action run maximize-pane --pane 12
```

## `insulr agent`

| Command | What it does |
|---|---|
| [`insulr agent guide`](#insulr-agent-guide) | prints or installs the guide that teaches AI agents these commands |
| [`insulr agent state`](#insulr-agent-state) | says what an agent is doing |

### `insulr agent guide`

```sh
insulr agent guide [--skill | --install [--yes]]
```

| Option | What it does |
|---|---|
| none | prints the guide |
| `--skill` | prints it as a `SKILL.md` |
| `--install` | writes it, after asking, to `~/.claude/skills/insulr/SKILL.md` and `~/.agents/skills/insulr/SKILL.md`. It replaces only files it wrote. To keep changes of your own to one, take out the marker line in it |
| `--yes` | with `--install`, doesn't ask |

### `insulr agent state`

```sh
insulr agent state STATE [OPTIONS]
```

An [agent's hooks](/automation/agents) run it. Outside Insulr's terminals it does nothing, and it exits with 0 unless it's written wrong. It does so for a `STATE` or `KIND` it doesn't know too, so look at `agent` in [`insulr pane list --json`](#insulr-pane-list) for what arrived.

`working` never notifies you, `blocked` does, and `done` and `error` do while the pane is out of sight. In the pane you're in, `done` shows as `idle` at once, with its message. So this tests `--message-field`, and `agent` has the message a second later:

```sh
echo '{"answer": "Test"}' | insulr agent state done --message-field answer
```

| Argument or option | What it is |
|---|---|
| `STATE` | `working`, `blocked`, `done`, `idle`, or `error`, or `clear` to stop saying |
| `--waiting-for KIND` | with `blocked`: `permission`, `question`, or `auth` |
| `--app NAME` | the agent's name, 1 to 32 letters, digits, and `-_.+`. Insulr keeps it until `clear` |
| `--title TEXT` | what it's working on, cut to 192 bytes |
| `--message TEXT` | what it said, cut to 2,048 bytes |
| `--message-field FIELD` | takes the message from this field of the JSON on standard input, and from `--message` when there's none |
| `--pane PANE` | its pane, when the command runs elsewhere |

## `insulr preferences`

| Command | What it does |
|---|---|
| `insulr preferences list` | prints the preferences as TOML |
| `insulr preferences get KEY` | prints one. An empty list or table isn't found |
| `insulr preferences set KEY VALUE` | changes one, at once in every window |
| `insulr preferences reset KEY` | gives one its default |
| `insulr preferences keys [SET]` | prints which [set of keys](/reference/shortcuts#sets-of-keys) the shortcuts have, `full`, `compact`, `prefix`, or `custom`, or gives them one |

`KEY` is a name from [Configuration](/reference/configuration), with dots into a table, as `layout.sidebar`. `VALUE` is TOML, such as `true`, `14`, or `["a", "b"]`, and text needs no quotes.

| Option | Which preferences |
|---|---|
| none | those of the profile the window shows |
| `--profile PROFILE` | those of that profile |
| `--app` | those [every profile shares](/reference/configuration), such as `shortcuts` and `tray_icon` |

`set` and `reset` refuse `agents_use_browser_panes` and `agents_use_app_panes`. Only you can change those, in Preferences.

```sh
insulr preferences set terminal_font 'JetBrains Mono 12'
insulr preferences set color teal --profile work
insulr preferences set usage_seconds 5 --app
```

## `insulr host`

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

A host is another machine whose terminals and workspaces you use from here, over one ssh connection. While its link is up, any program that runs as you on this machine can use its terminals and stored secrets.

| Command | What it does |
|---|---|
| [`insulr host list`](#insulr-host-list) | lists the hosts linked to before |
| [`insulr host connect`](#insulr-host-connect) | links to a machine |
| `insulr host open NAME` | opens an Insulr that shows the host's terminals and workspaces, and links first when needed. Its application, browser, and viewer panes run on this machine |
| `insulr host disconnect NAME` | ends the link. The terminals there keep running |
| [`insulr host install`](#insulr-host-install) | puts Insulr on a machine |
| `insulr host forget NAME` | ends the link and takes the host off the list |

### `insulr host list`

```sh
insulr host list [--json]
```

Prints a line for each host: its name here, what ssh calls it, the machine's own name, the version of its insulrd, and its link: `up`, `down`, or `ssh only` when the insulrd there doesn't answer. With `--json`, each has `name`, `destination`, `machine`, `version`, `link`, `up`, `agent` (whether your ssh agent reaches it), `since`, and `socket`.

### `insulr host connect`

```sh
insulr host connect DESTINATION [--name NAME]
```

Links to a machine that has `insulr` on its `PATH` or in `~/.local/bin`. Run it in a terminal, where ssh asks for what it needs. The link stays after the command returns.

| Argument or option | What it is |
|---|---|
| `DESTINATION` | a `Host` of your ssh configuration, `USER@MACHINE`, or a host linked to before |
| `--name NAME` | what to call it here, `DESTINATION` when left out |

### `insulr host install`

```sh
insulr host install DESTINATION
```

Puts `insulr` and `insulrd` in `~/.local/bin` on the machine, without root. It sends the first of these that runs there:

1. this computer's own, when the processor is the same
2. static ones built on this computer with [`make hosts`](/guide/install#for-other-machines)
3. a release's static ones, for x86_64 and aarch64, when this `insulr` is from a release. They're downloaded from insulr.dev, checked against the release's signature, and kept in `~/.cache/insulr/hosts/`

It replaces the ones already there, and says so when they were a newer version.

Where the machine runs systemd user services with a session bus, it installs insulrd's service there and turns lingering on, so that terminals outlive your last login. It says when that needs root. Without a session bus, insulrd runs while it's needed. To have the service, install the bus, such as `dbus-user-session` on Debian and Ubuntu, and run the command again.

## `insulr daemon`

| Command | What it does |
|---|---|
| `insulr daemon install` | installs insulrd as a systemd user service. `scripts/install.sh` runs it unless it's given `--no-service` |
| `insulr daemon start` | starts insulrd when it isn't running |
| `insulr daemon restart` | restarts insulrd, which reads [`config.toml`](/reference/configuration) and the profiles' and workspaces' files again |

`install` writes `insulrd.service` and `insulrd.socket` in `~/.local/share/systemd/user`, or uses a package's, and prints the command that shows the log, `journalctl --user -u insulrd`. It needs systemd's user manager on the session bus, and otherwise says what to install.

`restart` keeps the terminals running when insulrd runs as the service. Otherwise it ends them, so Insulr [asks you first](#when-insulr-asks-a-person), and has to be open.

Without the service, `start` runs insulrd until a minute after its last terminal and connection, and logs to `~/.local/state/insulr/machines/<machine>/insulrd.log`.

## `insulr script`

| Command | What it does |
|---|---|
| `insulr script usage-reporter` | prints a script that reports usage to Insulr, to install on a machine or in an image and start with `insulr-usage &` in a shell's startup file. [Resource usage](/guide/resources) shows it in use. `--machine` prints one that reports the whole machine, for a host's command in Preferences |
| `insulr script link` | the far end of a link, which `insulr host connect` runs over ssh. It prints a line of JSON and stays until ssh ends |

## `insulr debug`

`insulr debug info` prints what a bug report needs, as Copy Debug Info in the main menu copies it: the versions of Insulr, insulrd, GTK, libadwaita, VTE, WebKitGTK, the system, and systemd, the desktop, whether insulrd runs as the service, your shell, and the profile's terminal, browser, editor, and a few settings. It names no workspace, file, or secret. `--json` prints one object.
