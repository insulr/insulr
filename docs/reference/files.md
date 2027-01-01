# Files and directories

Where Insulr's programs are, and where it keeps your settings, data, and logs. Installed for yourself, it writes only in your home directory and `$XDG_RUNTIME_DIR`.

| Directory | What's in it | Moved by |
|---|---|---|
| [`~/.config/insulr`](#configuration) | settings, workspaces, and layouts | `XDG_CONFIG_HOME` |
| [`~/.local/share/insulr`](#data) | browser profiles and stored secrets | `XDG_DATA_HOME` |
| [`~/.local/state/insulr`](#state) | history, logs, and crash reports | `XDG_STATE_HOME` |
| [`~/.cache/insulr`](#cache) | what can be made again | `XDG_CACHE_HOME` |
| [`$XDG_RUNTIME_DIR/insulr`](#runtime) | what lasts until you log out | `XDG_RUNTIME_DIR` |

Other accounts on the computer can't open the data, state, and runtime directories.

## Configuration

[Configuration files](/reference/configuration) describes these and their keys.

| Path in `~/.config/insulr` | What it is |
|---|---|
| `config.toml` | where secrets are kept |
| `gui.toml` | the shortcuts and other settings every profile shares |
| `gui.toml.bad` | a copy of a `gui.toml` that Insulr couldn't read |
| `profiles/<id>/profile.toml` | a profile's name |
| `profiles/<id>/gui.toml` | a profile's preferences |
| `profiles/<id>/connections.toml` | a profile's saved connections and connection sources |
| `workspaces/<name>.toml` | a workspace. Another profile's is `workspaces/<profile>/<name>.toml` |
| `layouts/<name>.toml` | a layout |
| `layouts/workspaces/<name>.toml` | a workspace's startup layout, and in `@host.toml` a Host view's |
| `<name>.v<N>` | a copy of a file from before a newer Insulr [changed its format](/reference/configuration#going-back-to-an-older-insulr) |

## Data

| Path in `~/.local/share/insulr` | What it is |
|---|---|
| `browser/<workspace>/` | the built-in browser's sign-ins and data for a workspace |
| `browser/@host/` | those for the Host view |
| `browser/profiles/<name>/` | those of a shared browser profile |
| `apps/<program>/<workspace>/` | the profile of Firefox, Chromium, VS Code, VSCodium, or Zed for a workspace. `<workspace>-2` and on are for more of them at once |
| `apps/<program>/host/` | that for the Host view |
| `apps/<program>/@profile/` | that for a whole Insulr profile |
| `profiles/<id>/` | the same `browser/` and `apps/` for every profile but the default one. It stays when the profile is deleted |
| `secrets/<workspace>.json`, `secrets/<profile>/` | stored secrets, when there's no keyring to [keep them in](/guide/environment) |

## State

| Path in `~/.local/state/insulr` | What it is |
|---|---|
| `machines/<host name>/windows.dev.insulr.Insulr.json` | the windows, tabs, and panes to open again |
| `machines/<host name>/notifications.jsonl` | the notification history: a week, and up to 200 for each profile. It has command names and what agents and programs said |
| `machines/<host name>/notifications-cursor.json` | how far the history has got |
| `machines/<host name>/insulrd.log` | insulrd's log, when it doesn't run as a service and `insulr daemon start` started it |
| `profiles/<id>/recent-connections.json` | the connections used last |
| `profiles/<id>/recent-programs.json` | the commands application panes ran last |
| `hosts/<name>.json` | the [hosts](/reference/insulr#insulr-host) you've connected to |
| `logs/<id>.log` | a terminal's [logged output](/panes/terminals) |
| `crashes/<program>-<time>-<pid>-<n>.txt` | crash reports, the newest 20 |
| `crashes/told` | which of those Insulr has told you about |

A debug build has files of its own: `windows.dev.insulr.Insulr.Devel.json`, `notifications.devel.jsonl`, `notifications-cursor.devel.json`, and `crashes/told.devel`.

Machines that share a home directory each have their own windows and notifications, under their host names. They share everything else, and they can have [different versions](/reference/configuration#going-back-to-an-older-insulr) of Insulr only with care.

## Cache

| Path in `~/.cache/insulr` | What it is |
|---|---|
| `backgrounds/<hash>-<blur>.png` | blurred copies of terminals' background images |
| `hosts/<version>/<processor>/insulr`, `insulrd` | programs that `insulr host install` downloaded for other machines |

## Runtime

| Path in `$XDG_RUNTIME_DIR/insulr` | What it is |
|---|---|
| `daemon.sock` | the socket that Insulr and `insulr` reach insulrd through |
| `sessions/<id>.env` | a terminal's variables, deleted as its shell starts |
| `terminals/<id>.json`, `terminals/<id>.screen` | the terminals insulrd keeps, and what they showed when it stopped |
| `choices/<id>` | what you chose after a connection failed in another terminal than the built-in one |
| `bin/<application id>/` | `xdg-open`, `insulr-browse`, and `insulr-edit`, for [workspaces' terminals](/reference/environment#pages-and-files) |
| `shell/<hash>/` | the scripts for [shell integration](/reference/environment#shell-integration): `start`, `bash/insulr.bash`, `zsh/.zshenv`, and `fish/vendor_conf.d/insulr.fish` |
| `nvim/<id>.sock` | the socket of an editor pane's Neovim |
| `screenshots/` | screenshots saved without a file name |
| `pasted/pasted-<date>-<time>.png` | pictures you pasted into a terminal, which got their paths |
| `apps/<id>.json`, `apps/<id>.sock` | the programs kept for application panes |
| `output/<id>.log` | the last megabyte an application pane's programs printed |
| `hosts/<name>/` | a [host's](/reference/insulr#insulr-host) link: its sockets and record |
| `reconnects/<id>.json`, `<id>.sock` | how a connection stands that Insulr makes again when it drops |
| `typing-<pid>` | the socket for synchronized input in Ghostty, Kitty, and Alacritty panes |
| `insulrd.lock`, `start.lock` | locks, so that one insulrd runs |
| `agent.sock` | the ssh agent for terminals opened from another machine |
| `icons/hicolor/scalable/` | Insulr's own icons, in `actions/` and `apps/` |
| `bus-insulr-wayland-<pid>-<n>` | the session bus for the Ghostty in a profile's panes |

These sockets are in `$XDG_RUNTIME_DIR` itself:

| Path | What connects to it |
|---|---|
| `insulr-apps-<application id>`, with dashes for the id's dots, and its `.lock` | programs started in terminals, to show in panes |
| `insulr-wayland-<id>` | the programs of an application pane |
| `insulr-wayland-<pid>-<n>` | the same, with Keep panes when Insulr closes off |

Without `XDG_RUNTIME_DIR`, Insulr uses `insulr-<uid>` in the temporary directory, which has to be yours and closed to others.

## Elsewhere

| Path | When |
|---|---|
| a `.env` file | you write a terminal's [variables](/guide/environment) to one. It's the only thing Insulr writes in a source directory |
| `~/.claude/skills/insulr/SKILL.md`, `~/.agents/skills/insulr/SKILL.md` | you run `insulr agent guide --install` |
| your Downloads directory | a page in a browser pane downloads a file |
| `insulr-fetched-<uid>/`, in the temporary directory | you <kbd>Ctrl</kbd>+click a path in a connection and [fetch a copy](/panes/connections) |
| a file you choose | you save a terminal's output, export from a viewer, or log with `insulr terminal log --file` |

## Installed for your user

`scripts/install.sh` puts these in `~/.local`. `make install` puts the same in its `PREFIX`, `/usr/local` by default, and a package in `/usr`.

| Path | What it is |
|---|---|
| `~/.local/bin/insulr` | the command, which opens the app |
| `~/.local/bin/insulr-app` | the app |
| `~/.local/bin/insulrd` | insulrd, which keeps terminals running |
| `~/.local/bin/insulr-keeper` | keeps application panes' programs running |
| `~/.local/lib/insulr/hosts/<processor>/insulr`, `insulrd` | programs for [other machines](/guide/install#for-other-machines), when they've been built |
| `~/.local/share/applications/dev.insulr.Insulr.desktop` | the desktop entry |
| `~/.local/share/metainfo/dev.insulr.Insulr.metainfo.xml` | the description for software centers |
| `~/.local/share/icons/hicolor/scalable/apps/dev.insulr.Insulr.svg`, `dev.insulr.Insulr.Devel.svg` | the icon, and a debug build's |
| `~/.local/share/icons/hicolor/symbolic/apps/dev.insulr.Insulr-symbolic.svg` | the symbolic icon |
| `~/.local/share/locale/<language>/LC_MESSAGES/insulr.mo` | a translation |
| `~/.local/share/man/man1/` | the manual pages: `insulr.1`, one for each command, such as `insulr-workspace-create.1`, and `insulrd.1` |
| `~/.local/share/bash-completion/completions/insulr` | completions for bash |
| `~/.local/share/zsh/site-functions/_insulr` | completions for zsh |
| `~/.local/share/fish/vendor_completions.d/insulr.fish` | completions for fish |
| `~/.local/share/licenses/insulr/` | `LICENSE-MIT`, `LICENSE-APACHE`, and `THIRD-PARTY-NOTICES` |
| `~/.local/share/systemd/user/insulrd.service`, `insulrd.socket` | [insulrd's service](#services), unless you gave `--no-service` or there's no systemd on the session bus |

With `BINDIR` set, the script puts the programs there.

GNOME Shell finds panes and workspaces in its search only with a file in the system's directories. The script prints the command that puts it there:

```sh
sudo install -Dm644 data/dev.insulr.Insulr.search-provider.ini /usr/local/share/gnome-shell/search-providers/dev.insulr.Insulr.search-provider.ini
```

`make install` puts it in `$(PREFIX)/share/gnome-shell/search-providers`, and the service's units in `$(PREFIX)/lib/systemd/user`.

## Services

| systemd user unit | What it is |
|---|---|
| `insulrd.socket` | starts insulrd when something first connects to it |
| `insulrd.service` | insulrd. `journalctl --user -u insulrd -f` shows its log, and restarting it leaves terminals running |
| `app-dev.insulr.Insulr-<id>.scope` | what runs in the terminal with that id, in `app-dev.insulr.Insulr.slice` |
| `app-insulr-<program>-<pid>.scope` | an application pane's program, in `app.slice` |

Without the service, Insulr runs insulrd itself, until Insulr has closed and the last terminal has ended.

## Removing everything

[Install](/guide/install) has the steps. Two things stay behind:

- the secrets of a workspace you deleted without `--everything`, if they're in a keyring. `secret-tool clear app insulr` removes every secret Insulr stored
- the files under [Elsewhere](#elsewhere)
