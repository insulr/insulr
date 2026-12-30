<p align="center">
  <img src="https://insulr.dev/logo.svg" alt="Insulr's logo" width="128" height="128">
</p>

<h1 align="center">Insulr</h1>

Insulr is a desktop app for Linux that puts terminals, browsers, editors, and other apps side by side in one window. Split, stack, and arrange them as you like, and save the arrangement to open again. Each project can have its own workspace, with its tabs, directory, and secrets. What runs in the terminals keeps running when you close Insulr, and is back in its place when you open it again.

Insulr hasn't reached 1.0, so expect breaking changes: [Compatibility](https://insulr.dev/reference/compatibility) says what can change and when.

![A recording of Insulr's window. In one project, a terminal is split for git status and the README, a dev server starts, and its link opens in a browser stacked on the README. A coding agent starts on a dark theme for the site in a new column, and the browser moves to the tab's main pane, with the others beside it. A tab under that one shows the site in Chromium and Firefox. The agent asks about its edit, and the site turns dark in every browser once it has its answer. In a workspace on another machine, a terminal there and a local one below it each print their host's name, and a text editor from that machine opens beside them. The window switches to a profile named Work and then one named Writing, and ends on Insulr's logo, website, and repository](https://insulr.dev/screencast.svg)

## What Insulr does

- Panes for terminals, browsers, editors, and other apps, like Chrome or Firefox. Each workspace has its own browser logins, and a viewer shows Markdown, images, and PDFs.
- Any arrangement of panes. They split, stack, and move by keyboard or mouse. A tab lays them out in columns that scroll sideways, with a main pane, in a grid, or as you place them, and a layout saves it to open again.
- Terminals that outlive the window, as under tmux. They come back in the tabs and splits they were in.
- Shells elsewhere, over ssh or in a container or a Kubernetes pod, picked from a list.
- A workspace for each project, with its own tree of tabs. Its terminals start in the project's directory, with its variables and secrets.
- A mark on each AI agent that is working, done, or waiting for you. <kbd>Ctrl+Alt+N</kbd> goes to the next pane that needs you.
- Profiles that keep work apart from your own projects, each with its own workspaces, browser logins, and look.
- A command, `insulr`, that opens panes, reads terminals, and types into them.

The [guide](https://insulr.dev/guide/) covers each of these.

## Install

Insulr has packages for Debian 13, Ubuntu 26.04, Fedora 44 and 45, openSUSE Tumbleweed and Leap 16.1, Arch Linux, and systems built on them, and a flake for NixOS. This installs the packages:

```sh
curl -fsSL https://insulr.dev/install.sh | sh
```

Without curl:

```sh
wget -qO- https://insulr.dev/install.sh | sh
```

The script shows the commands for your system and asks before it runs them. They add Insulr's repository to your package manager, which then updates Insulr with everything else. On Arch Linux they install the AUR's package.

On NixOS with flakes turned on, this compiles Insulr and runs it without installing it:

```sh
nix run github:insulr/insulr
```

The [install page](https://insulr.dev/guide/install) has the flake's modules for NixOS and home-manager, the packages' commands to run yourself, and how to build Insulr from its source.

## Documentation

Start with [First steps](https://insulr.dev/guide/first-steps), a page of the [guide](https://insulr.dev/guide/). The [reference](https://insulr.dev/reference/shortcuts) has every keyboard shortcut, command, and setting. The pages are also in `docs/`.

## Issues

Report bugs and ask for features in the [issue tracker](https://github.com/insulr/insulr/issues). Pull requests aren't accepted for now. Report a security problem privately, as the [security policy](https://github.com/insulr/insulr/blob/main/SECURITY.md) says.

[Building and debugging](https://insulr.dev/development/) is for those who change Insulr, which is written in Rust with GTK 4 and libadwaita.

## License

Insulr is licensed under either of the [Apache License, Version 2.0](https://github.com/insulr/insulr/blob/main/LICENSE-APACHE) or the [MIT license](https://github.com/insulr/insulr/blob/main/LICENSE-MIT), at your option. The files in `crates/insulr-gtk/vendor/` keep their own projects' licenses.
