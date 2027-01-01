# Common questions

How Insulr compares with a window manager, what it keeps and sends, and what it doesn't do.

## Why not use a tiling window manager?

You may be better off with one. Sway, Hyprland, niri, and others tile every program you run. If a workspace there for each project suits you, Insulr may not add much.

Insulr is a window on the desktop you already have, and what it adds is about the project:

- A [workspace](/guide/workspaces) has a directory, and [variables and secrets](/guide/environment) that its terminals start with.
- Two projects can be signed in to one site as different people, as each workspace's [browser panes](/panes/browsers) have their own cookies.
- [Terminals](/panes/terminals) keep running when the window closes, and come back in their places.
- A [queue](/guide/notifications) lists the panes that need you, and [scripts](/automation/scripting) and [agents](/automation/agents) can open panes, read them, and type into them.

You can use both. To a window manager, Insulr is a window like any other.

## Does it isolate my projects from each other?

No. A workspace's programs run on this computer as you, and see the same files, network, and ports as the rest of your desktop. Workspaces keep variables, browser logins, and tabs apart. To run something in a container, in a virtual machine, or on another computer, use a [connection](/panes/connections).

## Why is it only for Linux?

Much of Insulr is built on parts of Linux that other systems don't have, such as Wayland, for running other programs in panes. A [connection pane](/panes/connections) can still open a shell over ssh on a machine that runs something else.

## Why is there no Flatpak?

A Flatpak runs in a sandbox, and Insulr's work is outside one: it runs your own shell with your tools and dotfiles, starts the programs installed on your computer, and reads what runs in each pane. [Install](/guide/install) has the packages there are.

## Does it collect anything about me?

No. Insulr has no telemetry and no accounts, and it doesn't look for updates. When it crashes, it leaves a report in a file on your computer, and sends it nowhere.

## What does it use the network for?

What you run in a terminal or an application pane uses the network as it would anywhere else. Insulr itself uses it for these:

| What | Where it goes |
|---|---|
| A browser pane | the pages you open, and for words typed in its address bar, the search engine picked in Preferences, Google to begin with |
| A Markdown file in a viewer | the servers of the remote images in it |
| Render with GitHub, in a [viewer](/panes/viewers) | GitHub, which gets the file's text, and your GitHub token if there is one. It's off unless you turn it on |
| [`insulr host install`](/reference/insulr) | the other machine, and insulr.dev when it has to fetch programs for it |
| Connections and other machines you've added | wherever their commands go, such as over ssh |

## Where are my secrets kept?

In your desktop keyring, such as GNOME Keyring or KWallet. Without one, they're in `~/.local/share/insulr/secrets/`, as plain text in files only you can read. Insulr never shows a stored secret again, but any program in a terminal that gets one can read it. [Environment](/guide/environment) says more.

## Which files have my commands and agents' messages in them?

Mainly these, and Insulr sends them nowhere:

| Path | What it has |
|---|---|
| `~/.local/state/insulr/machines/<host name>/notifications.jsonl` | the [notification history](/guide/notifications): a week of the commands that finished, what agents said, and the last lines of programs that failed |
| `~/.local/state/insulr/profiles/<id>/` | the connections and application panes' commands used last |
| `~/.local/state/insulr/logs/` | the output of terminals you chose to log |
| `~/.config/insulr/layouts/` | the commands in layouts you saved |
| `$XDG_RUNTIME_DIR/insulr/` | the commands of running terminals, and what terminals and programs printed. It's cleared when you log out, unless your user has lingering on |

Your shell and your agents keep histories of their own, which Insulr leaves alone. [Files and directories](/reference/files) lists everything Insulr writes.

## Which languages does it have?

Insulr's windows show in your desktop's language when Insulr has a translation into it, and in English otherwise. The command palette also finds a command by its English name. The `insulr` command, its manual pages, and these docs are in English.

The translations were made by a machine. When one is wrong or reads badly, say so in the [issue tracker](https://github.com/insulr/insulr/issues). [Translations](/development/translations) has what to put in it.

## What if Insulr doesn't do what I need?

It may already. The command palette, <kbd>Ctrl+Shift+P</kbd>, finds every command by name, and [Preferences](/guide/preferences) has more than what's on to begin with. You can [script](/automation/scripting) much of the rest with `insulr`.

If it can't, ask for it in the [issue tracker](https://github.com/insulr/insulr/issues), and say what you're trying to do.
