# Notifications

Insulr tells you when something happens in a pane you aren't looking at: a command finished, or an AI agent is waiting for you. While you're in another app, that's a desktop notification. The queue lists the panes that need you, and the history has everything Insulr told you.

## What you're told about

| What happened | When you're told |
|---|---|
| An [agent](/automation/agents) needs you | always |
| An agent is done, or failed | when its pane is out of sight |
| A command finished | when its terminal is out of sight and it ran for 10 seconds or more. The notification has its exit status if it failed |
| A program rang the bell, or asked for attention | when you turn on When a program rings the bell, and its pane is out of sight |
| A terminal went quiet | when you turn on Notify When Quiet in its menu, and it has shown nothing new for 10 seconds out of sight |
| A line matched a [trigger](/panes/terminals) | when the trigger's action is to notify |

A pane is out of sight when another tab or workspace covers it, or when you're in another window.

Clicking a notification goes to its pane. Each pane has one at a time, and its next one replaces it.

While you're using Insulr itself, it doesn't interrupt you: marks on the pane show what happened, and the history keeps it. Notifications, under While Insulr is in use on a profile's Notifications page in Preferences, picks a toast in the window or a desktop notification instead. A toast has buttons to go to the pane and to [preview](/guide/navigation) it.

Programs can send notifications of their own through the terminal, as Claude Code does. Insulr only keeps those in the history, unless Programs' own notifications says to show or ignore them.

## The queue

The queue is every pane of the profile that needs you, in every window, in this order:

1. panes whose agent waits for you, and terminals out of sight that ask for a password
2. panes whose agent failed
3. panes whose agent is done
4. panes with [new output](#new-output)

Within each, the one that has waited longest is first. <kbd>Ctrl+Alt+N</kbd> goes to the next one, wherever it is.

A pane leaves the queue when you go to it. One whose agent waits for you, or that asks for a password, stays until it has its answer.

The bell in the header bar shows how many panes are in each state. Click it or press <kbd>Ctrl+Alt+Q</kbd> to list them, with what each agent said:

| Keys | What they do |
|---|---|
| <kbd>Enter</kbd> | go to the pane |
| <kbd>Shift+Enter</kbd> | [preview](/guide/navigation) the pane, to answer an agent there. <kbd>Escape</kbd> comes back to the list |
| <kbd>Delete</kbd> | take the pane out of the queue without going there |
| <kbd>Shift+Delete</kbd> | put the pane last among those like it |
| <kbd>Ctrl+Shift+Delete</kbd> | take out every pane listed |
| <kbd>Ctrl+Alt+A</kbd> | list the panes of every profile, or only this one's |
| <kbd>Ctrl+Tab</kbd> | switch to the history |

Typing narrows the list. Agents that are working or idle are folded away at its end.

To keep the queue in view, turn on Queue, under Sidebars on the profile's Window page in Preferences. It's then in the sidebar, above the Host meter.

### New output

When a terminal out of sight shows something new, its tab's and workspace's names turn bold, with a mark beside them of three lines and a dot, and its pane joins the queue. A pane whose agent says what it's doing isn't marked.

If that's too much, change it under New output on the profile's Notifications page:

| Setting | What it does |
|---|---|
| Mark new output | At once, Once it settles, or Off. Once it settles waits until the output has stopped, which suits programs that draw all the time they work |
| Joins the queue | off, panes with new output are marked but aren't in the queue |

### On the desktop

- Docks that show counts on icons, such as Dash to Dock, Ubuntu's dock, and Plasma's task manager, show how many panes are in the queue.
- Where the panel has a tray, Insulr has an icon there, with a dot while panes need you. GNOME needs the AppIndicator extension for it. Click it to go to Insulr, middle-click it for the first pane in the queue, or open its menu for the list.

Both count every profile, and the General page of Preferences turns them off.

## The notification history

<kbd>Ctrl+Alt+H</kbd> lists what Insulr told you in the last week, newest first, with what you haven't read in bold. It also has the programs' own notifications, programs that failed, with the last lines they printed, and errors in Insulr itself. What happened while Insulr was closed is under a heading of its own.

| Keys | What they do |
|---|---|
| <kbd>Enter</kbd> | go to the pane, or for an error in Insulr, open its report |
| <kbd>Shift+Enter</kbd> | preview the pane |
| <kbd>Delete</kbd> | clear the notification |
| <kbd>Ctrl+Shift+Delete</kbd> | clear all of those listed |
| <kbd>Ctrl+Tab</kbd> | switch to the queue |

<kbd>Ctrl+Alt+Shift+N</kbd> goes to the pane of the latest one you haven't read. That one also shows in amber under its workspace's name in the sidebar.

The history has the names of commands and what agents said, in a file that only you can read. Turn off Keep after closing to have it in memory only.

## Settings

These are on a profile's Notifications page in Preferences:

| Group | Setting | To begin with |
|---|---|---|
| Agents | Needs you, Done or failed: each on or off, with or without a sound | on, without a sound |
| Terminals | When a command finishes | on |
| | Once it has run for | 10 seconds |
| | When a program rings the bell | off |
| | Quiet for, which is for Notify When Quiet | 10 seconds |
| | Programs' own notifications: Kept, Said, or Ignored | Kept |
| New output | Mark new output | At once |
| | Settles after | 2 seconds |
| | Ignore output after hiding, as programs often redraw then | 2 seconds |
| | Joins the queue | on |
| Queue | Beside the bell in the header bar: Marks, Count, or Hidden | Marks |
| While Insulr is in use | Notifications: History only, Toast, or Desktop | History only |
| | Toasts stay for | 3 seconds |
| History | Latest unread under workspace names | on |
| | Keep after closing | on |
| | Keep for, and at most 200 notifications | 7 days |

Notifications of commands need [Shell integration](/panes/terminals), and those of agents need Read agent status, on the Agents page. Both are on to begin with. From a terminal, [`insulr queue`](/reference/insulr) and [`insulr notification`](/reference/insulr) list the same.
