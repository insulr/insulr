# Insulr: terminals, browsers and apps side by side in one window

Insulr is a desktop app for Linux that puts terminals, browsers, editors and other apps side by side in one window. Split, stack and arrange them as you like, and save the arrangement to open again. Each project can have its own workspace, with its tabs, directory and secrets. What runs in the terminals keeps running when you close Insulr, and is back in its place when you open it again.

Insulr hasn't reached 1.0, so expect breaking changes: [Compatibility](docs/reference/compatibility.md) says what can change and when.

![A recording of Insulr's window. In one project, a terminal is split for git status and the README, a dev server starts, and its link opens in a browser stacked on the README. A coding agent starts on a dark theme for the site in a new column, and the browser moves to the tab's main pane, with the others beside it. A tab under that one shows the site in Chromium and Firefox. The agent asks about its edit, and the site turns dark in every browser once it has its answer. In a workspace on another machine, a terminal there and a local one below it each print their host's name, and a text editor from that machine opens beside them. The window switches to a profile named Work and then one named Writing, and ends on Insulr's logo, website and repository](https://insulr.dev/screencast.svg)

## What Insulr does

- Panes for [terminals](docs/panes/terminals.md), [browsers](docs/panes/browsers.md) with each workspace's own logins, [viewers](docs/panes/viewers.md) for Markdown, images and PDFs, [editors](docs/panes/editors.md), and [other apps](docs/panes/applications.md), like Chrome or Firefox.
- Any arrangement of them. [Panes](docs/guide/panes.md) split, stack and move by keyboard or mouse. A [tab](docs/guide/tabs.md) lays them out in columns that scroll sideways, with a main pane, in a grid, or as you place them, and a [layout](docs/guide/layouts.md) saves it to open again.
- Terminals that outlive the window, as under tmux. They come back in the tabs and splits they were in.
- [Shells elsewhere](docs/panes/connections.md), over ssh or in a container or a Kubernetes pod, picked from a list.
- A [workspace](docs/guide/workspaces.md) for each project, with its own tree of tabs. Its terminals start in the project's directory, with its [variables and secrets](docs/guide/environment.md).
- A mark on each [AI agent](docs/automation/agents.md) that is working, done or waiting for you. <kbd>Ctrl+Alt+N</kbd> goes to the next pane that needs you.
- [Profiles](docs/guide/profiles.md) that keep work apart from your own projects, each with its own workspaces, browser logins and look.
- A command, [`insulr`](docs/automation/scripting.md), that opens panes, reads terminals and types into them.

## Install

There are packages for Debian 13, Ubuntu 26.04, Fedora 44 and 45, openSUSE Tumbleweed and Leap 16.1, and Arch Linux, and for systems built on them. This installs them:

```sh
curl -fsSL https://insulr.dev/install.sh | sh
```

Without curl:

```sh
wget -qO- https://insulr.dev/install.sh | sh
```

The script shows the commands for your system and asks before it runs them. They add Insulr's repository to your package manager, which then updates Insulr with everything else. On Arch Linux they install the AUR's package.

The [install page](docs/guide/install.md) has the commands to run yourself, the flake for NixOS and home-manager, and how to build Insulr from its source.

## Documentation

[insulr.dev](https://insulr.dev/guide/) has the manual, which is also in [`docs/`](docs/guide/index.md). Start with [First steps](docs/guide/first-steps.md). The reference has every [keyboard shortcut](docs/reference/shortcuts.md), [command](docs/reference/insulr.md) and [setting](docs/reference/configuration.md).

## Issues

Report bugs and ask for features in the [issue tracker](https://github.com/insulr/insulr/issues). Pull requests aren't accepted for now. Report a security problem privately, as the [security policy](SECURITY.md) says.

[Building and debugging](docs/development/index.md) is for those who change Insulr, which is written in Rust with GTK 4 and libadwaita.

## License

Insulr is licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option. The files in `crates/insulr-gtk/vendor/` keep their own projects' licenses.
