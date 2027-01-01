# Tabs

A tab holds one or more [panes](/guide/panes) of a workspace. Each workspace has its own tabs, and lists them in a sidebar on the right, where one tab can be under another.

<AppDemo name="tabs" />

## Opening tabs

| Keys | Where the tab goes |
|---|---|
| <kbd>Ctrl+Shift+T</kbd> | last |
| <kbd>Ctrl+Shift+&gt;</kbd> | under the tab you're in |
| <kbd>Ctrl+Shift+&lt;</kbd> | beside the tab you're in |

Let go of the keys for a terminal, or hold <kbd>Ctrl+Shift</kbd> and press a letter for another kind of pane, [as for a split](/guide/panes#splitting). <kbd>Ctrl+Shift+B</kbd> opens a browser in a new tab.

With the mouse, use the new tab button in the header bar, or New tab at the foot of the tab sidebar. Hold or right-click the first, or open the menu of the second, for the other kinds of pane and your [layouts](/guide/layouts).

A new tab asks for its name. Press <kbd>Enter</kbd> to have it [named after its pane](#naming-tabs).

## Moving between tabs

| Keys | Where they go |
|---|---|
| <kbd>Ctrl+PgUp</kbd>, <kbd>Ctrl+PgDn</kbd> | the previous or the next tab |
| <kbd>Ctrl+Shift+1</kbd> to <kbd>Ctrl+Shift+9</kbd> | the first nine tabs. Holding <kbd>Ctrl+Shift</kbd> numbers them |
| <kbd>Ctrl+Shift+Space</kbd> | the tab you used last |

## The tab sidebar

<kbd>Shift+F9</kbd>, or the button at its end of the header bar, hides the sidebar and shows it again. While it's hidden, point at that button to see it over the panes. Drag its edge to resize it.

A tab goes under another when you open it there, or when you move a pane out of that tab into one of its own. Drag a tab to move it, with those under it: onto the middle of another tab to put it under that one, or onto the top or bottom edge to put it beside it. <kbd>Alt+Shift+PgUp</kbd> and <kbd>Alt+Shift+PgDn</kbd> move the tab you're in up or down.

Right-click a tab for its menu, or press <kbd>Alt+Shift+T</kbd> for that of the tab you're in.

Tab list, on a profile's Window page in Preferences, puts the sidebar on the left, or lists the tabs in a bar along the top. The bar shows once there are two tabs.

### Tabs and workspaces

Tabs and workspaces, on the same page, can put the tabs in the workspace sidebar instead:

| Setting | Where tabs are listed |
|---|---|
| Apart | in a list of their own. This is the default |
| Grouped | under each open workspace, with a button that folds them away |
| Mixed | under the workspaces, those of every open workspace in one tree, each with its workspace's icon. You can put a tab under one of another workspace |

In Grouped and Mixed, <kbd>Ctrl+PgUp</kbd> and <kbd>Ctrl+PgDn</kbd> go on into the tabs of the other workspaces. Workspaces without open tabs are folded into a row such as "3 unused".

## Naming tabs

Double-click a tab, or press <kbd>F2</kbd>, to rename it. A tab without a name of its own has its active pane's title, and an empty name goes back to that.

A name can have parts that follow the tab's active pane, such as `api: ${branch}`. `${title}` is the pane's title, and [Terminals](/panes/terminals#titles-and-names) lists the others.

To stop new tabs from asking for a name, turn off Name new tabs, on a profile's Window page in Preferences.

Color, in a tab's menu, marks the tab with a color, such as red for one on a production machine. Names and colors are kept when Insulr closes, and in [layouts](/guide/layouts).

## What a tab shows about its panes

After its name, a tab has marks for what goes on in its panes, the most urgent first: an [agent](/automation/agents) that needs you, has failed, is done, or is working, and a program's [progress](/panes/terminals#progress). A number says how many panes a mark is for. Point at the marks for all of them in words.

A tab's name is bold while a terminal in it has [new output](/guide/notifications) you haven't seen. A tab with a [maximized pane](/guide/panes#maximizing) has an icon that brings back the panes it hides.

## Arranging panes

Each tab arranges its panes one of six ways. Hold <kbd>Alt+Shift+A</kbd> and press a letter, or click the arrange button in the header bar, beside the split buttons:

| Arrangement | Letter | Where its panes go |
|---|---|---|
| Scroll Sideways | <kbd>S</kbd> | in [columns](#tabs-that-scroll-sideways), which scroll when they don't fit. New tabs start this way |
| Main and Stack | <kbd>M</kbd> | one main pane, and the others share the rest of the tab |
| Main and Deck | <kbd>D</kbd> | one main pane, and the others in a [stack](/guide/panes#stacks) beside it |
| Grid | <kbd>G</kbd> | in rows, each pane as large as the others |
| Monocle | <kbd>O</kbd> | all in one stack, which fills the tab |
| Manual | <kbd>F</kbd> | where you split and drag them |

Tap <kbd>Alt+Shift+A</kbd> to go back to the arrangement the tab had before. Arrange, in a tab's menu, has them too. Arrangement, on a profile's Arrangements page in Preferences, sets how new tabs start, and the rest of the page has the settings of each.

In Main and Stack, Main and Deck, Grid, and Monocle, the tab places its panes for you: a new pane goes after the one you're in, and the others make room.

| To | Do this |
|---|---|
| make a pane the main one | swap it with the main pane: drop it on the middle, or tap <kbd>Alt+Shift</kbd> and an arrow |
| move the main pane to another side | press <kbd>Alt+Shift+R</kbd>, or press an arrow while you hold <kbd>Alt+Shift+A</kbd> |
| resize the main pane | drag its divider, or press <kbd>Alt+Shift+W</kbd> for a third, half, or two thirds of the tab |
| have up to four main panes, or set a grid's columns | click the arrange button, which has them under the arrangements |
| move every pane along one place, in Grid and Monocle | press <kbd>Alt+Shift+R</kbd> |

Dropping a pane on the side of another, or dragging any other divider, makes the tab Manual, with its panes where they are. Pick the arrangement again to go back.

## Tabs that scroll sideways

New tabs lay their panes out in columns, two across at first. Splitting to the right adds a column beside the one you're in, and splitting down splits that column. When the columns don't fit, the tab scrolls to the pane you go to.

To scroll by hand, scroll sideways on a touchpad, or turn the mouse wheel with <kbd>Alt</kbd> or <kbd>Shift</kbd> held. A scrollbar shows while you point at the bottom edge of the window. If you type while the pane you're in is out of sight, the tab scrolls back to it.

| To | Do this |
|---|---|
| step a column through a third, half, two thirds, and all of the tab | press <kbd>Alt+Shift+W</kbd> |
| resize a column | drag the gap beside it, or hold <kbd>Alt+Shift+S</kbd> and press <kbd>←</kbd> or <kbd>→</kbd> |
| give it the width of a new column | double-click the gap after it |
| fit every column in the tab | tap <kbd>Alt+Shift+S</kbd> |
| change how many fit across this tab | click the arrange button and set Columns across |

A bar down the side of the tab means there are more columns that way. A number on it counts their panes, and it carries the marks of those that need you.

The Arrangements page in Preferences has the profile's settings for these tabs:

| Setting | What it does |
|---|---|
| Columns | how many fit across, 2 to begin with |
| Widths | those that <kbd>Alt+Shift+W</kbd> steps through |
| Edge markers | the bars at the sides. Off, the edge of the next column shows there, and clicking it goes to that column |
| Wheel scrolls by column | each click of the wheel moves one column |
| Scroll sideways without Alt | off, scrolling sideways goes to the pane under the pointer, and only scrolling with <kbd>Alt</kbd> held moves the tab |

## Popping a tab out to a window

Pop Out to a Window, in a tab's menu, shows its panes in a window of their own, so that you can share only that window in a video call. For one pane, use Move in its ⋮ menu.

The tab stays in its list and says where its panes went. Put Back, or closing the window, returns them.

Move to New Window, in a tab's menu, is for good. [Windows](/guide/windows) has more on using several.

## Closing tabs

Click the close button on the tab, or close its last pane. This ends what runs in its panes, and Insulr [asks first](/guide/panes#closing-panes) when something is running. The tabs under it move up a level.
