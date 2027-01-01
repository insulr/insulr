# Connections

A connection pane is a terminal somewhere else: on another machine over ssh, in a container, in a Kubernetes pod, or wherever a command takes you. It lists the machines and containers it finds, and you pick one.

## Connecting

Split a pane and press <kbd>C</kbd>, as [Panes](/guide/panes#splitting) describes. The pane lists what you used lately, what you've saved, and what Insulr finds:

- the hosts in `~/.ssh/config`
- running Docker and Podman containers, and Docker Sandboxes
- the running pods of kubectl's current cluster
- the shells on this computer

Type to find one, or type a command, such as `ssh me@devbox`.

| Keys | What they do |
|---|---|
| <kbd>Enter</kbd> | connect |
| <kbd>Tab</kbd> | mark it, to [connect to several](#connecting-to-several-at-once) |
| <kbd>Ctrl+E</kbd> | save the connection, or edit a saved one |
| <kbd>Shift+Delete</kbd> | delete a saved one, or forget one you used lately |
| <kbd>Ctrl+R</kbd> | list them again |
| <kbd>Menu</kbd>, or a right-click | show the rest, such as connecting in a new tab |

Saved connections and those you used lately are in the command palette too, as Connect to and the name.

When you save a connection, you give it a name, and can pick a color for the headers of its panes, such as red for production.

To have every terminal of a workspace open somewhere else, set it [in the workspace](/guide/workspaces#terminals-that-connect-elsewhere).

### Connecting to several at once

Mark each one with <kbd>Tab</kbd> or <kbd>Ctrl</kbd>+click. <kbd>Enter</kbd> then opens them as tabs of one pane, and <kbd>Shift+Enter</kbd> side by side. Turn on Synchronize input, in the bar at the bottom, to type in all of them at once, such as `sudo apt upgrade` on every server.

## Once you're connected

The pane works as any [terminal](/panes/terminals) does.

- A split of it connects to the same place, unless you pick a kind of pane.
- The pane closes when you exit the shell. When the connection fails, the pane stays and says why. <kbd>Enter</kbd> connects again, and <kbd>Escape</kbd> goes back to the list.
- Connect to Another…, in the pane's ⋮ menu, shows the list again.

### Splitting where the other end is

A split starts in the directory that the first shell is in, on the other machine too, once the shell there says where it is. fish does by itself. For bash or zsh, add this to its startup file on that machine:

```sh
# in ~/.bashrc
PROMPT_COMMAND+=('printf "\e]7;file://%s%s\e\\" "$HOSTNAME" "$PWD"')

# in ~/.zshrc
precmd() { printf '\e]7;file://%s%s\e\\' "$HOST" "$PWD" }
```

Clicking a path that doesn't start with `/` or `~`, and coming back to the same directory after a drop, need it too.

### When a connection drops

A shell over ssh connects again by itself when the connection drops, such as after your laptop sleeps or changes networks. Meanwhile, the pane's header shows RECONNECTING. Press <kbd>Enter</kbd> to try at once, or <kbd>Escape</kbd> to stop trying. What you type before it's back goes nowhere.

It's a new shell, so what ran in the old one is gone, unless you run something like tmux there or [keep the shell there](#keeping-the-shell-there).

Some connections wait for you to press <kbd>Enter</kbd> instead:

- those where ssh would ask for something, such as a password or a touch of a security key. Use a key from an agent, or one without a passphrase
- those that run a command there rather than a shell, such as `ssh -t devbox htop`
- those that don't use ssh directly, such as containers, pods, and mosh

To have all of them wait, turn off Reconnect dropped connections, on a profile's Connections page in Preferences.

### Keeping the shell there

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

A machine you reach over ssh can keep your shell running, so that nothing in it is lost when the connection drops, your computer restarts, or Insulr closes. The pane shows the same shell again once it's connected.

Right-click the connection in the list and pick Keep Its Shell Running on the machine. The list then says Keeps running beside it. For all of a workspace's terminals, turn on Keep terminals running, in [the workspace's settings](/guide/workspaces#terminals-that-connect-elsewhere).

It needs Insulr on that machine, and the pane offers to install it, without root. A pin in the pane's header shows that the shell is kept there. Shells you had open before stay as they were.

Closing the pane ends the shell. Quitting Insulr doesn't.

## Files

### Files and pictures

Paste or drop a file on the pane, and it's copied to the machine and its path there is typed. This works for pictures too: copy a screenshot and paste it into Claude Code on another machine or in a container.

It takes up to 64 MB at once, and no directories. The copies go to a directory in `/tmp` there. Other users of that machine can't list it, but can read a file whose path they know.

### Paths in its output

<kbd>Ctrl</kbd>+click a path in the output, such as `src/main.rs:42`, and Insulr asks what to do with it:

| Choice | What it does |
|---|---|
| Fetch a Copy | copies the file here and opens it, as read-only |
| Open Here | opens the same path on this computer, for a container that shares your files |
| Copy Path | copies the path |

Tick Always do this to have it do the same from then on. To change that later, set File links, in the settings of the saved connection or the source. File links on a profile's Connections page in Preferences is for those that don't say.

### Programs with windows

[An application pane](/panes/applications#on-another-machine) can run a program on the machine and show its windows here.

## Variables in connections

A connection's command gets the workspace's [variables](/guide/environment), and whether they arrive on the other side depends on it:

| Connection | What arrives |
|---|---|
| Docker, Podman, Docker Sandboxes | all of them |
| SSH hosts | those that the server accepts. For `MYVAR`, add `AcceptEnv MYVAR` to `/etc/ssh/sshd_config` there, and restart sshd |
| Kubernetes pods | none. [Connection sources](/reference/connection-sources#examples) has a way to pass them, which puts their values on a command line that others can see |

A command of your own passes none unless it has `{env}` in it. When you save it, say how to pass each variable in the field for that, such as `-e {name}` for Docker.

## Changing what's listed

Each group in the list is a source: a command that lists connections, and how to connect to each. Sources…, in the list's menu, turns them on and off, reorders them, and changes them. Preview shows what one lists. The Connections page in Preferences has them too.

For Docker, Podman, sandboxes, and pods, Shells says which shell to open. It's your login shell there, or else zsh, bash, or sh, whichever is there first.

You can add a source of your own, such as for the services of a Compose project. [Connection sources](/reference/connection-sources) has every field, and examples.

## In another terminal

When you use [Ghostty, Kitty, Alacritty, or another terminal](/panes/terminals#using-ghostty-kitty-alacritty-or-another-terminal), connections run in it as well, after the same list. Pasting files and clicking paths then work as that terminal does them, on this computer.

## From the command line

```sh
insulr connection                  # list what panes offer
insulr open connection devbox      # connect to one
insulr connection disable podman   # turn a source off

insulr connection save db --command "ssh -t prod psql app"
insulr connection delete db
```

[insulr](/reference/insulr) has every option.
