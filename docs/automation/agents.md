# Agents

Insulr shows what the AI agents in your terminals are doing, and tells you when one needs you. An agent can also use Insulr itself: open panes, run commands in other terminals, and use a browser pane that you let it into.

Builds, deploys, and other programs that take a while can [show their state](#builds-and-other-programs) the same way.

## What you see

An agent's pane, its tab, and its workspace each get a mark for its state:

| State | When | Its mark |
|---|---|---|
| Needs you | it waits for permission, an answer, or a sign-in | an amber plate with pause bars, a question mark, or a key |
| Failed | it stopped with an error | a red cross |
| Done | it finished, and you haven't looked at its pane since | a tick |
| Working | it's working | a ring with a turning arc |
| Idle | it has nothing to do, or you've seen what it did | a thin ring, on its pane only |

A pane that needs you or failed also has a colored band across its header, which says how long it has waited and what the agent said.

You get a desktop notification when an agent needs you, and when one finishes or fails out of sight. <kbd>Ctrl+Alt+Q</kbd> lists every pane that's waiting for you, and <kbd>Ctrl+Alt+N</kbd> goes to the next one. [Notifications](/guide/notifications) has more on both.

## Getting an agent to report

Insulr shows only what an agent reports. Claude Code reports by itself, from version 2.1.

Most other agents have hooks, which run a command at certain points. In a terminal in Insulr, ask the agent to do it:

> Run `insulr agent guide`, and set up its hooks for yourself.

To write the hooks yourself, have them run these:

| When | Command |
|---|---|
| a prompt arrives, or before a tool runs | `insulr agent state working --app NAME` |
| it waits for permission | `insulr agent state blocked --waiting-for permission` |
| it asks a question | `insulr agent state blocked --waiting-for question` |
| a turn ends | `insulr agent state done --message-field last_assistant_message` |
| a turn fails | `insulr agent state error` |
| the session ends | `insulr agent state clear` |

`--message-field` takes the agent's message from that field of the JSON the hook gets on its standard input, and `--message TEXT` gives it directly. The command does nothing outside Insulr and never fails, so the hooks are safe to keep for other terminals.

On another machine without `insulr`, a hook can print the state to its terminal, over ssh or in a container:

```sh
printf '\033]7501;state=done\033\\' > /dev/tty
```

[OSC 7501](/reference/compatibility#osc-7501) has everything it can say. Reports need Keep panes when Insulr closes, on the Terminals page of Preferences, which is on by default.

### Builds and other programs

This function for bash and zsh shows a command as working while it runs, and then as done or failed until you look at the pane. It works over ssh too:

```sh
# Usage: progress cargo build --release
progress() (
    printf '\033]7501;state=working:app=%s:msg=%s\033\\' "$1" \
        "$(printf 'Running %s' "$*" | base64 -w0)" > /dev/tty
    "$@"
    code=$? state=done
    [ "$code" -eq 0 ] || state=error
    printf '\033]7501;state=%s:app=%s:msg=%s\033\\' "$state" "$1" \
        "$(printf '%s exited with %s' "$1" "$code" | base64 -w0)" > /dev/tty
    exit "$code"
)
```

Inside tmux, turn on its `allow-passthrough` option and wrap the sequence: `\033Ptmux;`, the sequence with each `\033` doubled, then `\033\\`.

## Choosing what shows

The Agents page of Preferences sets these for a profile:

| Setting | What it does |
|---|---|
| Read agent status | shows agents' states at all |
| States | sets the colors, and whether Done and Working show. Password prompts marks a terminal out of sight that asks for a password as needing you |
| Where it shows | picks the places for the mark, the color, and the agent's message: the pane header, the tab, the workspace list, the window title, and the header bar |
| Messages while working | shows what an agent says while it works too, and not only once it stops |

The desktop notifications and their sounds are on the Notifications page.

A pane's or tab's name can hold `${agent_state}`, what its agent is doing in a word or two, and `${agent_said}`, what it said.

## Letting an agent use Insulr

`insulr agent guide` prints a short guide to Insulr's commands for agents. Tell an agent to run it, or install it as a skill, which agents then find by themselves:

```sh
insulr agent guide --install
```

It asks first, and writes to `~/.claude/skills/insulr` and `~/.agents/skills/insulr`. Run it again after an upgrade.

The guide tells an agent to leave these alone unless you ask: secrets, workspaces, terminals it didn't open, its own hooks, and signing in, buying, sending, or deleting in a browser pane.

An agent opens panes, and reads and types into terminals, with the commands in [Scripting](/automation/scripting). `insulr` refuses to read or type into a terminal of another workspace. That keeps an agent from wandering, and [doesn't stop a program that means harm](/automation/scripting#which-terminals-a-command-reaches).

To show an agent part of another terminal's output or of a file in a viewer, select it and choose Send Selection to a Terminal… in the menu. It's pasted at the agent's prompt, and you press Enter.

An agent can read this manual too: [`/llms.txt`](/llms.txt) lists its pages, `/llms-full.txt` has them all in one file, and each page is also there as Markdown, such as `/guide/install.md`.

## Letting an agent use a browser pane

[Experimental](/reference/compatibility#experimental): this may change or go in any release, and the release notes say when.

An agent can read and use a built-in browser pane of its workspace once you choose Let Agents Use This Pane in the pane's ⋮ menu. The pane is signed in as you, and an agent there can do what you can. Agents can use every browser pane, on the Browsers page of Preferences, lets them into all of a profile's.

```sh
insulr browser read                      # the page's address, title, and text
insulr browser snapshot                  # what can be used on it, such as: - button "Save" [ref=e3]
insulr browser click e3
insulr browser fill e5 'ada@example.com'
insulr browser eval 'document.title'     # runs JavaScript in the page
insulr browser console                   # what the page logged, and its errors
insulr browser screenshot page.png       # --full for the whole page
```

They use the pane in the agent's tab that lets agents in, or else the only one in the workspace. `--pane` picks another. [`insulr browser`](/reference/insulr#insulr-browser) has every option.

### Asking for a pane

An agent asks you for a pane with `insulr pane request-access`. Insulr asks you in the pane's window, and only you can answer. An agent can't turn on the settings for every pane either.

## Pictures of panes

An agent can take a picture of its pane, others in its workspace, or a whole tab:

```sh
insulr pane screenshot pane.png
insulr pane screenshot --pane 4 --pane 5 panes.png
insulr tab screenshot tab.png
```

Browser and application panes need Let Agents Use This Pane first. Agents can take screenshots of every application pane, on the Apps page of Preferences, allows all of a profile's. `--show` brings a pane that isn't showing forward.
