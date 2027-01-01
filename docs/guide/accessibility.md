# Keyboard and screen reader

You can use all of Insulr from the keyboard, and with a screen reader. It's tested with Orca. This page has the keys to know, what Orca says, and what doesn't work yet.

## Getting out of a pane

A terminal takes every key that isn't one of Insulr's shortcuts, <kbd>Tab</kbd> included. Move the focus out of the pane is the command that leaves it. It goes to the sidebar, and pressed again, on to the tabs, the header bar, and back to the pane.

It has no keys until you give it some:

1. Open the command palette with <kbd>Ctrl+Shift+P</kbd>, and type `move the focus out`.
2. Press <kbd>Ctrl+Enter</kbd> on it, then the keys to give it. Many apps use <kbd>F6</kbd>, if nothing in your terminals needs that.

| Keys | What they do outside the pane |
|---|---|
| the arrows | move through the workspaces or the tabs |
| <kbd>Enter</kbd> | goes to a pane of the one picked |
| <kbd>Menu</kbd> or <kbd>Shift+F10</kbd> | opens its menu |
| <kbd>Tab</kbd> | goes on to the buttons |
| <kbd>Escape</kbd> | goes back to the pane |

You seldom need it, as the palette runs any command, <kbd>Ctrl+Alt+G</kbd> finds any pane by name, and [shortcuts](/reference/shortcuts) go to panes, tabs, and workspaces.

## In place of dragging

| To | Do this |
|---|---|
| move a pane | <kbd>Alt+Shift</kbd> and an arrow |
| resize a pane | hold <kbd>Alt+Shift+S</kbd> and press the arrows |
| move a tab | <kbd>Alt+Shift+PgUp</kbd> or <kbd>Alt+Shift+PgDn</kbd> |

The order of workspaces and profiles, and the width of the sidebars, are set from a terminal:

```sh
insulr preferences set workspace_order '["app2", "app1"]'
insulr preferences set profile_order '["work", "default"]' --app
insulr preferences set layout.sidebar_width 300
insulr preferences set layout.tab_sidebar_width 240
```

## What Orca says

- Going to a pane says its number and title, and whether it's read-only, maximized, or has its input synchronized. Going to a tab or a workspace says its name too.
- An agent that needs you, is done, or fails is said as it happens, whichever pane it's in. <kbd>Ctrl+Alt+Q</kbd> lists the panes that wait for you.
- A bell in another pane is said once you set Bell, on a profile's Terminals page in Preferences, to Mark or Sound.
- Toasts are said as they show. You can't move to one with the keyboard, but <kbd>Ctrl+Alt+H</kbd> lists the notifications, to go to their panes.
- Holding a shortcut that offers choices, such as <kbd>Ctrl+Alt+R</kbd> for a split, says the keys to pick with after a moment.

Orca speaks Insulr's texts in [the language of its windows](/guide/faq).

Orca uses <kbd>Alt+Shift</kbd> and an arrow itself, to move through tables, and says "Not in a table" instead of letting Insulr move the pane. <kbd>Orca+Shift+T</kbd> turns that off and on.

## Reading a terminal

Orca says what you type, what <kbd>Tab</kbd> completes, the line that <kbd>Up</kbd> recalls, and what programs print. Two things don't work yet:

- Once the screen is full, Orca says only the end of what a program prints. Press <kbd>Ctrl+L</kbd> before a command to clear the screen for its output.
- Orca can't read what has scrolled out of sight.

[Copy mode](/panes/terminals), <kbd>Ctrl+Shift+M</kbd>, reads all of it. Moving by row says the row, moving by word says the word, and a search says the row it finds. <kbd>V</kbd> selects rows and <kbd>y</kbd> copies them. Copy what the last command printed, in the command palette, does it without looking for it.

## Reading other panes

- A [viewer](/panes/viewers) is read through as its file opens, if it has the focus. Later, <kbd>Down</kbd> reads on from where you are, and Orca's own keys work, such as <kbd>H</kbd> for the next heading. When the file changes, leave the pane and come back to go on reading. In a PDF, press <kbd>Tab</kbd>, then <kbd>Down</kbd>.
- In a [browser pane](/panes/browsers), press <kbd>Tab</kbd> to get into the page, and again each time you come back to it. The built-in browser can't read out a page with no link or button. Firefox can: pick it on the Browsers page of Preferences, or run it in an application pane.
- A program in an [application pane](/panes/applications) reads as it does in its own window, if it runs on this computer.

## Seeing it

- Insulr follows the desktop's high contrast and large text settings. <kbd>Ctrl++</kbd> makes the text of a terminal or a page larger.
- Animations stop while the desktop asks for reduced motion. Animations, on a profile's Appearance page in Preferences, can be off always.
- Cursor blinking is on a profile's Terminals page.
- An agent's state shows in the shape of its mark as well as its color.
