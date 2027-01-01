# Environment variables

The variables Insulr sets for the programs in its panes, and those it reads.

A pane's program gets the environment that Insulr was started with, except for the variables below and [those of another terminal](#left-out). The settings named here are a profile's, in Preferences, and a change to one applies to terminals opened after it.

## Set in panes

### Every pane

| Variable | What it holds |
|---|---|
| `INSULR_PANE` | the pane's number, which [`--pane`](/reference/insulr#what-the-commands-take) takes |
| `INSULR_APP_ID` | which Insulr the pane is in: `dev.insulr.Insulr`, or `dev.insulr.Insulr.Devel` for a debug build. `insulr` asks that one |

The commands that triggers and custom links run have them too, with `INSULR_TERMINAL` and `INSULR_WORKSPACE`.

### Terminals Insulr keeps

These are the terminals of a profile with Keep panes when Insulr closes on, as it is by default.

| Variable | What it holds |
|---|---|
| `INSULR_TERMINAL` | the terminal's id, which `--pane` takes. It stays the same when Insulr opens again, and a pane's number doesn't |
| `INSULR_TERMINAL_TOKEN` | says which terminal a command runs in, and so [which terminals it reaches](/automation/scripting#which-terminals-a-command-reaches): a random token, `@`, and the path of insulrd's socket |

### The built-in terminal

| Variable | Value |
|---|---|
| `TERM` | `xterm-256color` |
| `COLORTERM` | `truecolor` |
| `VTE_VERSION` | the version of VTE, the terminal widget Insulr uses, such as `8401` |
| `TERM_PROGRAM` | `insulr`, or what `TERM_PROGRAM` on the Terminals page says. Empty leaves it unset |
| `TERM_PROGRAM_VERSION` | Insulr's version, while `TERM_PROGRAM` is `insulr` |

Some programs draw images or print links only in terminals they know by `TERM_PROGRAM`. Naming one of those turns that on, whether Insulr can show it or not.

### Workspaces

| Variable | What it holds |
|---|---|
| `INSULR_WORKSPACE` | the workspace's key: its name, or in a profile other than the default one, `<profile>/<name>`. After a rename, only new terminals have the new one |
| the workspace's own | each [variable](/guide/environment) the pane was given |
| `SHELL` | `/bin/sh`, when Insulr was started without one |

A connection source's command has `INSULR_WORKSPACE` too. Panes in a Host view have none of these. There, a pane started in a directory has `PWD` set to it.

### Pages and files

These are set in a workspace's terminals and application panes. The scripts are in `$XDG_RUNTIME_DIR/insulr/bin/<application id>/`.

| Variable | What it does | Setting |
|---|---|---|
| `BROWSER` | names `insulr-browse`, which opens pages in the workspace with [`insulr open browser --reuse`](/reference/insulr#insulr-open-browser) | Workspace terminals open pages in the workspace's browser, on the Browsers page. On by default |
| `PATH` | starts with the directory, whose `xdg-open` does the same for web addresses and passes on everything else | Workspace terminals have Insulr's xdg-open, on the Browsers page. On by default |
| `EDITOR`, `VISUAL` | name `insulr-edit`, which runs [`insulr open editor --reuse --wait`](/reference/insulr#insulr-open-editor) | Workspace terminals edit files in an editor pane, on the Apps page. Off by default |

An `EDITOR` that your shell's startup files set wins over Insulr's.

### Programs that show in panes

Terminals have these while Terminals show the programs they start in panes, on the Apps page, is on, as it is by default. [`insulr open app --env`](/reference/insulr#insulr-open-app) prints them for one shell.

| Variable | In a terminal | In an application pane, and with `insulr open app --here` |
|---|---|---|
| `WAYLAND_DISPLAY` | `insulr-apps-dev-insulr-Insulr` | a socket of the pane's |
| `GDK_BACKEND` | `wayland,x11` | `wayland` |
| `QT_QPA_PLATFORM` | `wayland;xcb` | `wayland` |
| `SDL_VIDEODRIVER` | `wayland,x11` | `wayland` |
| `MOZ_ENABLE_WAYLAND` | `1` | `1` |
| `ELECTRON_OZONE_PLATFORM_HINT` | `auto` | `wayland` |
| `CLUTTER_BACKEND` | | `wayland` |
| `XDG_SESSION_TYPE` | | `wayland` |
| `DISPLAY` | the desktop's, so an X11 program opens on the desktop | the pane's own, `:32` or later, while [X11 programs run in panes](/panes/applications). Unset otherwise, and with `--here` |
| `WAYLAND_SOCKET` | | the program's connection to the pane, except for Ghostty and Kitty |

An application pane's program has no `XAUTHORITY` or `DESKTOP_STARTUP_ID`. It has an `XDG_ACTIVATION_TOKEN` only when it asks a running browser, editor, or Kitty for a new window in the pane. What you start in a Ghostty, Kitty, or Alacritty pane has the terminal's column.

### On another machine

| Variable | Where | What it holds |
|---|---|---|
| `SSH_AUTH_SOCK` | terminals opened there [with `--host`](/reference/insulr#on-another-machine) | `$XDG_RUNTIME_DIR/insulr/agent.sock`, which leads to the ssh agent of the newest login that brought one |
| `PULSE_SERVER` | [applications opened through a connection](/panes/connections) whose source has `sound` | the way to this computer's sound server |

### Shell integration

To load its [shell integration](/panes/terminals), the built-in terminal sets one variable as a shell starts, and puts it back before any of your startup files runs:

| Shell | Variable | Your value is kept meanwhile in |
|---|---|---|
| bash | `ENV` | `INSULR_SAVED_ENV` |
| zsh | `ZDOTDIR` | `INSULR_SAVED_ZDOTDIR` |
| fish | `XDG_DATA_DIRS` | `INSULR_SAVED_XDG_DATA_DIRS` |

bash starts with `--posix` and leaves that mode at once. With `POSIXLY_CORRECT` set, it starts without the integration. In your shell, the integration then changes `PROMPT_COMMAND`, `PS1`, and `PS0` in bash, or the hook arrays and `PS1` in zsh, and adds `__insulr_status` and `__insulr_last`.

### Left out

Insulr drops these from its own environment, so that its panes don't take themselves for the terminal you started it from:

- `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `TERM_SESSION_ID`, `TMUX`, `TMUX_PANE`, and `STY`
- those that start with `KITTY_`, `GHOSTTY_`, `WEZTERM_`, `ITERM_`, `KONSOLE_`, or `ZELLIJ`
- another Insulr's `INSULR_PANE`, `INSULR_TERMINAL`, `INSULR_TERMINAL_TOKEN`, `INSULR_WORKSPACE`, and `INSULR_APP_ID`

## Set by you, for one program

A program with windows that you start in a terminal reads these from its environment, or from that of the shell or script that started it:

| Variable | Value | What it does |
|---|---|---|
| `INSULR_OPEN_PLACE` | `tab`, `window`, `right`, `down`, `left`, `up`, or `auto` | where its pane opens. To the right of the terminal by default |
| `INSULR_OPEN_NAME` | a name | names the pane |
| `INSULR_OPEN_FOCUS` | `yes` or `no` | whether the pane takes the focus |
| `INSULR_OPEN_LABELS` | `KEY=VALUE` lines | gives the pane [labels](/reference/insulr#insulr-pane-label) |

```sh
INSULR_OPEN_PLACE=down INSULR_OPEN_NAME=Plot python plot.py
```

Chromium and Electron programs overwrite the environment they start with. For those, use [`insulr open app --here`](/reference/insulr#insulr-open-app), which has an option for each.

## Read by Insulr

Set these before Insulr starts, or on an `insulr` command.

| Variable | What for |
|---|---|
| `INSULR_HOST` | the [host](/reference/insulr#on-another-machine) that commands act on, as `--host`. [Experimental](/reference/compatibility#experimental) |
| `INSULR_PANE`, `INSULR_TERMINAL`, `INSULR_TERMINAL_TOKEN`, `INSULR_WORKSPACE`, `INSULR_APP_ID` | where a command was run, as above |
| `INSULR_SOCKET` | the absolute path of insulrd's socket, in place of `$XDG_RUNTIME_DIR/insulr/daemon.sock` |
| `INSULR_LOG` | [what's logged](/development/#logging), such as `debug` |
| `NO_COLOR` | `insulr` prints JSON without colors |
| `SSH_CONNECTION` | the address a pane shows while its terminal has the size of an `insulr terminal attach` run over ssh |
| `LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG` | the language of Insulr's windows. What `insulr` prints is in English |
| `VISUAL`, `EDITOR` | the editor that editor panes run until you pick one in Preferences |
| `SHELL` | the shell that terminals run, `/bin/bash` without it, or `/bin/sh` for [`insulr workspace shell`](/reference/insulr#insulr-workspace-shell) |
| `GH_TOKEN`, `GITHUB_TOKEN` | the token that a viewer's Render with GitHub sends, for 5,000 renders an hour and not 60. Without either, Insulr asks the GitHub CLI for one |
| `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME`, `XDG_RUNTIME_DIR` | where Insulr's [directories](/reference/files) are, as absolute paths |
| `HOME` | your home directory |

insulrd reads `JOURNAL_STREAM`, `NOTIFY_SOCKET`, and `FDSTORE`, which systemd sets for its service.

These change how application panes draw, to find what's wrong with them. [Any release can change them](/reference/compatibility#outside-the-promise).

| Variable | What it does |
|---|---|
| `INSULR_COMPOSITOR_RENDER_NODE` | the path of the graphics device that programs draw with |
| `INSULR_COMPOSITOR_NO_DMABUF` | when set, programs share their windows through memory, and not dmabufs |
| `INSULR_COMPOSITOR_LOCAL_POPUPS` | when set, a program's menus stay within its pane |
