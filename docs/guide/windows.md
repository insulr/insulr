# Windows

Insulr can have several windows. Each shows any profile and workspace, and has its own tabs in it, so one workspace can have tabs on two monitors.

<kbd>Ctrl+Shift+N</kbd>, or New Window in the main menu, opens one on the workspace shown. Starting Insulr again while it's open brings the window you used last forward.

## Moving tabs and panes between windows

| To move | Do this |
|---|---|
| a tab to a new window | drag it to where there's no window, or pick Move to New Window in its menu |
| a tab to another window | drag it onto that window's tabs, or pick the window under Move to Window in its menu |
| a pane to a new window | drag it by its header to where there's no window, or pick To a New Window, under Move in its ⋮ menu |

A tab stays in its workspace: the window you move it to shows that workspace. A pane can only join tabs of its own workspace.

Pop Out to a Window, in the same menus, gives a tab or a pane a window of its own to share in a video call, while the tab stays in its list. [Tabs](/guide/tabs) describes it.

## What windows share

Each window has its own tabs and shows its own workspace. The shortcuts are the same in all of them, and the style, the interface font, and animations follow the profile of the window you used last.

The sidebars, and the rest of the [preferences](/guide/preferences) on the Window and Arrangements pages, are the profile's. When you change a sidebar in one window, such as with <kbd>F9</kbd>, other windows keep theirs until they next switch to the profile.

## Showing and hiding Insulr from anywhere

Insulr can have keys that work whichever app you're in. They bring its window to you, and hide it when it already has the focus. Its panes keep running while it's hidden.

Turn on Show or hide Insulr, on the Shortcuts page of Preferences. Your desktop then asks which keys to use, and Change Keys, under the setting, opens the desktop's settings for them. This works on GNOME 48 or later, KDE Plasma, and Hyprland. Other desktops don't have the setting.

On those, such as Sway, bind keys in the desktop's own configuration to this command, which does the same:

```sh
insulr window toggle
```

## Closing and quitting

| What you do | What happens to the terminals |
|---|---|
| close one window of several | they end. Insulr asks first if something is running in them |
| close the last window | they keep running, and come back when you start Insulr again |
| quit, with <kbd>Ctrl+Shift+Q</kbd> or Quit in the main menu | every window closes, and the terminals keep running and come back in the windows they were in |

A window also closes when its last tab does. [Terminals](/panes/terminals) says more about what comes back.

Quit asks first. Ask before quitting, on the General page of Preferences, turns that off. Insulr still asks when quitting would end something that's running, in terminals set not to keep running.
