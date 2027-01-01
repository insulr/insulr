# Terminals

A terminal pane runs your shell in the workspace's directory, with the workspace's [variables](/guide/environment). What runs in it keeps running when you close Insulr, and the pane is back in its place when you start Insulr again.

This page is about the built-in terminal. You can also have panes run [Ghostty, Kitty, Alacritty, or another terminal](#using-ghostty-kitty-alacritty-or-another-terminal). In a workspace whose terminals [connect elsewhere](/guide/workspaces#terminals-that-connect-elsewhere), a new terminal is a [connection](/panes/connections).

## When Insulr closes

Your terminals keep running when you quit Insulr, when you close its last window, and when it crashes, as they do under tmux. The next time you start it, they're in the same tabs, splits, and stacks, with their scrollback. A full-screen program such as Vim is where you left it, but images that programs had drawn are gone. Viewers and application panes come back too. Browsers don't.

These end what runs in a terminal:

| What you do | What ends |
|---|---|
| close a pane or a tab, or one window of several | what runs in its terminals, with programs in the background and `nohup` jobs. Insulr asks first if something is running |
| log out | every terminal, unless you turn on lingering, as below |
| restart the computer | every terminal |

To have terminals run on after you log out, such as on a computer you also reach over ssh, turn on lingering for your user:

```sh
loginctl enable-linger     # disable-linger turns it off again
```

Two settings under Session, on a profile's Terminals page in Preferences, change what's kept. They apply to terminals you open afterwards:

| Setting | When it's off |
|---|---|
| Keep panes when Insulr closes | terminals end with their window |
| End what's left when a terminal closes | programs that outlive their terminal, such as `nohup` jobs, run on after you close the pane |

### Getting back to a terminal from elsewhere

You can show a running terminal in any other one, such as over ssh from another computer:

```sh
insulr terminal                    # list them, with their ids
insulr terminal attach <id>        # show one here
insulr terminal kill --pane <id>   # end one
```

Type `~.` at the start of a line to leave the terminal running and go.

A terminal shown in two places has the size of the one you typed in last. The other shows a SIZED chip in its pane's header, and clicking the chip gives the terminal that pane's size.

## Copying and pasting

| To | Do this |
|---|---|
| copy what's selected | press <kbd>Ctrl+Shift+C</kbd> |
| paste | press <kbd>Ctrl+Shift+V</kbd> |
| paste what you selected last, without copying it | press <kbd>Shift+Insert</kbd>, or middle-click if your desktop has middle-click paste on |
| copy without the mouse | press <kbd>Ctrl+Shift+M</kbd> for [copy mode](#copy-mode) |
| copy what the last command printed | pick Copy Last Output, under Output in the pane's ⋮ menu. Copy Last Command and Output adds the command line |
| copy with colors | select text, right-click it, and pick Copy as HTML |
| change text before it's pasted | press <kbd>Ctrl+Alt+Shift+V</kbd>. It can also turn tabs into spaces and fix Windows line endings |

In a program that reads the mouse, such as Vim or htop, hold <kbd>Shift</kbd> to select text or to paste with the middle button.

### What happens to pasted text

Insulr asks before it pastes text with `sudo` in it, and shows you the text to change or cancel. These settings are under Typing, pasting, and copying, on a profile's Terminals page in Preferences:

| Setting | What it does |
|---|---|
| Ask before pasting | With sudo, Several lines, or Never. Several lines also asks about lines that would run as they're pasted. Most shells and agents wait for <kbd>Enter</kbd> instead, and it doesn't ask there |
| Strip $ and # prompts | drops the `$ ` or `# ` that instructions put before commands |
| Trim trailing whitespace | drops spaces and line breaks at the end, so that a copied line waits for <kbd>Enter</kbd> |

### Files and pictures

Paste or drop a file, and the terminal gets its path. A picture without a file, such as a screenshot you copied, is saved first and its path pasted, which is how to show one to an agent such as Claude Code. In a connection, the file is [copied to the other machine](/panes/connections#files-and-pictures).

### Programs that copy to the clipboard

Programs in a terminal can copy to your clipboard, over ssh too, as Neovim and tmux do with OSC 52. They can't read it. Let programs copy to the clipboard, in the same group of settings, turns this off for a profile, and Let Programs Copy, under Terminal in the pane's ⋮ menu, for one pane.

### Copy mode

<kbd>Ctrl+Shift+M</kbd> moves through the terminal's output with the keys of Vim. The program gets no keys until you leave.

| Keys | What they do |
|---|---|
| <kbd>h</kbd> <kbd>j</kbd> <kbd>k</kbd> <kbd>l</kbd> or the arrows | move by a character or a row |
| <kbd>w</kbd> <kbd>b</kbd> <kbd>e</kbd>, <kbd>W</kbd> <kbd>B</kbd> <kbd>E</kbd> | move by a word |
| <kbd>0</kbd> <kbd>^</kbd> <kbd>$</kbd> | go to the row's start, its first character, its end |
| <kbd>f</kbd> <kbd>F</kbd> <kbd>t</kbd> <kbd>T</kbd> and a character | go to that character, or just before it. <kbd>;</kbd> and <kbd>,</kbd> repeat |
| <kbd>gg</kbd>, <kbd>G</kbd> | go to the first or the last row |
| <kbd>H</kbd> <kbd>M</kbd> <kbd>L</kbd> | go to the top, middle, or bottom of what shows |
| <kbd>Ctrl+U</kbd> <kbd>Ctrl+D</kbd>, <kbd>PgUp</kbd> <kbd>PgDn</kbd> | move half a page, or a page |
| <kbd>Ctrl+Y</kbd>, <kbd>Ctrl+E</kbd> | scroll by a row |
| <kbd>/</kbd> <kbd>?</kbd>, then <kbd>n</kbd> <kbd>N</kbd> | search forward or back, and go on to the other matches. A capital makes it match case |
| <kbd>v</kbd> <kbd>V</kbd> <kbd>Ctrl+V</kbd> | select characters, rows, or a block |
| <kbd>o</kbd> | go to the selection's other end |
| <kbd>y</kbd> or <kbd>Enter</kbd> | copy the selection, or the row without one, and leave |
| <kbd>Y</kbd> | copy the row and leave |
| <kbd>Escape</kbd> | stop selecting, or leave |
| <kbd>q</kbd> | leave |

A number before a key repeats it, as in `3w`.

### Sending a selection

To show an agent part of a build's output, select the text, right-click it, and pick Send Selection to a Terminal…, then the agent's terminal. The text is pasted there, for you to add to before you press <kbd>Enter</kbd>. Viewers have it too.

Search in the same menu looks the text up in a browser pane.

## Finding text

<kbd>Ctrl+Shift+F</kbd> finds text in the terminal's output and scrollback. <kbd>Enter</kbd> goes to the match before, <kbd>Shift+Enter</kbd> to the one after, and <kbd>Escape</kbd> closes the bar. Its buttons match case and take a regular expression.

<kbd>Ctrl+Shift+Up</kbd> and <kbd>Ctrl+Shift+Down</kbd> scroll to the previous and the next prompt, which is a quick way to the start of a command's output.

Show Timestamps, under Output in the pane's ⋮ menu, puts the time beside each row that's written from then on.

## Links to files and web pages

<kbd>Ctrl</kbd>+click opens what's under the pointer:

| What you click | Where it opens |
|---|---|
| a web address | a [browser pane](/panes/browsers#links-from-terminals), signed in as the workspace is. With <kbd>Shift</kbd> too, your desktop's browser |
| a file and a line, such as `src/main.rs:42` in a compiler's output | the tab's [editor](/panes/editors) if it takes files, or else a viewer, at that line |
| the path of another file, or of a directory | a [viewer](/panes/viewers), if it can show it |
| another kind of link, such as `ssh://` | the app your desktop has for it, once you've checked the address |

Right-click a link to copy its address. Point at text that a program made a link to see where it goes.

### Links of your own

Links, on a profile's Terminals page in Preferences, turns other text into links. Give one a pattern, which is a regular expression, and a URL. The pattern `JIRA-(\d+)` with `https://jira.example.com/browse/JIRA-$1` links each ticket's number to its page. `$0` is all that matched, and `$1` to `$9` are its groups.

Instead of a URL, it can have a command, which runs with `sh` in the terminal's directory. Write `"$1"` there, with quotes, to keep a group one word.

## Marks in the header

A terminal's header has its number, the program it runs, and its directory. These can show beside them. A narrow pane shows the chips as icons.

| Mark | What it means | Click it to |
|---|---|---|
| braces around a dot, and a number | the [variables](/guide/environment#choosing-what-a-terminal-gets) the terminal got | choose others |
| an [agent's mark](/automation/agents) | what the agent is doing | |
| a key | a program there asks for a password | open [Type a Secret](#typing-a-secret) |
| a ring that fills up | a program's [progress](#progress) | |
| SYNC | what you type [goes to other terminals too](#typing-into-several-terminals-at-once) | leave this one out |
| READ-ONLY | what you type doesn't reach the program | type again |
| LOG | its output is [saved to a file](#saving-output) | stop |
| SIZED | another window or `insulr terminal attach` has set its size | give it this pane's size |
| KEYS | Insulr's shortcuts [go to the program](/reference/shortcuts) | take them back |
| SHORTCUTS | Insulr keeps [all its shortcuts](/reference/shortcuts) here | go back to leaving some to the program |
| RECONNECTING | a [connection](/panes/connections#when-a-connection-drops) dropped | see why, or try now |
| 2 HIDDEN | the pane is [maximized](/guide/panes#maximizing) | see the others again |

When you come back to a terminal that printed something while it was out of sight, a line such as "new since 14:02" marks where that starts for a few seconds.

Read-Only and the rest of a terminal's commands are under Terminal and Output in the pane's ⋮ menu. A right-click in the terminal has them too. When a program there reads the mouse, hold <kbd>Alt</kbd> as you right-click.

### Progress

Some programs report how far they've got, with the sequence OSC 9;4. While one does, a thin bar under the header and a ring on the pane, its tab, and its workspace fill up. They turn amber when it's paused and red when it fails.

## Titles and names

To name a terminal, double-click its title or press <kbd>Shift+F2</kbd>. The name can have these in it, which stay up to date:

| Variable | What it shows |
|---|---|
| `${title}` | the title the program sets |
| `${directory}` | the directory, such as `~/src/app` |
| `${directory_name}` | the last part of it |
| `${branch}` | the git branch there |
| `${host}` | the machine the shell is on |
| `${program}` | what's running, or the shell |
| `${workspace}` | the workspace |
| `${agent_state}`, `${agent_said}` | what an [agent](/automation/agents) there does and says |

Pane title, on a profile's Terminals page in Preferences, sets the title of terminals without a name, such as `${program} in ${directory_name}`.

## Typing a secret

Type a Secret…, in the pane's ⋮ menu, types one of the workspace's [secrets](/guide/environment#typing-a-secret) for a program that asks for a password.

When a program in a terminal out of sight asks for one, as `sudo`, `ssh`, and `gpg` do, the pane is marked as needing you and joins the [queue](/guide/notifications#the-queue). Insulr can't see a prompt on another machine or inside tmux. Password prompts, on a profile's Agents page in Preferences, turns the marks off.

## Typing into several terminals at once

Synchronize Input, in the main menu, sends what you type in one terminal of the tab to all of them. Each has a SYNC chip in its header, and clicking it leaves that one out. Read-only terminals are left out too.

To go beyond the tab, set Synchronize Input reaches, on a profile's Terminals page in Preferences, to Workspace or Profile. Every tab there that has Synchronize Input on then shares what you type.

To run a command on many machines, [connect to several at once](/panes/connections#connecting-to-several-at-once).

## Saving output

<kbd>Ctrl+Shift+S</kbd> saves the terminal's output, scrollback too, to a file.

Log Output, under Output in the pane's ⋮ menu, writes everything the program prints from then on to `~/.local/state/insulr/logs/<id>.log`, also while Insulr is closed. `less -R` shows the file with its colors. From a terminal:

```sh
insulr terminal log                     # log this terminal
insulr terminal log --file build.log    # to another file
insulr terminal log --off
```

A log can have secrets in it that a program printed.

## When a command or the shell ends

Insulr tells you when a command that ran for a while finishes out of sight. Notify When Quiet, under Output in the pane's ⋮ menu, tells you when a terminal has shown nothing new for a while. [Notifications](/guide/notifications) has the settings for both.

When you exit the shell, its pane closes. A shell or a command that fails as it starts leaves its pane open, which says how it ended.

If a program leaves the terminal garbled, pick Reset, under Terminal in the pane's ⋮ menu. Reset and Clear drops the scrollback too.

## Triggers

A trigger does something when a line of output matches a pattern, which is a regular expression. Add them under Triggers, on a profile's Terminals page in Preferences.

| Action | What it does | Its parameter |
|---|---|---|
| Notify | sends a notification | the text |
| Name the pane | gives the pane a name | the name |
| Mark the pane | marks the pane, as a bell does | |
| Type text | types into the terminal | the text, where `\n` is <kbd>Enter</kbd> |
| Run a command | runs a command with `sh` on this computer, in the terminal's directory | the command |
| Ask for a secret | opens [Type a Secret](#typing-a-secret) | |

The parameter can use `$0` and `$1` to `$9`, as [links](#links-of-your-own) do. The pattern `Listening on :(\d+)` with Notify and `Up on port $1` tells you which port a server is on. `(?i)` at the start of a pattern ignores case.

Whatever prints the line sets off the trigger, a file you `cat` or a machine you're on over ssh too. Take care with Type text and Run a command.

## Shell integration

Shell integration tells Insulr when a command starts and ends, where the prompts are, and which directory the shell is in. Copying the last output, moving between prompts, and notifications of finished commands need it.

It's on for bash, zsh, and fish, and adds nothing to your startup files. For bash and zsh it needs `vte.sh`, which most distributions install with the terminal library that Insulr uses. Shell integration, on a profile's Terminals page in Preferences, says whether it was found, and turns this off.

### Login shells

A shell doesn't read `~/.profile` when it starts, as in GNOME Terminal. If something you set there is missing in Insulr, turn on Login shells, on the same page.

## Colors, font, and cursor

These are on a profile's Terminals page in Preferences. [Preferences](/guide/preferences) has the gaps, borders, and corners of panes.

| Setting | What it does |
|---|---|
| Color scheme | picks the colors. Each scheme has a dark and a light version, which follow the style. The copy button beside it makes a scheme of your own |
| Profile color in the background | mixes a little of the [profile's color](/guide/profiles#color-and-icon) into the background, 10% to begin with |
| Font | the desktop's monospace font, unless you pick one |
| Scrollback | how many lines each terminal keeps, 4096 to begin with. At most 100,000 of them come back after Insulr closes |
| Bell | what happens when a program rings the bell: Off, to begin with, Mark to mark the pane, or Sound to play a sound too |
| Cursor shape, Cursor blinking | Block, I-beam, or Underline, blinking as the desktop says, or always or never |
| Program background | extends the background of a program such as Neovim to the edges of the pane, and to its header if you like |
| SIXEL images | shows images from programs such as chafa and yazi, if your distribution's VTE library can. Preferences says when it can't. For programs that use Kitty's graphics, use Ghostty or Kitty |

<kbd>Ctrl+=</kbd> and <kbd>Ctrl+-</kbd>, or <kbd>Ctrl</kbd> and the wheel, change the size of the text in one pane, and <kbd>Ctrl+0</kbd> resets it.

### Background

Background image, on the same page, puts a picture behind the text. Image opacity sets how much of it shows, Image blur blurs it, and Image fit sizes it. With Span, one picture is behind the whole window, and each pane shows its part.

To see the desktop through your terminals instead, lower Pane opacity, on the Window page.

### Clicking into a terminal

The first click on a terminal you aren't in only selects its pane, so that Vim or an agent doesn't move its cursor. Pass on the click that activates a pane, on the Terminals page, sends it to the program too.

## Using Ghostty, Kitty, Alacritty, or another terminal

Terminal, at the top of a profile's Terminals page in Preferences, picks what new terminal panes run. For Other, give the command that starts it, such as `foot`, and what goes before a command it should run, such as `-e`, or nothing for `foot`.

The terminal then uses its own configuration for colors, fonts, and keys. Its shells keep running when Insulr closes, and Insulr's shortcuts work as in the built-in terminal. In a workspace, links to web pages and to files that a [viewer](/panes/viewers) shows open in panes.

These need the built-in terminal:

- the button for choosing a terminal's variables. The others get those that are set in new terminals
- marks for new output, and notifications of finished commands
- <kbd>Ctrl</kbd>+click on a file and a line
- links of your own, and triggers
- copy mode, timestamps, and the rest of the terminal menus

Only the shell that the pane opens with is kept, and not those in tabs you open inside the terminal.

All of a profile's Kitty panes share one Kitty, which uses less memory, and its Ghostty panes share one Ghostty. After you change Ghostty's configuration, use its Reload Configuration.

## Opening terminals from the command line

`insulr open terminal` opens a terminal beside the one you run it in:

```sh
insulr open terminal                               # to the right
insulr open terminal --split down -- npm run dev   # below
insulr open terminal --tab --name logs -- journalctl -f
insulr open terminal --window -w ~/src/app1
insulr --workspace app1 -- htop
```

The last two open a new window, and a tab in the workspace `app1`.

The pane closes when the command ends, unless it failed. `insulr open terminal` prints the terminal's id, which `insulr terminal read`, `send`, and `wait` take. [Scripting](/automation/scripting) shows how to use them, and [insulr](/reference/insulr) has every option.

Desktops that let you choose a default terminal can use Insulr, as can programs that run `xdg-terminal-exec`.

## Terminals on another machine

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

A machine you reach over ssh can keep terminals running too, so that a shell there goes on when the connection drops or your laptop sleeps. The simplest way is a [connection that keeps its shell there](/panes/connections#keeping-the-shell-there).

You can also use the machine's terminals directly:

```sh
insulr host install devbox      # put Insulr's programs on devbox
insulr host connect devbox      # link to it over ssh
insulr host open devbox         # open an Insulr with its terminals
insulr host disconnect devbox   # end the link

insulr terminal --host devbox            # list its terminals
insulr terminal attach t1 --host devbox  # show t1, or start it
```

Installing needs no root there, and the terminals keep running after you disconnect. While the link is up, any program that runs as you on this computer can use the terminals and stored secrets there. [insulr](/reference/insulr) has the details.
