# Events

Insulr reports what happens as events: a command finishing, a terminal opening, an agent that needs you. A script can follow them, or wait for one. [Event kinds](/reference/events) lists them all.

This one sends each terminal's notifications on through `notify-send`:

```sh
insulr event list --follow --json --kind terminal.notification |
  jq --unbuffered -r 'select(.kind == "terminal.notification") | "\(.workspace // "Host"): \(.body)"' |
  while read -r said; do notify-send Insulr "$said"; done
```

## Following events

`insulr event list` prints the last 4,096 events, one a line. `--follow` prints each as it happens instead.

| Option | Which events |
|---|---|
| `--kind KIND` | those of this kind. Give it again for more |
| `--workspace NAME` | those of this workspace, its terminals, panes, and tabs |
| `--where FIELD=VALUE` | those with this value. `FIELD!=VALUE` for any other |
| `--after BOOT:SEQ` | those after this one |

In a script, use `--json`, which prints each event as an object:

```json
{"v":1,"boot":"6f1c…","seq":412,"time":"2026-11-15T03:10:22Z","kind":"terminal.exited","terminal":"9a3f…","workspace":"app1","status":0}
```

Some come only from Insulr's windows, such as those about panes, tabs, and triggers, so they stop while Insulr is closed. `command.finished` needs [shell integration](/panes/terminals).

No event has a secret's value or a terminal's output, except for the line in which ssh says that a connection dropped. Titles, directories, command names, and the text of notifications are in them.

## Waiting for one event

`insulr event wait` waits for the next event of a kind, and prints it as JSON:

```sh
insulr event wait terminal.exited --pane "$id" --timeout 10m | jq .status
insulr event wait command.finished --where command=make --where status!=0
```

It exits with 124 when the time runs out. To wait for what a terminal shows, or for its agent, use [`insulr terminal wait`](/automation/scripting#waiting-for-a-terminal).

A script that does something and waits for what comes of it can miss an event that's quick. Take a cursor first, and wait from there:

```sh
cursor=$(insulr pane list --json --cursor | jq -r .cursor)
insulr pane close 3
insulr event wait pane.closed --after "$cursor" --where pane=3 --timeout 5
```

## Not missing any

`boot` and `seq` say where an event is in the stream. A script that keeps them can start again where it stopped, with `--after BOOT:SEQ`. To start from what's there and follow the changes, take the cursor from `insulr pane list --json --cursor` or `insulr terminal list --json --cursor`.

Two kinds are about the stream itself, and come whatever `--kind` says:

| Kind | What it says |
|---|---|
| `heartbeat` | the stream is alive. It comes every 15 seconds, with `--json` only |
| `missed` | events were lost: the script fell more than 4,096 behind, or insulrd restarted. It lists the workspaces and terminals there are, to start again from |

`--follow` goes on when insulrd restarts, and gives up when it has been gone for 30 seconds. Frequent events are held back: a terminal reports at most one bell, four notifications, and eight finished commands a second, and its title once it has settled.
