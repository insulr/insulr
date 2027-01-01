# Preferences

Preferences, in the main menu, holds Insulr's settings. Under Insulr in its sidebar are the pages that hold for every window and profile. Under Profiles is each [profile](/guide/profiles), with pages of its own along the bottom, which change that profile alone. It opens on the profile the window shows.

A change applies at once. Some apply only to panes you open afterwards, and say so.

To find a setting, press <kbd>Ctrl+F</kbd> and type a word of its name or description. The [command palette](/guide/navigation) also changes most settings that are on or off, or one of a few choices.

## Insulr's pages

General has these:

| Setting | What it does |
|---|---|
| Ask before quitting | Insulr asks each time you [quit](/guide/windows#closing-and-quitting) |
| Ask before changing a preference | the [command palette](/guide/navigation) asks before it changes one |
| Refresh every | how often [resource usage](/guide/resources) is read |
| Find panes and workspaces in the Activities overview | GNOME Shell's search finds them while Insulr is open |
| Count panes that need attention on Insulr's icon, Show Insulr in the tray | show the [queue](/guide/notifications#on-the-desktop) outside Insulr's window |
| Daemon settings, Settings directory | open the [configuration files](/reference/configuration) |

Shortcuts lists every [keyboard shortcut](/reference/shortcuts), to find and change. It also has a set of keys for compact keyboards, keys that [show or hide Insulr](/guide/windows#showing-and-hiding-insulr-from-anywhere) from any app, and what <kbd>Escape</kbd> does in a [peek or preview](/guide/navigation).

Prefix sets a key to press before others, as in tmux, and what each key after it does.

## A profile's pages

### Appearance

| Setting | What it does |
|---|---|
| Style | System, Light, or Dark, for the whole app. The top of the main menu has it too |
| Interface font | the font of everything but terminals and pages |
| Animations | System follows the desktop, which can ask for less motion. On and Off don't |

The colors and font of terminals are on the Terminals page, and gaps, borders, and opacity on the Window page.

### Window

| Group | Settings | More |
|---|---|---|
| Sidebars | Workspace list (which side it's on), Queue, Host usage, Insulr's name and logo, Tabs and workspaces, Tab list | [Workspaces](/guide/workspaces), [Tabs](/guide/tabs) |
| Header bar | Show: also in fullscreen, not in fullscreen, or only while the pointer is at the top edge | |
| Workspace tabs | Name new tabs | [Tabs](/guide/tabs) |
| Panes | Headers, Keep room for headers, Headers only at the top edge, Stack tabs, Mouse side buttons go back and forward, Focus follows the pointer | [Panes](/guide/panes) |
| Look, Focus, Motion | how panes look and move | [below](#how-panes-look-and-move) |
| Resource usage, Resource usage figures | where the figures of panes show, and which | [Resource usage](/guide/resources#figures-in-the-window) |
| Other hosts | other machines to show in the Host meter | [Resource usage](/guide/resources#other-machines) |

### Arrangements

| Group | Settings |
|---|---|
| New tabs | Arrangement: how a new tab lays out its panes |
| Tabs that scroll sideways | Columns (how many fit across), the widths <kbd>Alt+Shift+W</kbd> steps through, Edge markers, Wheel scrolls by column, Scroll sideways without Alt |
| Tabs with a main pane | Main pane (its side), Main pane's share |
| Tabs in a grid | Columns |
| Tabs arranged by hand | Even out panes, as they open and close |
| Splitting | the kinds of pane that split into another like themselves, rather than a terminal |

[Tabs](/guide/tabs) and [Panes](/guide/panes) explain them.

### Terminals

| Group | Settings |
|---|---|
| Terminals | Terminal ([which one runs](#picking-the-programs-that-panes-run)), Login shells, Shell integration, `TERM_PROGRAM` |
| Session | Keep panes when Insulr closes, End what's left when a terminal closes |
| Built-in terminal | Color scheme, Profile color in the background, Font, Scrollback, Cursor shape, Cursor blinking, Bell, Program background, Pane title, SIXEL images |
| Background | Background image, Image fit, Image opacity, Image blur |
| Typing, pasting, and copying | Ask before pasting, Strip $ and # prompts, Trim trailing whitespace, Press Enter after a secret, Let programs copy to the clipboard, Pass on the click that activates a pane, Synchronize Input reaches |
| Links, Triggers | patterns that make text a link, or that act when a line matches |

[Terminals](/panes/terminals) explains them. The Session settings apply to terminals you open afterwards.

Bell is Off to begin with. Mark marks the pane, as new output does, and Sound also plays the desktop's alert sound. Color schemes have dark and light colors, and follow the style. The copy button beside Color scheme makes one of your own from the one picked.

### Agents

What the profile shows of [AI agents](/automation/agents) in its terminals: Read agent status, the states to show and their colors, and where they show.

### Notifications

When Insulr tells you something, how, and how long it's kept. [Notifications](/guide/notifications#settings) lists the settings.

### Connections

The profile's [connection sources](/panes/connections), Reconnect dropped connections, and File links, which is what <kbd>Ctrl</kbd>+click on a file's path does in a connection pane.

### Browsers

| Group | Settings |
|---|---|
| Browsers | Browser ([which one runs](#picking-the-programs-that-panes-run)), Firefox and Chromium profile, Workspace terminals open pages in the workspace's browser, Workspace terminals have Insulr's xdg-open, Browse through a workspace's connection, Agents can use every browser pane |
| Built-in browser | Search engine, Tabs |
| Built-in browser profiles | the logins and cookies that workspaces share |

[Browsers](/panes/browsers) explains them.

### Apps

| Group | Settings | More |
|---|---|---|
| Viewer | Viewer, Markdown renderer, Smooth scrolling, Page width, Full width, Wrap long lines, Directories finding a file skips | [Viewers](/panes/viewers) |
| Editor | Editor, Editor data directory, Workspace terminals edit files in an editor pane | [Editors](/panes/editors) |
| Application panes | Stop a closed pane's program after, Terminals show the programs they start in panes, Programs from terminals use the clipboard without a window, New windows stack on their program's pane, Programs can take Insulr's shortcuts, X11 programs run in panes, Agents can take screenshots of every application pane | [Applications](/panes/applications) |
| Application launcher | the programs pinned in the launcher | [Applications](/panes/applications) |
| Pane types | kinds of pane of your own | [Panes](/guide/panes) |

## How panes look and move

These are on the profile's Window page:

| Setting | What it does | To begin with |
|---|---|---|
| Pane opacity, Header bar and sidebar opacity | below 100%, the desktop shows through | 100% |
| Blur behind the window | blurs the desktop where an opacity below 100% shows it. It needs GTK 4.24, and GNOME 51, KDE Plasma 6.7, or niri 26.04 | on |
| Blur behind dialogs | blurs the panes behind the palette, Go To, peeks, and dialogs | off |
| Gaps | the space between panes, in pixels. With none, a line parts them | 6 |
| Rounded corners | how round panes are, when there are gaps | 8 |
| Terminal padding | the space around a built-in terminal's text | 8 |
| Border | how wide the border around the active pane is | 2 |
| Gradient border | runs the border from the accent color into another | off |
| Glow | how far the active pane glows into the gaps | 0 |
| Border as the focus moves | glides from one pane to the other, fades, or moves at once | glides |
| Dim, Fade, and Desaturate unfocused panes | darken the other panes, turn them see-through, or take their color away | 0% |
| Animation speed | 200% takes half as long | 100% |
| Panes glide | panes slide to their new places as they open, close, and move | on |
| Stacks slide | the pane that comes to the front of a stack slides in | on |

## Picking the programs that panes run

| Kind of pane | Where | Choices |
|---|---|---|
| Terminal | Terminal, on the Terminals page | Built-in, Ghostty, Kitty, Alacritty, Other |
| Browser | Browser, on the Browsers page | Built-in, Firefox, Chromium, Other |
| Editor | Editor, on the Apps page | the editors you have installed, Other |
| Viewer | Viewer, on the Apps page | Built-in, Other |

Other takes a command. If the program isn't installed, Insulr says so and runs the built-in one, or for an editor, another that you have.

## Where the settings are kept

Each profile's are in `~/.config/insulr/profiles/<id>/gui.toml`, and those of Insulr's pages in `~/.config/insulr/gui.toml`. [Configuration files](/reference/configuration) lists every key, and `insulr preferences` changes them from a terminal:

```sh
insulr preferences                                  # those of the profile shown
insulr preferences set terminal_scrollback 10000
insulr preferences set theme light --profile work
insulr preferences reset terminal_scrollback
```

Quit Insulr before you edit these files by hand. While it runs, it writes over what you change in them. If it can't read one, it starts with the defaults and keeps the file beside it as `gui.toml.bad`.
