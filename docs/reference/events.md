# Event kinds

Every kind of event Insulr reports, with its fields. [Events](/automation/events) says how to follow them and wait for one.

[`insulr event list --json`](/reference/insulr#insulr-event-list) prints each as one line:

```json
{"v":1,"boot":"6f1c…","seq":412,"time":"2026-11-15T03:10:22Z","kind":"terminal.exited","terminal":"9a3f…","workspace":"app1","status":0}
```

## Fields of every event

| Field | What it holds |
|---|---|
| `v` | the version of the format, 1 |
| `boot`, `seq` | which run of insulrd numbered the event, and its number in that run, from 1. `--after` takes both, as `6f1c…:412` |
| `time` | when it happened, in UTC |
| `kind` | the kind of event |
| `terminal` | the terminal's id, for an event about one |
| `workspace` | the workspace's key, for an event about one or something in it. Events from a Host view have none |

Text is on one line, without control characters. It's cut at 4,096 bytes for events about terminals, and 2,048 for those from the [windows](#windows-panes-and-tabs).

## Workspaces

| Kind | When | Fields |
|---|---|---|
| `workspace.created` | a workspace is created | |
| `workspace.deleted` | a workspace is deleted | |
| `workspace.changed` | its name, profile, directory, connection, or variables change | `renamed_from`, its key before, when that changed |

## Terminals

These come from terminals that insulrd keeps, which takes Keep panes when Insulr closes, on the Terminals page of Preferences. It's on by default.

| Kind | When | Fields |
|---|---|---|
| `terminal.opened` | a terminal opens | `pid`, `directory` |
| `terminal.exited` | its program ends | `status`, its exit status or 128 plus `signal`, and `signal` when one ended it |
| `terminal.title` | its title has changed and stayed for a second | `title` |
| `terminal.directory` | its shell says where it is | `directory`, `host` when the shell names one |
| `terminal.notification` | a program sends a notification, four a second at most | `body`, `title` when there is one |
| `terminal.bell` | its bell rings, one a second at most | |
| `terminal.state` | its [agent's state](#agents-states) changes | below |
| `terminal.hidden_input` | a password prompt or the like starts or ends | `hidden_input`, `true` or `false` |
| `terminal.progress` | a program says how far it is, one a second at most | `state`: `running`, `paused`, `failed`, `indeterminate`, or `none`. `progress`, from 0 to 100, when known |
| `command.finished` | a command ends at the shell's prompt, eight a second at most | `command`, the program's name, and `line`, the command line, when known. `status`, when the shell says it. `duration`, in seconds |

`command.finished` needs [shell integration](/panes/terminals). `terminal.hidden_input` can't see a prompt on another machine or in tmux.

```json
{"v":1,"boot":"6f1c…","seq":440,"time":"2026-11-15T03:14:40Z","kind":"command.finished","terminal":"9a3f…","workspace":"app1","command":"make","line":"make -j8","duration":12.5,"status":2}
```

### Agents' states

`terminal.state` has what the [agent](/automation/agents) said last. It's sent when any of these changes, and once a second at most while `state` and `waiting_for` stay the same. Looking at the pane of an agent that's `done` makes it `idle`, which sends one too.

| Field | What it holds |
|---|---|
| `state` | `working`, `blocked`, `done`, `idle`, or `error`, or `none` when the agent stops saying |
| `waiting_for` | with `blocked`: `permission`, `question`, or `auth` |
| `app` | the agent's name, such as `claude-code` |
| `title` | what it's working on |
| `message` | what it said last |
| `progress` | how far it is, from 0 to 100 |
| `since` | when it came to this state, in seconds since 1970 |

`waiting_for`, `app`, `title`, `message`, and `progress` are there only when the agent said them.

```json
{"v":1,"boot":"6f1c…","seq":431,"time":"2026-11-15T03:12:05Z","kind":"terminal.state","terminal":"9a3f…","workspace":"app1","app":"claude-code","message":"Bash(rm -rf build)","since":1794712325,"state":"blocked","waiting_for":"permission"}
```

## Windows, panes, and tabs

These come only while Insulr is open. Every event about a pane has `pane`, its number, and `pane_kind`: `terminal`, `browser`, `app`, `viewer`, `editor`, or `connection`. It has `terminal` too when the pane shows one that insulrd keeps.

| Kind | When | Other fields |
|---|---|---|
| `window.opened`, `window.closed` | a window opens or closes | `window`, its number, and `profile` |
| `window.changed` | a window shows another workspace or profile | `window`, `profile` |
| `pane.opened`, `pane.closed` | a pane opens or closes | `opened_by`, the terminal that opened it, and `labels`, when it has them |
| `pane.focused` | another pane is the active one | `window`, `tab` |
| `pane.renamed` | a pane is named, or its name goes | `name`, unless it went |
| `pane.colored` | a pane gets a color, or loses it | `color`, unless it went |
| `pane.attention` | a program in an application pane asks for attention, one a second at most | |
| `tab.opened`, `tab.closed` | a tab opens or closes | `tab`, which [`insulr tab list --json`](/reference/insulr#insulr-tab-list) has as `id` |
| `tab.renamed` | a tab is named, or its name goes | `tab`, `name` unless it went |
| `tab.colored` | a tab gets a color, or loses it | `tab`, `color` unless it went |
| `tab.arranged` | its panes are split, moved, stacked, resized, maximized, or closed | `tab`, `panes`, their numbers in reading order |
| `trigger.matched` | a trigger matches a line, eight a second at most for a pane | `pattern`, `action`: `notify`, `rename`, `mark`, `send`, `run`, or `secret`. The line isn't in it |
| `connection.dropped` | a pane's connection drops, and Insulr starts to [make it again](/panes/connections) | `connection`, its name, and `why` |
| `connection.back` | that connection is back | `connection`, `duration`, the seconds it was gone |
| `connection.stopped` | Insulr stops trying | `connection`, `duration` |
| `notification.sent` | Insulr notifies you about a pane, eight a second at most for a pane | `title`, `body`, in the window's language |

Names, colors, focus, and arrangements are reported once they've stayed the same for a quarter of a second, so dragging a divider sends one `tab.arranged`. A `name` is as it was typed, with `${title}` and the like in it. A new tab or pane sends only its `opened` event, whatever color or panes it opens with.

```json
{"v":1,"boot":"6f1c…","seq":452,"time":"2026-11-15T03:15:02Z","kind":"pane.renamed","terminal":"9a3f…","workspace":"app1","name":"server","pane":4,"pane_kind":"terminal"}
```

## The stream itself

These come whatever `--kind` says. Their `seq` is the last event's.

| Kind | When | Fields |
|---|---|---|
| `heartbeat` | following starts, and every 15 seconds after | |
| `missed` | events were lost: the reader fell more than 4,096 behind, or `--after` names an event that insulrd no longer has | `workspaces`, a list of keys, and `terminals`, a list with each one's `terminal`, `title`, and `workspace` |

```json
{"v":1,"boot":"6f1c…","seq":412,"time":"2026-11-15T03:20:00Z","kind":"missed","terminals":[{"terminal":"9a3f…","title":"vim notes.md","workspace":"app1"}],"workspaces":["app1","work/billing"]}
```
