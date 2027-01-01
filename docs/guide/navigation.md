# Finding your way

You can get to any pane by typing a few letters of its name, by picking it from a picture of every tab, or by going back to the one you used last. You can also open a pane over the window for a moment, and stay where you are.

<AppDemo frame="expo" />

| Keys | What they open |
|---|---|
| <kbd>Ctrl+Alt+G</kbd> | [Go To](#go-to), which finds panes, workspaces, and profiles |
| <kbd>Ctrl+Shift+P</kbd> | the [command palette](#the-command-palette), which finds those and every command |
| <kbd>Ctrl+Alt+E</kbd> | the [expo](#the-expo), with every tab drawn small, as above |
| <kbd>Ctrl+Alt+P</kbd> | a [peek](#peeks), a new pane over the window |
| <kbd>Ctrl+?</kbd> | the main keys, for as long as you hold it. Tapped, it stays until <kbd>Escape</kbd> |

## Go To

<kbd>Ctrl+Alt+G</kbd> lists the panes, workspaces, and profiles you used last. Type to find one by name, in any window, and press <kbd>Enter</kbd> to go there. Beside the list is a picture of the pane picked, and <kbd>Shift+Enter</kbd> [previews](#previews) it.

Go To, the expo, and the [queue](/guide/notifications#the-queue) list the panes of the window's profile. <kbd>Ctrl+Alt+A</kbd>, or All profiles at the top, lists every profile's.

## The command palette

<kbd>Ctrl+Shift+P</kbd> finds every command by name, those without keys too, and shows the keys of the rest. <kbd>Ctrl+Enter</kbd> on a command gives it keys.

It also changes most [preferences](/guide/preferences) that are on or off, or one of a few choices, such as `Cursor shape: I-beam`. They change for the profile the window shows.

## The expo

<kbd>Ctrl+Alt+E</kbd> draws every open tab of the window small, with its panes. Click a pane to go to it, or pick one with the arrows and press <kbd>Enter</kbd>. <kbd>Space</kbd> [previews](#previews) it.

## Previews

A preview shows one of your panes over the window, so that you can answer an agent or glance at a page without leaving where you are. It's the pane itself, and you can type in it. <kbd>Shift+Enter</kbd> on a pane in Go To, the command palette, or the queue opens one.

| Keys | What they do |
|---|---|
| <kbd>Escape</kbd> | close it, and go back to the list |
| <kbd>Ctrl+Alt+Enter</kbd> | go to the pane |
| <kbd>Ctrl+Alt+M</kbd> | move the pane into the tab you're in, when both are in one workspace |

## Peeks

A peek is a new pane over the window, for a program you need for a moment, such as lazygit or a file manager. <kbd>Ctrl+Alt+P</kbd> opens a terminal in one, in the directory of the pane you're in. Hold the keys and press a letter for another kind of pane, [as for a split](/guide/panes#splitting), or for a [pane type of your own](/guide/panes#pane-types-of-your-own).

| Keys | What they do |
|---|---|
| <kbd>Escape</kbd> | hide it, with its program still running |
| <kbd>Ctrl+Alt+P</kbd> | show the one you hid last again. With a letter, show the last one of that kind, or open one if none is hidden |
| <kbd>Ctrl+Alt+M</kbd> | move it into the tab, as an ordinary pane |
| <kbd>Ctrl+Alt+S</kbd> | stack a terminal on it |
| <kbd>Ctrl+Alt+W</kbd> | close it, and end what runs in it |

It closes by itself when its program ends, unless the program failed.

A hidden peek belongs to the tab you opened it from, and closing that tab ends it, after asking. A button in the header bar lists every hidden peek. They keep running when Insulr closes, as [terminals](/panes/terminals#when-insulr-closes) do, except browsers.

To open one from a terminal or a script, add `--peek`:

```sh
insulr open terminal --peek -- htop
```

### Escape in a peek or preview

For a program that needs <kbd>Escape</kbd> itself, such as Claude Code or Vim, press <kbd>Ctrl+Alt+Shift+K</kbd>, or click the keyboard button in the bar at the top. Every key then goes to the program, until you press it again.

To have <kbd>Escape</kbd> always go to the program, set In a peek or preview: Escape to Goes to the pane, on the Shortcuts page of Preferences. <kbd>Ctrl+Alt+P</kbd> then hides a peek, and <kbd>Ctrl+Alt+W</kbd> closes either.

## Going back

| Keys | Go back to the last |
|---|---|
| <kbd>Alt+Shift+Space</kbd> | pane |
| <kbd>Ctrl+Shift+Space</kbd> | tab |
| <kbd>Ctrl+Alt+Space</kbd> | workspace |
| <kbd>Ctrl+Alt+Shift+Space</kbd> | profile |

These work as <kbd>Alt+Tab</kbd> does for windows. Keep the other keys held and press <kbd>Space</kbd> again to go further back, and let go to go there.

### Back and forward

<kbd>Alt+[</kbd> and <kbd>Alt+]</kbd> work as in a browser: back to the pane you were in before, in any tab or workspace of the window, and forward again. After the queue takes you to another workspace, <kbd>Alt+[</kbd> brings you back.

To use the side buttons of a mouse for it, turn on Mouse side buttons go back and forward, on a profile's Window page in Preferences. Over a browser or an application, they still go through its own pages.

## From GNOME's search

While Insulr is open, typing in GNOME Shell's Activities overview finds its panes and workspaces too. Find panes and workspaces in the Activities overview, on the General page of Preferences, turns this off.

If they don't show and you built Insulr for yourself, [Install](/guide/install#installing-for-yourself) has the command that adds it.
