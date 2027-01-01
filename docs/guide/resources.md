# Resource usage

Insulr adds up the CPU and memory that each pane's programs use, and the ports they listen on. It shows this computer's usage at the bottom of the sidebar, and can show other machines' too.

## Finding what uses the most

Press <kbd>Ctrl+Shift+Esc</kbd>, click the Host meter in the sidebar, or pick Resource Usage in the main menu. The dialog covers every window and profile:

- a card for each machine, with its CPU, memory, and disk
- a treemap, where each pane is as large as its memory, and stronger in color the more CPU it uses
- a tree of workspaces, tabs, and panes, down to each process. Click a heading to sort by it

Double-click a pane in the treemap or the tree to go to it.

CPU is a share of one core, as in `top`, so a pane that uses two cores shows 200%. The figures refresh every 2 seconds, or as often as Refresh every says, on the General page of Preferences.

A pane counts the programs it started, and what those started. It doesn't count:

- containers, which their engine starts, and not the pane
- programs that have detached from the pane
- what runs on the other end of a connection, unless that end [reports it](#usage-from-inside-a-connection)

## The Host meter

At the bottom of the sidebar are this computer's CPU, memory, and disk, with any [other machines](#other-machines) under it. Disk is the root filesystem. Point at a bar for the amounts.

Point at a machine's name for an × that hides it, and Show, on its card in Resource Usage, brings it back. Host usage, under Sidebars on a profile's Window page in Preferences, hides the whole meter.

## Figures in the window

The Resource usage group, on a profile's Window page in Preferences, shows the figures as you work. All four are off to begin with:

| Switch | Where they show |
|---|---|
| Pane headers | in each pane's header, as `0.4% 140M`, with its processes and ports |
| Tab sidebar | in each tab's row, with a mark while something listens on a port |
| Workspace list | under each workspace's name |
| Header bar | in the header bar, for the whole profile |

Resource usage figures, under it, picks which figures those are: CPU, Memory, Processes, and Listening ports. The workspace list and the header bar have only the CPU and memory. Tab figures on a second line puts a tab's figures under its name.

Rest the pointer on a pane's figures for a list of its processes. There you can stop a process, or kill it with <kbd>Shift</kbd> held, copy its command line, and open a port in a browser pane.

## Ports

Panes show the TCP and UDP ports that their processes listen on. To open one in a browser pane, open the command palette and type its number: Open :3000 is there while something in the workspace listens on it.

A server started with `sudo` shows no ports, as Insulr can't read them, and neither does a container.

## Other machines

### Other hosts

To see a machine under Host and in Resource Usage, add it to Other hosts, on a profile's Window page in Preferences. It takes a name, and a command that runs `sh` there:

```sh
ssh devbox sh
docker exec -i box sh
kubectl exec -i pod -- sh
```

The machine has to run Linux and have `awk`, and `ssh` has to log in without asking for anything, as with a key in your agent. When the command fails, the card says what it printed, and Insulr tries again by itself.

### A workspace's machine

For a workspace whose [terminals connect elsewhere](/guide/workspaces#terminals-that-connect-elsewhere), turn on Show the connected machine's usage in its settings. The switch is there for connections picked from a list, such as ssh hosts and Docker containers. [Connection sources](/reference/connection-sources) says how to have it for others.

### Usage from inside a connection

A connection picked from a list also reports what its shell runs, so its pane's figures are those of the programs there, after the machine's name. The machine shows under Host while it does.

For a shell you got to another way, such as with `ssh` in a terminal, pick Report Usage From Here in the terminal's menu. It types a short script into the shell, which has to be bash, zsh, or sh. To have a machine always do it, print the script, install it there, and run it as `insulr-usage &` in your shell's startup file:

```sh
insulr script usage-reporter > insulr-usage
```

This works in the built-in terminal, and not in others such as Kitty.

## From the command line

`insulr pane list --usage` lists the CPU, memory, and ports of each pane.
