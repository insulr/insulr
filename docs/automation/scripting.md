# Scripting

The `insulr` command does from a script what you do in the window: it opens panes, runs commands in terminals, waits for them, and changes workspaces and preferences. [insulr](/reference/insulr) lists every command and option, and `insulr COMMAND --help` describes one.

Run in one of Insulr's terminals, a command acts on that pane. Run anywhere else, it acts on the active pane of the window used last. `--pane` picks another, by its number or its terminal's id.

Commands about terminals, workspaces, variables, connections, and events work [with no window open](/reference/insulr#with-no-window-open) too.

## Opening panes

```sh
insulr open terminal --split down -- npm run dev   # below this pane, running a command
insulr open terminal --tab --name logs -- journalctl -f
insulr open terminal --window -w ~/src/app1        # in a new window, in that directory
insulr open browser :5173                          # a page from a port here
insulr open editor src/main.rs:42                  # a file, at a line
insulr open viewer docs/plan.md
insulr open app -- gitg                            # a program with windows
insulr open connection --tab devbox                # a connection, by name
insulr layout apply dev                            # a saved layout, as new tabs
```

A pane opens to the right of the one you're in, unless `--split`, `--stack`, `--tab`, `--window`, or `--peek` says where. A terminal closes when its command ends well, and stays open when it fails.

`--reuse` shows a page or a file in a pane that's open already, when there's one:

```sh
insulr open browser --reuse :5173
insulr open editor --reuse src/main.rs:42
```

`insulr open terminal` prints the new terminal's id, and the others print the pane's number. Keep it, and give it to `--pane`:

```sh
id=$(insulr open terminal -- npm run dev)
insulr terminal wait --pane "$id" --match 'ready in'
```

## Running a command and waiting for it

`insulr open terminal --wait` runs a command in a pane of its own, and exits as the command did:

```sh
insulr open terminal --split down --wait -- cargo test && git push
```

`insulr terminal send --wait` runs a command line in a terminal that's open. It waits for the shell to be at its prompt, prints the command's output, and exits as the command did:

```sh
insulr terminal send --pane "$id" --wait 'make' && ./deploy.sh
```

It needs [shell integration](/panes/terminals), and exits with 8 without running anything when the shell doesn't mark its prompt.

## Reading a terminal

```sh
insulr terminal read --pane "$id"                   # its screen, as text
insulr terminal read --pane "$id" --scrollback 200  # and up to 200 lines above
insulr terminal read --pane "$id" --last-command    # what the last command printed
insulr terminal read --pane "$id" --follow          # each line from now on, until the program ends
```

## Waiting for a terminal

`insulr terminal wait` waits for one of these, and `--timeout 10m` gives up after a time:

```sh
insulr terminal wait --pane "$id" --match 'ready in'  # it shows text that matches
insulr terminal wait --pane "$id" --settled 3         # it has shown nothing new for 3 seconds
insulr terminal wait --pane "$id" --exit              # its program ends. Exits as it did
insulr terminal wait --pane "$id" --prompt            # its shell is at its prompt
insulr terminal wait --pane "$id" --state done        # its agent is done
```

To wait for something else, such as a pane closing, use [`insulr event wait`](/automation/events#waiting-for-one-event).

## Typing into a terminal

```sh
insulr terminal send --pane "$id" 'npm test\n'                    # \n is Enter
insulr terminal send --pane "$id" --key C-c --key Up --key Enter  # keys
insulr terminal send --pane "$id" --secret API_KEY                # a variable's value, not printed
insulr terminal paste --pane "$id" shot.png                       # a file, copied to where the pane connects
```

To give an agent a prompt, use `--when-idle`. It waits until the agent isn't working and nothing is half typed at its prompt, then sends the text. With `--wait` too, it returns once the agent has ended its turn:

```sh
insulr terminal send --pane "$id" --when-idle --wait 'Fix the failing test' --timeout 30m
```

It exits with 4 when the agent needs you, and with 5 when no agent runs there.

## Finding and closing panes

```sh
insulr pane list                        # every pane, with its number, terminal, and title
insulr pane list --json | jq -r '.[] | select(.kind == "browser") | .url'
insulr terminal list                    # every terminal, in a window or not
insulr pane focus 4
insulr pane close 4                     # asks you while it runs something
insulr pane close --opened-by --yes     # every pane this terminal opened, without asking
```

A pane that a script opened for a command runs something until the command ends, so a script needs `--yes` to close it. Without it, Insulr asks you in its window, and the command exits with 7 when you haven't answered in 20 seconds. `--opened-by` leaves the panes you've used since, and says which.

[Labels](/reference/insulr#insulr-pane-label) mark panes for a script to find again, and show nowhere in the window.

## Changing panes, tabs, and preferences

```sh
insulr pane rename --pane 4 build
insulr pane move --pane 4 tab           # to a new tab. Also: window, right 7, stack 7, swap 7
insulr pane change-to --pane 4 editor
insulr tab arrange main-stack
insulr tab color --pane 4 teal
insulr workspace show app1
insulr queue list                       # the panes waiting for you
insulr notification mark-read
insulr preferences set terminal_scrollback 50000
```

`insulr action run` does what a [shortcut](/reference/shortcuts) does, in the window used last. `insulr action list` lists them:

```sh
insulr action run go-to-tab 3
insulr action run maximize-pane --pane 4
```

## Which terminals a command reaches

A command run in one of Insulr's terminals reads and types only in terminals of the same workspace, and one in the Host view only in the Host view's. A command run anywhere else reaches every terminal. One in a tmux server that outlived the terminal it started in reaches none.

This keeps an agent from wandering into another workspace, whose screens can show secrets. It isn't protection from a program that means harm: any program that runs as you can get around it. The [threat model](/development/threat-model) has the rest.

## Exit codes

A command exits with 0 when it worked, 1 for an error, and 2 when it's written wrong. These are worth telling apart in a script:

| Code | Meaning |
|---|---|
| 3 | the terminal isn't there, or has ended |
| 4 | the agent there needs you |
| 7 | Insulr asked you something, and you haven't answered yet |
| 124 | the time ran out |

[All of them](/reference/insulr#exit-codes) are in the reference. A script keeps working through upgrades as [Compatibility](/reference/compatibility) says.
