# First steps

From starting Insulr to a workspace with a few panes and tabs. Start it from your applications, or run `insulr`.

<AppDemo name="tour" />

## The setup

The first time, Insulr asks how it should look and work:

| Step | What you pick |
|---|---|
| Look | light or dark, animations, and the terminals' colors and font |
| Keys | a [set of keys](/reference/shortcuts) for a full or a compact keyboard, or a prefix as in tmux |
| Layout | how a tab arranges its panes, and where tabs are listed |
| Programs | the terminal, browser, and editor, from those you have |
| Agents | what Insulr shows of AI agents in your terminals |

Each step starts with Insulr's own choice, so you can skip any of them or close the setup. Set Up Insulr, in the main menu, opens it again, and [Preferences](/guide/preferences) has all of it and more.

The setup ends with the offer of a tour, a card in the corner that shows you around while you work. <kbd>Escape</kbd> puts it away, and Tour, in the main menu, starts it again.

## Around the window

- The sidebar on the left lists Host and your workspaces. Host is for terminals and browsers that belong to no project, and Insulr starts there. <kbd>F9</kbd> makes the sidebar compact, then hides it.
- The tab sidebar on the right lists the tabs of the workspace shown. <kbd>Shift+F9</kbd> hides it.
- The header bar has buttons to open a tab, split the pane, arrange the tab's panes, and find text. At its end are the bell, which opens the [queue](/guide/notifications) of panes that need you, the [profile](/guide/profiles) menu, and the main menu.

## Make a workspace

1. Click + at the top of the sidebar, then New Workspace… in its menu.
2. Give it a name, and choose the project's directory as its Source directory.
3. Click Create.

The workspace opens on a terminal in that directory. <kbd>Ctrl+Alt+1</kbd> to <kbd>Ctrl+Alt+9</kbd> go to the workspaces in the sidebar's order, and <kbd>Ctrl+Alt+0</kbd> to Host. [Workspaces](/guide/workspaces) has everything else you can set, such as [variables and secrets](/guide/environment) for its terminals.

## Split panes

<kbd>Ctrl+Alt+R</kbd> splits the pane to the right, and <kbd>Ctrl+Alt+D</kbd> down. Let go of the keys for a terminal, or hold <kbd>Ctrl+Alt</kbd> and press a letter for another kind of pane:

| Letter | Kind |
|---|---|
| <kbd>B</kbd> | browser |
| <kbd>A</kbd> | application |
| <kbd>V</kbd> | viewer |
| <kbd>E</kbd> | editor |
| <kbd>C</kbd> | connection |

<kbd>Escape</kbd> cancels. With the mouse, the split buttons in the header bar open a terminal, and offer the other kinds when you hold them or right-click them.

Each pane has a number in its header:

| Keys | What they do |
|---|---|
| <kbd>Alt+1</kbd> to <kbd>Alt+9</kbd> | go to the pane with that number |
| <kbd>Alt</kbd> and an arrow | go to the pane that way |
| <kbd>Alt+Shift</kbd> and an arrow | move the pane that way |
| <kbd>Ctrl+Shift+X</kbd> | maximize the pane, or restore it |
| <kbd>Ctrl+Shift+W</kbd> | close the pane |

A split to the right adds a column, and the tab scrolls sideways when the columns don't fit. <kbd>Alt+Shift+A</kbd>, held, offers other arrangements, such as a grid. [Panes](/guide/panes) and [Tabs](/guide/tabs) say more.

## Open tabs

<kbd>Ctrl+Shift+T</kbd> opens a tab, and takes the same letters while you hold <kbd>Ctrl+Shift</kbd>. Type a name for it, or press <kbd>Enter</kbd> to have it named after what runs in it. <kbd>Ctrl+PgUp</kbd> and <kbd>Ctrl+PgDn</kbd> go to the previous and the next tab.

## Find anything

| Keys | What they open |
|---|---|
| <kbd>Ctrl+Shift+P</kbd> | the command palette, which finds every command by its name |
| <kbd>Ctrl+Alt+G</kbd> | Go To, which finds any pane, workspace, or profile |
| <kbd>Ctrl+Alt+E</kbd> | the expo, with every tab drawn small |
| <kbd>Ctrl+?</kbd> | the main keys, for as long as you hold it. Tapped, it stays until <kbd>Escape</kbd> |

[Finding your way](/guide/navigation) describes them, and [Keyboard shortcuts](/reference/shortcuts) lists every key.

## Close Insulr

<kbd>Ctrl+Shift+Q</kbd> quits. Your terminals keep running, and they're back in their places when you start Insulr again, with the viewers and application panes. Browser panes don't come back.

Closing a pane or a tab does end what runs in it, and so does closing one window while others are open. Insulr asks first when something is still running.
