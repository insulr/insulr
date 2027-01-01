# Keyboard shortcuts

Every shortcut in Insulr, with its default keys and its name. The Shortcuts page of Preferences lists them too, and [changes their keys](#changing-shortcuts).

A shortcut marked none has no keys until you give it some. The name is for [`gui.toml`](/reference/configuration) and [`insulr action run`](/reference/insulr#insulr-action-run).

## Panes

### Splitting and stacking

Tap the keys for a terminal. For another kind of pane, hold them and press <kbd>B</kbd> for a browser, <kbd>A</kbd> for an application, <kbd>V</kbd> for a viewer, <kbd>E</kbd> for an editor, or <kbd>C</kbd> for a connection. <kbd>R</kbd> or <kbd>D</kbd> splits once more.

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Alt+R</kbd> | Split right | `split-right` |
| <kbd>Ctrl+Alt+D</kbd> | Split down | `split-down` |
| none | Split left | `split-left` |
| none | Split up | `split-up` |
| none | Split the pane's longer side | `split-auto` |
| <kbd>Ctrl+Alt+S</kbd> | Stack a new pane on this one | `stack-pane` |
| <kbd>Ctrl+Alt+Shift+S</kbd> | Stack a new pane on this one, with its tab under this one's | `stack-pane-under` |
| none | Show the stack as tabs along the header, down the left, down the right, or as an accordion | `stack-tabs` |

### Moving between panes

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Tab</kbd> | Next pane, by number. [Left to application panes](#leaving-keys-to-kinds-of-pane) | `next-pane` |
| <kbd>Ctrl+Shift+Tab</kbd> | Previous pane. Left to application panes | `previous-pane` |
| <kbd>Alt+PgDn</kbd> | Next pane in the stack | `next-stacked-pane` |
| <kbd>Alt+PgUp</kbd> | Previous pane in the stack | `previous-stacked-pane` |
| <kbd>Alt+1</kbd> to <kbd>Alt+9</kbd> | Go to pane 1 to 9, the number in its header | `go-to-pane` |
| <kbd>Alt+Shift+Space</kbd> | Go to the pane used last. Hold the keys and press <kbd>Space</kbd> again to go further back | `recent-pane` |
| <kbd>Alt+[</kbd> | Go back to where the focus was, in any tab or workspace | `focus-back` |
| <kbd>Alt+]</kbd> | Go forward again | `focus-forward` |
| none | Move the focus out of the pane, to the sidebar, the tabs, and the header bar | `leave-pane` |
| <kbd>Alt+Left</kbd>, <kbd>Alt+H</kbd> | Go to the pane on the left | `focus-left` |
| <kbd>Alt+Right</kbd>, <kbd>Alt+L</kbd> | Go to the pane on the right | `focus-right` |
| <kbd>Alt+Up</kbd>, <kbd>Alt+K</kbd> | Go to the pane above | `focus-up` |
| <kbd>Alt+Down</kbd>, <kbd>Alt+J</kbd> | Go to the pane below | `focus-down` |

### Moving and resizing panes

| Keys | What it does | Name |
|---|---|---|
| <kbd>Alt+Shift+Right</kbd> | Swap the pane with the one on the right. Hold the keys to pick its place with the arrows | `move-pane-right` |
| <kbd>Alt+Shift+Left</kbd> | The same, to the left | `move-pane-left` |
| <kbd>Alt+Shift+Up</kbd> | The same, up | `move-pane-up` |
| <kbd>Alt+Shift+Down</kbd> | The same, down | `move-pane-down` |
| none | Move the pane to a new tab | `move-pane-to-new-tab` |
| none | Move the pane to a new window | `move-pane-to-new-window` |
| none | Pop the pane out to a window of its own | `pop-out-pane` |
| <kbd>Alt+Shift+S</kbd> | Give the tab's panes equal shares. Hold the keys to resize the pane with the arrows | `resize-pane` |
| none | Give the tab's panes equal shares | `equalize-panes` |
| <kbd>Alt+Shift+W</kbd> | Step the pane's column through a third, half, two thirds, and all of a tab that scrolls sideways, or the main pane's share in a tab that has one | `column-width` |
| <kbd>Alt+Shift+R</kbd> | Turn the tab's panes a quarter turn clockwise, or in an arranged tab, move the main pane to the next side or each pane along one place | `rotate-tab` |
| none | The same, the other way | `rotate-tab-back` |
| none | Make the pane its tab's main pane | `promote-pane` |
| <kbd>Ctrl+Shift+X</kbd> | Maximize the pane, or restore it | `maximize-pane` |
| none | Maximize the pane across its row, or restore it | `maximize-pane-row` |
| none | Maximize the pane down its column, or restore it | `maximize-pane-column` |
| none | Restore every maximized pane, in every tab | `restore-panes` |

### The pane itself

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Shift+W</kbd> | Close the pane | `close-pane` |
| <kbd>Shift+F2</kbd> | Rename the pane | `rename-pane` |
| <kbd>Alt+Shift+M</kbd> | Open the pane's ⋮ menu | `pane-menu` |
| <kbd>Alt+Shift+C</kbd> | Change the pane back to the kind it was. Hold the keys and press <kbd>T</kbd>, <kbd>B</kbd>, <kbd>A</kbd>, <kbd>V</kbd>, <kbd>E</kbd>, or <kbd>C</kbd> for another kind | `change-pane-kind` |
| <kbd>Alt+Shift+E</kbd> | Switch a viewer to an editor on its file, or back | `edit-or-view` |
| none | Copy the pane's ID, for commands | `copy-pane-reference` |
| none | Paste the selection into another terminal, picked from a list | `send-selection` |
| none | Hide the pane's header until the pointer is at the pane's top edge, or show it | `toggle-pane-header` |
| none | Synchronize input: type in all of the tab's terminals at once, or stop | `sync-input` |

## Tabs

New tabs open a terminal when you tap the keys, or another kind while you hold them, as [splits](#splitting-and-stacking) do.

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Shift+T</kbd> | New tab | `new-terminal-tab` |
| <kbd>Ctrl+Shift+&gt;</kbd> | New tab under this one, in the tab sidebar | `new-child-tab` |
| <kbd>Ctrl+Shift+&lt;</kbd> | New tab beside this one | `new-sibling-tab` |
| <kbd>Ctrl+Shift+B</kbd> | New browser tab | `new-browser-tab` |
| none | New application, viewer, editor, or connection tab | `new-app-tab`, `new-viewer-tab`, `new-editor-tab`, `new-connection-tab` |
| <kbd>Ctrl+PgUp</kbd> | Previous tab | `previous-tab` |
| <kbd>Ctrl+PgDn</kbd> | Next tab | `next-tab` |
| <kbd>Ctrl+Shift+1</kbd> to <kbd>Ctrl+Shift+9</kbd> | Go to tab 1 to 9. The tab sidebar shows the numbers while you hold the modifiers | `go-to-tab` |
| <kbd>Ctrl+Shift+Space</kbd> | Go to the tab used last. Hold the keys and press <kbd>Space</kbd> again to go further back, or a tab's number | `recent-tab` |
| <kbd>Alt+Shift+PgUp</kbd> | Move the tab left, or up in the tab sidebar | `move-tab-left` |
| <kbd>Alt+Shift+PgDn</kbd> | Move the tab right, or down in the tab sidebar | `move-tab-right` |
| none | Put the tab under the one above it, in the tab sidebar | `indent-tab` |
| none | Take the tab out from under its parent | `outdent-tab` |
| <kbd>F2</kbd> | Rename the tab | `rename-tab` |
| <kbd>Alt+Shift+T</kbd> | Open the tab's menu | `tab-menu` |
| <kbd>Alt+Shift+A</kbd> | Go back to the tab's last arrangement. Hold the keys and press <kbd>S</kbd> to scroll sideways, <kbd>M</kbd> for Main and Stack, <kbd>D</kbd> for Main and Deck, <kbd>G</kbd> for Grid, <kbd>O</kbd> for Monocle, <kbd>F</kbd> for Manual, or an arrow for the main pane's side | `arrange` |
| none | Arrange the tab's panes one way | `arrange-scroll`, `arrange-main-stack`, `arrange-deck`, `arrange-grid`, `arrange-monocle`, `arrange-manual` |
| none | Scroll the tab's panes sideways, or stop | `scrolling-tab` |
| none | One more main pane, or one fewer | `more-main-panes`, `fewer-main-panes` |
| none | Pop the tab out to a window of its own | `pop-out-tab` |
| none | Move the tab to a new window | `tab-to-new-window` |
| none | Save the tab as a layout | `save-tab-layout` |
| none | Close the tab | `close-tab` |

## Workspaces and profiles

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Alt+PgUp</kbd> | Previous workspace | `previous-workspace` |
| <kbd>Ctrl+Alt+PgDn</kbd> | Next workspace | `next-workspace` |
| <kbd>Ctrl+Alt+1</kbd> to <kbd>Ctrl+Alt+9</kbd> | Go to workspace 1 to 9. The sidebar shows the numbers while you hold the modifiers | `go-to-workspace` |
| <kbd>Ctrl+Alt+0</kbd> | Go to Host | `go-to-host` |
| <kbd>Ctrl+Alt+Space</kbd> | Go to the workspace used last. Hold the keys and press <kbd>Space</kbd> again to go further back | `recent-workspace` |
| none | New workspace | `new-workspace` |
| none | Workspace settings | `workspace-settings` |
| none | Delete the workspace | `delete-workspace` |
| none | Archive the workspace | `archive-workspace` |
| none | List the archived workspaces | `archived-workspaces` |
| <kbd>Ctrl+Alt+Shift+PgUp</kbd> | Previous profile | `previous-profile` |
| <kbd>Ctrl+Alt+Shift+PgDn</kbd> | Next profile | `next-profile` |
| <kbd>Ctrl+Alt+Shift+Space</kbd> | Go to the profile used last. Hold the keys and press <kbd>Space</kbd> again to go further back | `recent-profile` |
| none | New profile | `new-profile` |
| none | Edit the profile | `edit-profile` |
| none | Delete the profile | `delete-profile` |

## Finding things

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Shift+P</kbd> | [Command palette](/guide/navigation) | `palette` |
| <kbd>Ctrl+Alt+G</kbd> | Go to a pane, workspace, or profile by name | `go-to` |
| <kbd>Ctrl+Alt+E</kbd> | Expo: every pane of the open workspaces, drawn small | `expo` |
| <kbd>Ctrl+Alt+A</kbd> | In Go To, the queue, or the expo: list every profile's panes, or only this one's | `all-profiles` |
| <kbd>Ctrl+?</kbd> | [The cheatsheet](#the-cheatsheet) | `cheatsheet` |
| <kbd>Ctrl+Alt+N</kbd> | Go to the next pane in the [queue](/guide/notifications) | `next-new-output` |
| <kbd>Ctrl+Alt+Q</kbd> | List the queue | `attention-queue` |
| none | Clear the queue | `clear-queue` |
| <kbd>Ctrl+Alt+H</kbd> | Notification history | `notification-history` |
| <kbd>Ctrl+Alt+Shift+N</kbd> | Go to the pane of the latest unread notification | `latest-unread` |
| <kbd>Ctrl+Alt+P</kbd> | New pane in a [peek](/guide/navigation), of the kind you pick as for a split. In a peek: hide it, still running | `new-peek` |
| <kbd>Ctrl+Alt+M</kbd> | In a peek or preview: move the pane into the tab you're in | `peek-move-here` |
| <kbd>Ctrl+Alt+W</kbd> | In a peek or preview: close it | `peek-close` |
| <kbd>Ctrl+Alt+Enter</kbd> | In a preview: go to the pane | `preview-go-to` |
| none | Show the peek hidden last from the tab | `show-kept-peek` |
| none | Show the last hidden peek of one kind | `show-kept-terminal`, `show-kept-local`, `show-kept-browser`, `show-kept-app`, `show-kept-viewer`, `show-kept-editor`, `show-kept-connection` |

## Terminals

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Shift+C</kbd> | Copy | `copy` |
| <kbd>Ctrl+Shift+V</kbd> | Paste | `paste` |
| <kbd>Ctrl+Alt+Shift+V</kbd> | Paste special: change the text first | `paste-special` |
| <kbd>Ctrl+Shift+M</kbd> | Copy mode: select text with vi's keys, or leave it | `copy-mode` |
| none | Copy what the last command printed | `copy-last-output` |
| none | Copy the last command and what it printed | `copy-last-command` |
| <kbd>Ctrl+Shift+Up</kbd> | Scroll to the prompt before | `previous-prompt` |
| <kbd>Ctrl+Shift+Down</kbd> | Scroll to the next prompt | `next-prompt` |
| <kbd>Ctrl+Shift+S</kbd> | Save the terminal's output to a file | `save-output` |
| none | Log the terminal's output to a file from then on, or stop | `log-output` |
| none | Show the time each row was written, from then on, or stop | `timestamps` |
| none | Type a secret of the workspace's | `type-secret` |
| none | Read-only: keep what you type from the terminal, or stop | `read-only` |
| none | Notify when the terminal goes quiet, or stop | `watch-quiet` |
| none | Let the terminal's programs copy to the clipboard, or stop them | `allow-copy` |
| none | Search the web for the selected text | `search-web` |
| none | Give the terminal this pane's size, when another window or `insulr terminal attach` has it | `take-size` |
| none | Report [usage from here](/guide/resources) | `report-usage` |
| none | Reset the terminal | `terminal-reset` |
| none | Reset the terminal and clear it | `terminal-reset-clear` |

## Terminals and browsers

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Shift+F</kbd> | Find in a terminal, a page, or a viewer | `find` |
| <kbd>Ctrl+=</kbd>, <kbd>Ctrl++</kbd> | Larger text, or zoom in | `zoom-in` |
| <kbd>Ctrl+-</kbd> | Smaller text, or zoom out | `zoom-out` |
| <kbd>Ctrl+0</kbd> | Reset the text size | `zoom-reset` |

## Browsers

These work in a built-in browser pane. A page that has its own use for the find keys gets them first.

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+L</kbd>, <kbd>Alt+D</kbd> | Address bar | `browser-address` |
| <kbd>Ctrl+F</kbd> | Find in the page | `browser-find` |
| <kbd>F3</kbd>, <kbd>Ctrl+G</kbd> | Next match | `browser-find-next` |
| <kbd>Shift+F3</kbd>, <kbd>Ctrl+Shift+G</kbd> | Previous match | `browser-find-previous` |
| <kbd>Ctrl+T</kbd> | New tab at the end | `browser-new-tab` |
| <kbd>Ctrl+.</kbd> | New child tab | `browser-new-child` |
| <kbd>Ctrl+,</kbd> | New sibling tab | `browser-new-sibling` |
| <kbd>Ctrl+E</kbd> | New sibling tab in a temporary container | `browser-new-container` |
| <kbd>Ctrl+W</kbd> | Close the tab | `browser-close-tab` |
| <kbd>Ctrl+Shift+PgDn</kbd> | Next browser tab | `browser-next-tab` |
| <kbd>Ctrl+Shift+PgUp</kbd> | Previous browser tab | `browser-previous-tab` |
| <kbd>Ctrl+1</kbd> to <kbd>Ctrl+9</kbd> | Browser tab 1 to 9 | `browser-tab` |
| <kbd>Ctrl+Shift+I</kbd> | Web inspector | `browser-inspector` |

## Viewers

These work in a viewer.

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+O</kbd> | Open another file | `viewer-open` |
| <kbd>F5</kbd>, <kbd>Ctrl+R</kbd> | Reload the file | `viewer-reload` |
| <kbd>Ctrl+F</kbd> | Find in the page | `viewer-find` |
| <kbd>F3</kbd>, <kbd>Ctrl+G</kbd> | Next match | `viewer-find-next` |
| <kbd>Shift+F3</kbd>, <kbd>Ctrl+Shift+G</kbd> | Previous match | `viewer-find-previous` |
| <kbd>Alt+U</kbd> | Show a Markdown or CSV file's source, or render it | `viewer-source` |
| <kbd>Ctrl+Shift+O</kbd> | Open the file with another app | `viewer-external` |
| <kbd>Alt+Z</kbd> | Wrap long lines, or scroll them | `viewer-wrap` |
| <kbd>Alt+W</kbd> | Fill the pane's width, or keep to the page width | `viewer-full-width` |
| <kbd>Ctrl+S</kbd> | Export the page as HTML | `viewer-export-html` |
| none | Export the page as PNG | `viewer-export-png` |
| none | Render Markdown with GitHub, or locally | `viewer-github` |

## Windows

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Shift+N</kbd> | New window | `new-window` |
| <kbd>Ctrl+Shift+Q</kbd> | Quit: close every window. Terminals that Insulr keeps go on running | `quit` |
| <kbd>F11</kbd> | Fullscreen | `fullscreen` |
| <kbd>Shift+F11</kbd> | Keep the header bar in fullscreen, or show it only at the top edge | `fullscreen-header` |
| none | Keep the header bar, or show it only at the top edge | `header-bar` |
| <kbd>F9</kbd> | Sidebar: full, compact, or hidden | `sidebar` |
| none | Sidebar on the left or the right | `sidebar-right` |
| none | Host usage at the bottom of the sidebar | `sidebar-meter` |
| none | The queue in the sidebar | `sidebar-queue` |
| none | Tabs in a list of their own, under each workspace in the sidebar, or all mixed there | `tabs-in-sidebar` |
| none | Show workspaces with no tabs open, or fold them away | `unused-workspaces` |
| <kbd>Shift+F9</kbd> | Tab sidebar: shown or hidden | `hide-tab-sidebar` |
| none | Tabs along the top, or in a sidebar on the left or the right | `tab-sidebar` |
| none | Tab sidebar on the left or the right | `tab-sidebar-right` |
| none | Keep room for the headers of panes without the focus, when only the focused pane's shows | `pane-headers-keep-room` |
| none | Focus follows the pointer, or stops | `focus-follows-mouse` |
| none | Ask for a name as each new tab opens, or stop | `name-new-tabs` |
| none | [Prefix](#a-prefix-as-tmux-has) | `prefix` |
| <kbd>Ctrl+Alt+Shift+K</kbd> | [Send shortcuts to the pane](#sending-shortcuts-to-a-pane), or take them back | `pane-takes-keys` |
| <kbd>Ctrl+Alt+Shift+J</kbd> | Keep every shortcut in the pane, or stop | `pane-keeps-keys` |
| none | Send shortcuts to every pane, or take them back | `pass-shortcuts` |
| none | Preferences | `preferences` |
| none | Keyboard shortcuts, in Preferences | `shortcuts` |
| none | The tour | `tour` |
| none | The setup: look, keys, layout, programs, and agents | `setup` |
| none | Restart insulrd | `restart-daemon` |
| none | Copy Debug Info | `copy-debug-info` |
| none | About Insulr | `about` |

### Resource usage

| Keys | What it does | Name |
|---|---|---|
| <kbd>Ctrl+Shift+Esc</kbd> | [Resource Usage](/guide/resources) | `resource-usage` |
| none | Show or hide usage in pane headers, the tab sidebar, the workspaces' rows, or the header bar | `usage-in-panes`, `usage-in-tabs`, `usage-in-workspaces`, `usage-in-profiles` |
| none | Show usage under each tab's name, or beside it | `usage-tabs-below` |
| none | Show or hide CPU, memory, how many processes and panes, or listening ports | `usage-cpu`, `usage-memory`, `usage-processes`, `usage-ports` |

### Anywhere on the desktop

Show or hide Insulr, at the top of the Shortcuts page, gives Insulr keys that work in any app. The desktop picks and keeps them. It shows only where the desktop has the GlobalShortcuts portal. Elsewhere, bind [`insulr window toggle`](/reference/insulr#insulr-window-toggle) in the desktop's own settings.

## Keys the Shortcuts page doesn't list

| Keys | What it does |
|---|---|
| <kbd>Ctrl</kbd>+click | In a terminal: open the link, or show the file whose path it is |
| <kbd>Ctrl</kbd>+scroll | Text size |
| <kbd>Shift+Enter</kbd> | In Go To, the command palette, or the queue: preview the pane |
| <kbd>Ctrl+Enter</kbd> | In the command palette: set the command's keys |
| <kbd>Space</kbd> | In the expo: preview the pane |
| <kbd>Ctrl+Tab</kbd> | In the queue's list: switch to the notification history |
| <kbd>Delete</kbd>, <kbd>Shift+Delete</kbd>, <kbd>Ctrl+Shift+Delete</kbd> | In the queue's list: mark the pane seen, put it last, or clear the queue |
| <kbd>Ctrl+F</kbd> | In Preferences: search the settings |

## The cheatsheet

<kbd>Ctrl+?</kbd> shows a card with your keys for moving between panes, tabs, workspaces, and profiles, while you hold it. Tap it to leave the card open until <kbd>Escape</kbd>.

## Changing shortcuts

Keyboard Shortcuts in the main menu opens the Shortcuts page. Type to find a shortcut by its name or its keys, such as `ctrl+tab`, or `off` for those without keys. Then choose it and press the new keys. <kbd>Backspace</kbd> turns the shortcut off, and <kbd>Escape</kbd> leaves it as it is.

- Keys need <kbd>Ctrl</kbd>, <kbd>Alt</kbd>, or <kbd>Super</kbd>, except for function keys.
- When another shortcut has the keys, Replace takes them from it.
- For a shortcut with a digit, press the keys for 1. The same modifiers then go with 2 to 9.
- The undo button on a shortcut's row sets it back to its default.

Every profile has the same shortcuts.

### Sets of keys

Keys, at the top of the Shortcuts page, changes several shortcuts at once. [`insulr preferences keys`](/reference/insulr#insulr-preferences) does it from a shell.

| Set | What it's for |
|---|---|
| Full keyboard | the keys on this page |
| Compact keyboard | keyboards without <kbd>Page Up</kbd>, <kbd>Page Down</kbd>, or function keys, or with those behind <kbd>Fn</kbd>. The keys below take their place |
| Prefix | the keys on this page, and <kbd>Ctrl+B</kbd> as [the prefix](#a-prefix-as-tmux-has) |

| Compact keyboard | What it does | Shortcut |
|---|---|---|
| <kbd>Ctrl+Shift+Left</kbd>, <kbd>Ctrl+Shift+Right</kbd> | Previous tab, next tab. Left to browsers and application panes | `previous-tab`, `next-tab` |
| <kbd>Ctrl+Alt+K</kbd>, <kbd>Ctrl+Alt+J</kbd> | Previous workspace, next workspace | `previous-workspace`, `next-workspace` |
| <kbd>Ctrl+Alt+B</kbd> | Sidebar | `sidebar` |
| <kbd>Ctrl+Alt+Shift+B</kbd> | Tab sidebar | `hide-tab-sidebar` |
| <kbd>Ctrl+Alt+F</kbd> | Fullscreen | `fullscreen` |

A set takes its keys from any other shortcut you gave them to.

### Leaving keys to kinds of pane

Each shortcut's menu on the Shortcuts page can leave its keys to terminals, built-in browsers, or other application panes. The program in such a pane then gets the keys while it has the focus. An editor counts as the terminal or application pane it runs in. The shortcuts for browsers and viewers have no such menu.

### Escape in a peek or preview

<kbd>Escape</kbd> hides a peek and closes a preview. For a program that uses <kbd>Escape</kbd> itself, set "In a peek or preview: Escape", on the Shortcuts page, to Goes to the pane. <kbd>Ctrl+Alt+W</kbd> closes it either way.

## A prefix, as tmux has

Press the prefix, let go, and press a key from this table. The prefix has no keys to begin with. The Prefix page of Preferences gives it some, such as <kbd>Ctrl+B</kbd>, and changes the keys after it.

| After the prefix | What it does | Shortcut |
|---|---|---|
| <kbd>v</kbd> or <kbd>&#92;</kbd> | split right | `split-right` |
| <kbd>s</kbd> or <kbd>-</kbd> | split down | `split-down` |
| <kbd>Enter</kbd> | split the pane's longer side | `split-auto` |
| <kbd>h</kbd> <kbd>j</kbd> <kbd>k</kbd> <kbd>l</kbd>, or an arrow | go to the pane that way | `focus-left` and the others |
| <kbd>H</kbd> <kbd>J</kbd> <kbd>K</kbd> <kbd>L</kbd>, or <kbd>Shift</kbd> and an arrow | move the pane that way | `move-pane-left` and the others |
| <kbd>o</kbd> | next pane | `next-pane` |
| <kbd>;</kbd> | the pane used last | `recent-pane` |
| <kbd>x</kbd> or <kbd>q</kbd> | close the pane | `close-pane` |
| <kbd>z</kbd> | maximize the pane, or restore it | `maximize-pane` |
| <kbd>!</kbd> | move the pane to a new tab | `move-pane-to-new-tab` |
| <kbd>=</kbd> | equal shares | `equalize-panes` |
| <kbd>S</kbd> | synchronize input, or stop | `sync-input` |
| <kbd>c</kbd> or <kbd>t</kbd> | new terminal tab | `new-terminal-tab` |
| <kbd>n</kbd>, <kbd>p</kbd> | next tab, previous tab | `next-tab`, `previous-tab` |
| <kbd>1</kbd> to <kbd>9</kbd> | tab 1 to 9 | `go-to-tab` |
| <kbd>,</kbd> | rename the tab | `rename-tab` |
| <kbd>&</kbd> | close the tab | `close-tab` |
| <kbd>&lt;</kbd>, <kbd>&gt;</kbd> | move the tab left, right | `move-tab-left`, `move-tab-right` |
| <kbd>(</kbd>, <kbd>)</kbd> | previous workspace, next workspace | `previous-workspace`, `next-workspace` |
| <kbd>{</kbd>, <kbd>}</kbd> | previous profile, next profile | `previous-profile`, `next-profile` |
| <kbd>b</kbd>, <kbd>B</kbd> | the sidebar, the tab sidebar | `sidebar`, `hide-tab-sidebar` |
| <kbd>f</kbd> | fullscreen | `fullscreen` |
| <kbd>g</kbd> or <kbd>w</kbd> | Go To | `go-to` |
| <kbd>[</kbd> | copy mode | `copy-mode` |
| <kbd>]</kbd> | paste | `paste` |
| <kbd>/</kbd> | find | `find` |
| <kbd>:</kbd> | command palette | `palette` |
| <kbd>?</kbd> | keyboard shortcuts, in Preferences | `shortcuts` |

Press the prefix twice to send its own keys to the program in the pane. <kbd>Escape</kbd> or a click stops waiting for a key. When you wait a moment, a card shows the keys.

The other shortcuts keep their keys.

## Sending shortcuts to a pane

| Keys | In the pane's ⋮ menu, under Shortcuts | What it does |
|---|---|---|
| <kbd>Ctrl+Alt+Shift+K</kbd> | Send Shortcuts to This Pane | gives the pane every other Insulr shortcut, until you press it again. The pane's header shows KEYS |
| <kbd>Ctrl+Alt+Shift+J</kbd> | Keep Insulr's Shortcuts in This Pane | keeps every Insulr shortcut working in the pane, those left to its kind too. The header shows SHORTCUTS |

Send Shortcuts to Every Pane, in the main menu, does the first for all of them.

A remote desktop, a virtual machine, or a game in an application pane can ask for every key. The header then shows ASKS, and <kbd>Ctrl+Alt+Shift+K</kbd> or a click on it gives the program Insulr's shortcuts and the desktop's while the pane has the focus.
