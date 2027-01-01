# Panes

A pane is one terminal, browser, application, viewer, editor, or connection in a [tab](/guide/tabs). A tab can show several, side by side and one above another, or stacked in one place.

<AppDemo frame="grid" />

## Splitting

<kbd>Ctrl+Alt+R</kbd> opens a pane to the right of the one you're in, and <kbd>Ctrl+Alt+D</kbd> opens one below it. Let go of the keys for a terminal, or hold <kbd>Ctrl+Alt</kbd> and press a letter for another kind:

| Letter | Kind of pane |
|---|---|
| <kbd>T</kbd> | [terminal](/panes/terminals) |
| <kbd>B</kbd> | [browser](/panes/browsers) |
| <kbd>A</kbd> | [application](/panes/applications) |
| <kbd>V</kbd> | [viewer](/panes/viewers) |
| <kbd>E</kbd> | [editor](/panes/editors) |
| <kbd>C</kbd> | [connection](/panes/connections) |
| <kbd>L</kbd> | a terminal on this computer, in a workspace whose terminals [connect elsewhere](/guide/workspaces#terminals-that-connect-elsewhere) |

While you hold the keys, a card shows where the pane will go. Press <kbd>R</kbd> or <kbd>D</kbd> again to split that one too: <kbd>Ctrl+Alt+D</kbd>, <kbd>D</kbd> makes a column of three terminals. <kbd>Escape</kbd> cancels.

With the mouse, the split buttons in the header bar open a terminal, and offer the other kinds when you hold them or right-click them. The split button in a pane's own header has every kind and every side.

A new terminal, viewer, or editor starts in the directory of the pane it was split from. Where the pane goes also depends on the tab's [arrangement](/guide/tabs#arranging-panes). In a new tab, a split to the right adds a column, and the tab scrolls sideways when the columns don't fit.

A split of a connection connects to the same place, unless you pick a kind. Splitting, on a profile's Arrangements page in Preferences, has other kinds of pane do the same, such as a browser that opens another at the same page.

## Moving between panes

Click a pane, or use the keys. Panes are numbered from left to right and top to bottom, and each has its number in its header.

| Keys | Where they go |
|---|---|
| <kbd>Alt</kbd> and an arrow, or <kbd>Alt</kbd> and <kbd>H</kbd>, <kbd>J</kbd>, <kbd>K</kbd>, or <kbd>L</kbd> | the pane that way |
| <kbd>Alt+1</kbd> to <kbd>Alt+9</kbd> | the pane with that number |
| <kbd>Ctrl+Tab</kbd>, <kbd>Ctrl+Shift+Tab</kbd> | the next or the previous pane. Application panes keep these keys for their program |
| <kbd>Alt+Shift+Space</kbd> | the pane you used last |

To have the pane under the pointer take the focus without a click, turn on Focus follows the pointer, on a profile's Window page in Preferences. [Finding your way](/guide/navigation) has the ways to a pane in another tab or workspace.

## Moving panes

Drag a pane by its header:

| Drop it on | What happens |
|---|---|
| the edge of another pane | it moves there |
| the middle of another pane | the two swap |
| the header of another pane | it's [stacked](#stacks) on that pane |
| a tab | it joins that tab. Wait over the tab, and it opens so that you can pick a place in it |
| a place with no window | it gets a window of its own |

A pane stays in its workspace, so it can only join that workspace's tabs.

From the keyboard, tap <kbd>Alt+Shift</kbd> and an arrow to swap the pane with the one that way. Hold them instead to choose its place on a card, and let go to put it there:

| Key | What it does |
|---|---|
| arrows | pick the middle or an edge of another pane |
| <kbd>PgUp</kbd>, <kbd>PgDn</kbd> | show another tab |
| <kbd>T</kbd> | give it a tab of its own |
| <kbd>S</kbd> | stack it on the pane shown |
| <kbd>A</kbd> | take a pane out of its stack, or move the whole stack |
| <kbd>Escape</kbd> | leave it where it was |

Move, in a pane's ⋮ menu, puts it in a new tab or a new window. Pop Out to a Window, there too, is for [sharing it in a video call](/guide/tabs#popping-a-tab-out-to-a-window).

<kbd>Alt+Shift+R</kbd> turns all of a tab's panes a quarter turn, so that those side by side end up one above the other, and the tab stops scrolling sideways. Rotate This Tab Anticlockwise, under Layout in a pane's ⋮ menu, turns them the other way.

## Resizing panes

Drag the divider between two panes, or double-click it to give the panes of that row or column equal shares.

From the keyboard, tap <kbd>Alt+Shift+S</kbd> to give all of the tab's panes equal shares. Hold it to move the pane's dividers with the arrows, or even them out with <kbd>E</kbd>. Let go to keep the change, or press <kbd>Escape</kbd> to undo it.

### Evening out as panes open and close

In a tab you arrange by hand, a new pane takes half of the one it splits. Even out panes, on a profile's Arrangements page in Preferences, shares the space evenly instead whenever a pane opens or closes:

| Even out panes | What moves |
|---|---|
| Off | nothing else. This is the default |
| Keep dragged | every divider except those you've moved yourself |
| All | every divider |

### Maximizing

<kbd>Ctrl+Shift+X</kbd>, or Maximize in the pane's header, fills the tab with one pane, and does the reverse when you press it again. Meanwhile a chip in its header says how many panes it hides, such as `2 HIDDEN`, and clicking it brings them back.

Under Layout in the ⋮ menu, Maximize Across Its Row hides only the panes beside it, and Maximize Down Its Column only those above and below. Restore Maximized Panes, in the main menu, restores them in every tab.

## Stacks

Panes in a stack share one place, with one in front and the others running behind it. The header has a tab for each.

<kbd>Ctrl+Alt+S</kbd> stacks a new pane on the one you're in, and takes the same letters as a split. To stack a pane you already have, drop it on another pane's header.

| To | Do this |
|---|---|
| bring a pane forward | click its tab, or press <kbd>Alt+PgDn</kbd> or <kbd>Alt+PgUp</kbd> to go through them |
| close one | middle-click its tab, click its ×, or press <kbd>Ctrl+Shift+W</kbd> for the one in front |
| close them all | click the close button at the end of the header |
| reorder them | drag a tab along the header |
| take one out | drag its tab onto the edge of a pane, onto one of the workspace's tabs, or to where there's no window |
| move the whole stack | drag the header beside the tabs |

The stack has one number, and <kbd>Alt</kbd> and that number goes to the pane in front.

The button beside the tabs changes how a stack shows its panes: along the header, down its left or right side, or as an accordion, where every pane keeps its header in view and the one in front is open under its own. New stacks start the way you set the last one, which Stack tabs, on a profile's Window page in Preferences, also sets.

Down a side, the tabs are a tree. <kbd>Ctrl+Alt+Shift+S</kbd> stacks a new pane under the one in front, and dropping a tab on the middle of another puts it under that one.

## The pane's header

The header has the pane's number and title, and marks for what goes on in it, such as an [agent](/automation/agents) at work or [a terminal's modes](/panes/terminals#marks-in-the-header). It can also show the pane's [resource usage](/guide/resources). The buttons that split, maximize, and close it are on the pane you're in and on the one under the pointer, with the ⋮ menu, which <kbd>Alt+Shift+M</kbd> also opens.

To name a pane, double-click its title or press <kbd>Shift+F2</kbd>. An empty name brings back its own title. A terminal's name can [fill in its directory or git branch](/panes/terminals#titles-and-names).

### Color

Color, in the ⋮ menu, tints the header, such as in red for a terminal on a production machine. A pane keeps its color when Insulr closes.

### Hiding headers

Headers, on a profile's Window page in Preferences, has them above every pane, above only the one you're in, or above none. Hide Header, in the ⋮ menu, hides one pane's. Point at the top edge of a pane to see a hidden header.

Two settings beside it help when only some headers show. Keep room for headers keeps panes from changing size as you move between them, and Headers only at the top edge hides those of the kinds you pick, such as browsers.

### For scripts

Copy Pane ID, in the ⋮ menu, copies what [`insulr`](/reference/insulr) commands take to name the pane, for a script or to tell an agent which pane you mean.

After a script or an agent has opened panes from a terminal, Close Panes It Opened, in that terminal's ⋮ menu, closes them all. The tooltip of a pane's title says which pane opened it.

## Changing a pane to another kind

Change To, in the ⋮ menu, turns a pane into another kind, such as a terminal into a viewer on the same directory. You can also hold <kbd>Alt+Shift+C</kbd> and press the kind's letter.

The first pane keeps running, [stacked](#stacks) behind the new one. Tap <kbd>Alt+Shift+C</kbd> to go back to it.

## Pane types of your own

You can add kinds of pane that run a command you use often. This one opens lazygit when you press <kbd>Ctrl+Alt+R</kbd>, then <kbd>G</kbd>:

1. Open Pane types, on a profile's Apps page in Preferences, and add one.
2. Give it the name Lazygit, the command line `lazygit`, and the key <kbd>G</kbd>.
3. Leave Runs in a terminal on, as lazygit is a terminal program. Off, the command runs in an application pane.

Its key works wherever you hold keys to pick a kind of pane, such as for a tab or a [peek](/guide/navigation#peeks), but not to change a pane to another kind. The built-in kinds keep their own letters. It's also in the menus of the header bar's new tab and split buttons, and in the command palette.

The command starts in the directory of the pane it's split from, with the workspace's variables. Turn off Ask before closing for a program that you can close without losing anything.

## Closing panes

<kbd>Ctrl+Shift+W</kbd> or the close button closes a pane, and ends what runs in it. Closing a tab's last pane closes the tab.

Insulr asks first while a terminal runs something other than its shell, and lists what would end. <kbd>Enter</kbd>, or <kbd>Ctrl+Shift+W</kbd> again, closes it. An application pane closes once its program has, which can [ask whether to save](/panes/applications#closing) first.

Quitting Insulr is different. Terminals, viewers, and application panes come back when you start it again, with their programs still running, as [Terminals](/panes/terminals#when-insulr-closes) explains.
