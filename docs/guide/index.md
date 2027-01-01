# What is Insulr

Insulr is a desktop app for Linux that shows terminals, browsers, editors, and other apps as panes in one window, arranged as you like. Workspaces keep each project's tabs, directory, and environment variables together.

It suits you if your work is spread over a few shells, a dev server, a browser, and perhaps an [AI agent](/automation/agents) or two, and more so if you have several projects at once.

---

Install it on Debian, Ubuntu, Fedora, openSUSE, and Arch Linux with:

```sh
curl -fsSL https://insulr.dev/install.sh | sh
```

For NixOS there's a flake. The [Install page](/guide/install) has it, and the other ways to install Insulr.

## Tabs and panes

A [tab](/guide/tabs) holds one [pane](/guide/panes) or several, which you split, move, resize, maximize, and stack. New tabs scroll sideways: each split to the right adds a column, and the tab scrolls to it. A tab can also lay its panes out in a grid, with a main pane, or as you place them. A [layout](/guide/layouts) saves a tab to open again.

There are six kinds of pane:

| Kind | What it shows |
|---|---|
| [Terminal](/panes/terminals) | a shell in the workspace's directory, with its variables |
| [Browser](/panes/browsers) | web pages, with the workspace's own cookies and logins |
| [Application](/panes/applications) | the windows of another program, such as Firefox |
| [Viewer](/panes/viewers) | a Markdown or CSV file, an image, a video, or a PDF, shown again as the file changes |
| [Editor](/panes/editors) | a text editor, such as Neovim or VS Code |
| [Connection](/panes/connections) | a shell on another machine, in a container, or in a Kubernetes pod |

You can pick [other programs](/guide/preferences) for some of them, such as Ghostty for terminals or Firefox for browsers.

## Workspaces

A [workspace](/guide/workspaces) is a name, a directory its terminals start in, and the [variables and secrets](/guide/environment) they get. The sidebar lists them, and picking one shows its own tabs, as a tree beside the panes. Its terminals can also [connect somewhere](/guide/workspaces#terminals-that-connect-elsewhere), such as to a machine over ssh, instead of opening a shell on this computer.

Host, at the top of the sidebar, is for terminals and browsers that belong to no project.

A workspace doesn't isolate anything. Its programs run on this computer as you, with your files and your network, as they do in any terminal.

## Profiles and windows

A [profile](/guide/profiles) keeps a set of workspaces and preferences apart from the others, such as one for work and one for your own projects. Insulr starts with one, Default.

You can open several [windows](/guide/windows), and each shows any workspace, with tabs of its own.

## What keeps running

Your terminals keep running when you close Insulr, or if it crashes, as they do under tmux. The next time you start it, they're back in the tabs and splits they were in, and so are viewers and application panes. Browser panes don't come back. Closing a pane, a tab, or one window of several ends what runs in it.

## Where to go next

- [Install](/guide/install) Insulr, then take your [first steps](/guide/first-steps).
- [Common questions](/guide/faq) says how Insulr compares with a tiling window manager, and what it keeps and sends.
- [Finding your way](/guide/navigation) has the command palette and the other ways to get to a pane.
- [Agents](/automation/agents) and [Scripting](/automation/scripting) are about driving Insulr from other programs.
