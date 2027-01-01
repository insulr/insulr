# Applications

An application pane shows the windows of another program, such as Firefox, a file manager, or the app you're building. The program runs as it does on your desktop, with its windows in the pane.

Programs that use Wayland work without anything else. Those that only use X11 need [xwayland-satellite](#x11-programs).

## Starting a program

Split a pane and press <kbd>A</kbd>, as [Panes](/guide/panes#splitting) describes. The pane opens on a launcher, which lists the programs you ran lately, those you've pinned, and those you have installed.

Type to find one, or type a command with its arguments, such as `firefox http://localhost:5173`, and press <kbd>Enter</kbd>.

| Keys | What they do |
|---|---|
| <kbd>Ctrl+E</kbd> | pin the program picked, or the command you typed, so that it's always in the list. On a pinned one, edit it |
| <kbd>Shift+Delete</kbd> | unpin a program, or forget one you ran lately |
| <kbd>Menu</kbd>, or a right-click | show the rest, such as running it in a new tab |

In a workspace, the program starts in the workspace's directory, with its variables.

From a terminal, `insulr open app` runs one beside the terminal:

```sh
insulr open app -- gitg
insulr open app --tab -- chromium http://localhost:5173

# wait until you close it
insulr open app --wait -- meld old.txt new.txt
```

## Programs you start in a terminal

When you type `gitg` or `cargo run` in a terminal, and the program opens a window, it shows in a pane beside the terminal. A program without windows runs as usual, and <kbd>Ctrl+C</kbd> still stops either.

To have them open on your desktop, turn off Terminals show the programs they start in panes, on a profile's Apps page in Preferences. It applies to terminals you open afterwards. While it's off, `insulr open app --here -- cargo run` still shows one program's windows in panes.

Two variables say where the pane goes and what it's called:

```sh
INSULR_OPEN_PLACE=down INSULR_OPEN_NAME=Plot python plot.py
```

The places are `right`, `down`, `left`, `up`, `auto`, `tab`, and `window`. For Chromium and Electron programs, give `insulr open app` the place instead, as in `insulr open app --split down --here -- chromium`.

These still open on the desktop, or don't work:

- programs that only use X11
- programs that are already running and open a new window there, as most GNOME apps do
- tools that need the desktop itself, such as `grim` for screenshots

`wl-copy` and `wl-paste` work. So that they can, any program you start in a terminal can read the clipboard at any time. Programs from terminals use the clipboard without a window, on the same page, turns that off.

## The program's windows

Dialogs open over the program's main window. Another window it opens gets a pane of its own, [stacked](/guide/panes#stacks) on the first. To have it show in the same pane instead, turn off New windows stack on their program's pane, on the Apps page in Preferences. Windows, in the pane's ⋮ menu, then switches between them.

A video that goes fullscreen fills the screen, or only the pane with Fullscreen Within the Pane, in the ⋮ menu.

### When the program asks for attention {#attention}

Some programs ask for attention, such as a chat app when a message comes. Insulr treats that as a terminal's bell, and does nothing until you say what to do. To have the pane marked and put in the [queue](/guide/notifications#the-queue), set Bell to Mark, on a profile's Terminals page in Preferences. To be notified, turn on When a program rings the bell, on the Notifications page.

## Keys

Insulr's shortcuts come first, such as <kbd>Alt+1</kbd> to go to a pane, and the program gets every other key. <kbd>Ctrl+Tab</kbd> goes to the program, so browsers switch their own tabs with it. [Keyboard shortcuts](/reference/shortcuts) says how to leave others to it.

### Programs that ask for every key {#programs-that-ask-for-every-key}

Remote desktops, virtual machines, and games can ask for every key. The pane's header then shows ASKS. Click it, or press <kbd>Ctrl+Alt+Shift+K</kbd>, to give the program Insulr's shortcuts, and the desktop's too where the desktop allows it. The same keys take them back.

To skip the question, turn on Programs can take Insulr's shortcuts, on the Apps page in Preferences.

## Closing

Closing a pane asks the program to close its windows there, as a window's close button does. If the program asks whether to save, its question shows in the pane, which stays until the program has closed. A tab or a window with programs in it waits for them too, for up to a minute. If you take longer to answer, close it again. It stays open if you open or use something else in it meanwhile.

To end a program that doesn't close, close its pane again. Insulr says what's still open, and ends it once you agree. What isn't saved in it is lost.

A program that goes on without windows is stopped 5 seconds after its last pane closes. Stop a closed pane's program after, on the Apps page in Preferences, gives it more time.

When you quit Insulr, programs keep running, and their panes come back with [your terminals](/panes/terminals#when-insulr-closes). Programs that you started in a terminal are the exception: their windows close with Insulr, and most of them end.

```sh
insulr app              # list the programs that are kept
insulr app close <id>   # end one, also while Insulr is closed
```

### When a program fails {#output}

If a program fails or doesn't open a window, the pane says how it ended, and shows the end of what it printed. `insulr pane output` prints more of it.

## Browsers and their profiles {#browser-profiles}

Firefox, Chromium, and browsers built on them get a browser profile for each workspace, apart from the one you use on the desktop. The launcher's Profile switch picks another:

| Profile | Which panes share its logins |
|---|---|
| Per workspace | those of one workspace. This is the default |
| Per profile | those of every workspace in the Insulr profile |
| Default | all of them, with the browser on your desktop |

Firefox and Chromium profile, on a profile's Browsers page in Preferences, sets where the switch starts. A command that names a profile itself, such as `firefox -P work`, uses that one.

A browser can open a profile only once, so a second pane gets another window of the same browser. With Default, the pane can't start the browser while it's open on your desktop, and says so.

Firefox and Chromium don't get narrower than 500 pixels. In a narrower pane, the edge of the window is cut off.

To have browser panes run Firefox or Chromium, see [Browsers](/panes/browsers#using-firefox-chromium-or-another-browser).

## X11 programs

A program that only uses X11, such as an old Java program or Wine, needs [xwayland-satellite](https://github.com/Supreeeme/xwayland-satellite) 0.7 or later. Once that's installed, the program runs in a pane like any other. X11 programs run in panes, on the Apps page in Preferences, turns it off.

An X11 program that you start in a terminal opens on the desktop. Use the launcher or `insulr open app` for a pane.

## On another machine {#on-another-machine}

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

A pane can run its program on another machine and show the windows here. That works for any [connection](/panes/connections), such as an SSH host, a container, or a pod.

1. Install [waypipe](https://gitlab.freedesktop.org/mstoeckl/waypipe) on both machines. One you don't reach over ssh also needs `python3` or `perl`.
2. Split a connection's pane and pick an application, or pick the machine under Runs, at the foot of the launcher.
3. The launcher lists what's installed on that machine. Pick a program.

Or from a terminal here, with the connection's name:

```sh
insulr open app --connection devbox -- gitg
```

Copying, pasting, and dragging work between the program and your desktop. A file is copied from one machine to the other, up to 64 MB at once and no directories. If the connection drops, the program ends.

| If | Do this |
|---|---|
| you want to hear the program | turn on Programs run there play their sound here, when you edit the connection. The program can then record from your microphone too |
| video or 3D is slow | the machine may have no graphics card that waypipe can use. NVIDIA's own driver isn't used, as waypipe crashes with it |
| you typed the program in the connection's terminal, and nothing opened | start it from the launcher |

[Connection sources](/reference/connection-sources) has the options for waypipe, and what a source of your own needs.

## Letting agents take screenshots {#letting-agents-use-a-pane}

Let Agents Use This Pane, in the ⋮ menu, lets agents in the workspace's terminals take pictures of the pane. It's off until you turn it on, and an icon in the header shows that it's on. Agents can take screenshots of every application pane, on the Apps page in Preferences, allows it for all of them. [Agents](/automation/agents) says how they ask for one.

## Flatpak programs

Flatpak programs run in panes too, and the header says "in Flatpak". Such a program can't read the clipboard on its own, and can't ask for every key.
