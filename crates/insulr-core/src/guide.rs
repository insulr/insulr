//! The guide that teaches an AI agent running in one of Insulr's terminals
//! what it can do there: `insulr agent guide` prints it, and `insulr agent
//! guide --install` writes it as a skill. A test in `insulr` checks that it
//! has each of its commands, or says why it leaves one out.

/// The skill's name, and its directory's.
pub const NAME: &str = "insulr";

/// What decides whether an agent reads the rest: the one line of a skill
/// it sees in every session.
pub const DESCRIPTION: &str = "Use when INSULR_PANE or INSULR_TERMINAL is set in the environment. You are then in a pane \
of Insulr, a desktop app, and can open terminals, viewers, editors and web pages beside yourself, read and use a browser \
pane the person lets you, read, wait on and type into other terminals, and report what you're doing.";

/// The guide itself.
pub const GUIDE: &str = r#"You are running in a pane of Insulr, a desktop app of workspaces, tabs and
split panes. `INSULR_WORKSPACE` names the workspace, `INSULR_PANE` is this
pane's number and `INSULR_TERMINAL` this terminal's id. A terminal's id is
16 hex characters. `--pane` takes a pane's number or a terminal's id, as it
is, and without it a command acts on your own pane.

Each command is a noun and a verb, as `insulr pane close`, except
`insulr open KIND`, which opens a pane. `insulr NOUN --help` lists a noun's
verbs.

## Run things beside you

Run one-off commands (a build, the tests, a search) in your own terminal.
Open a pane only for what keeps running (a dev server, a watcher, logs) or
what the person should see, and name it with `--name`. `insulr open
terminal` prints the new terminal's id:

    id=$(insulr open terminal --split down --name 'dev server' -- npm run dev)
    insulr open terminal --tab --name logs -- journalctl -f
    insulr open terminal --window -w ~/src/other
    insulr open terminal --split down --wait -- cargo test   # prints its id, returns once it ends, exits as it did

Every pane opens beside yours, to its right, unless you say `--tab`,
`--window`, `--split SIDE`, `--stack` or `--peek`, which shows it over the
window, in no tab, and closes when its program ends; the person can hide it
with Escape, still running. `--split` takes right, down, left
or up, or auto for the longer side of your pane. A terminal's pane closes
when its command ends well; one that fails stays open and shows how it
ended. Start in another directory with `-w DIR`, in another workspace with
`--workspace NAME`, and beside another pane with `--pane PANE`. With
`--json`, every kind prints `{"pane": N, "terminal": ID}`, the pane's number
and its terminal's id or `null`, and so does `--reuse`.

What you open leaves the person's focus where it is, so it never takes
their typing: a tab you open isn't shown and a pane you stack goes behind.
Add `--focus` when the person should look at it now. `--label KEY=VALUE`
marks a pane for you to find again in `insulr pane list --json`.

Once you're done, close the panes you opened, unless the person wants
them. Insulr keeps which terminal opened each pane (`opened_by` in `insulr
pane list --json`), so this closes yours and no others. It leaves open,
and names, any the person has typed or clicked in since, as theirs now:

    insulr pane close --opened-by --yes
    insulr pane close --pane "$id" --yes          # or one of them

`--yes` ends what still runs in them, as a dev server does. Without it, a
dialog over the person's window asks them first, and exit 7 means they
haven't answered: the panes are still open, and the dialog is still up.
A program in an application pane may ask them whether to save, in its pane,
which is exit 7 too. With `--yes`, what isn't saved in it is lost.

Never close panes you didn't open unless the person asks.

`insulr open app` shows a program's windows in an application pane beside
you. With `--here` it runs in your terminal, where you see what it prints
and can stop it, and a pane opens for each window it shows:

    insulr open app --here -- cargo run           # a program you're building; Ctrl+C stops it
    pane=$(insulr open app -- gitg)               # Insulr runs it; prints the pane's number
    insulr open app --wait -- meld a.txt b.txt    # returns once it's closed
    insulr open app --connection devbox -- gitg   # on the machine devbox reaches

X11-only programs don't show in panes. `--connection NAME` runs the
program on the machine a connection reaches, with its windows here;
`insulr connection list` names the connections.

## Show the person a file or a page

`open` makes a new pane each time. `--reuse` shows the file or page in a
pane of that kind that's already there, and opens one only when there's
none. Markdown renders with tables, diagrams and math, and CSV and TSV
files as tables. Images, video, audio and PDFs show as they are. Without a file, a viewer shows the
directory you're in:

    insulr open viewer --reuse docs/plan.md       # in a viewer of your tab, else a new one

A file to change, in the workspace's editor (the one already open there
when it takes files, else a new one beside you), and a page, in the
workspace's browser, which has its sign-ins. A page leaves the focus
where it is. It opens as a new browser tab in a browser pane of your tab,
or in pane N with `--reuse=N`, and `--replace` shows it in place of the
page there instead:

    insulr open editor --reuse src/main.rs:42
    insulr open browser --reuse :5173             # that port on this computer; or a URL, or a file
    insulr open browser --reuse=4 --replace :5173/login

## Use the workspace's browser

Once the person lets you, from a browser pane's menu (Let Agents Use This
Pane) or in Preferences, you can read and use that pane. To ask them:

    insulr pane request-access [--pane N]    # asks in Insulr; only the person can answer

It exits 0 once you may, 1 when they say no, and 7 when nobody answered
within 20 seconds (`--timeout DURATION` changes that): the question stays
up, so tell the person and try again later. Then:

    insulr browser read                      # its address, title, selected text and text
    insulr browser snapshot                  # what can be used, a line each: - button "Save" [ref=e3]
    insulr browser click e3
    insulr browser fill e5 'ada@example.com' # in place of what's there
    insulr browser eval 'document.title'     # runs in the page; prints what it gives back, as JSON
    insulr browser console                   # what the page logged and its errors; --clear forgets them
    insulr browser screenshot                # saves a PNG and prints where, for you to look at

Refs come from the last snapshot: take another once the page changes.
With several such panes, the one in your tab is used, or `--pane N`
picks one (`insulr pane list --json` marks them with `"agents": true`).
The pane is signed in as the person: sign in, buy, send or delete nothing
there unless they ask.

## Look at panes

    insulr pane screenshot                   # the pane you're in, as the window draws it; prints where
    insulr pane screenshot --pane 4 --pane 5 # those panes, as they sit in their tab
    insulr tab screenshot                    # your whole tab

Browser and application panes need the person's leave, as above. `--show`
brings a pane or tab that isn't shown forward first.

## Read and wait on other terminals

    insulr terminal read --pane "$id"                      # its screen, as text
    insulr terminal read --pane "$id" --scrollback 200     # and 200 lines above it
    insulr terminal read --pane "$id" --last-command       # what the last command at its prompt printed
    insulr terminal read --pane "$id" --last-command --with-command   # its command line first
    insulr terminal read --pane "$id" --follow             # each line its program writes from now on; exits as it did
    insulr terminal wait --pane "$id" --match 'ready in'   # until it shows that (a regular expression); prints the line
    insulr terminal wait --pane "$id" --settled 3          # until it shows nothing new for 3 seconds
    insulr terminal wait --pane "$id" --exit               # until its program ends, or find it has; exits as it did
    insulr terminal wait --pane "$id" --state done         # until the agent there finishes its turn
    insulr terminal wait --pane "$id" --prompt             # until its shell is at its prompt
    insulr terminal list                                   # every terminal, with what an agent in each is doing
    insulr terminal kill --pane "$id"                      # end it and close its pane, without asking

`terminal wait` takes `--timeout DURATION` (`90`, `30s`, `10m`, `1h`), and
always `--pane`. `--match`
also finds text already on the screen. Exit statuses: 0 it happened, 1 an
error, 3 the terminal isn't there or has ended, 4 the agent there waits on
a person, 124 timed out. `--exit` exits with the program's own status
instead, or 128 and the signal's number. `insulr event wait KIND` waits
for an event instead (`insulr event --help` lists the kinds), `--where
FIELD=VALUE` or `FIELD!=VALUE` only for one whose field has that value or
another, and `insulr event list --follow --json` prints them as they
happen:

    insulr event wait command.finished --where command=make --where status!=0

To start from what there is and then follow what changes, `insulr pane list
--json --cursor` (or `terminal list`) prints `{"cursor": …, "panes": […]}`;
follow from it with `insulr event list --follow --json --after CURSOR`, or
wait for one change with `insulr event wait KIND --after CURSOR`, which
counts an event that came before the wait started.
An event's `tab` is the tab's `id` in `insulr tab list --json`, not its
`tab`, which counts the tabs of a workspace from 1.

## Type into a terminal

    insulr terminal send --pane "$id" 'npm test\n'         # as keys; a line break is Enter
    insulr terminal send --pane "$id" --key C-c            # keys: Enter, Escape, Tab, Up, F5, ctrl+left, shift+tab, C-c, M-x…
    insulr terminal send --pane "$id" --when-idle 'Now update the docs'
    insulr terminal send --pane "$id" --wait 'cargo test'  # run it at the shell's prompt; prints its output, exits as it did
    insulr terminal send --pane "$id" --when-idle --wait 'Now update the docs'   # and wait for that turn to end
    insulr terminal paste shot.png                         # a file's path into your terminal, copied over a connection first

`--when-idle` is for another agent: it waits until that agent is done and
nobody is typing at its prompt, then pastes the text and presses Enter.
It then waits for the agent to say it's working, and exits with 6 when it
doesn't, or with 5, typing nothing, when the agent has exited and its
shell is at the prompt.
`--wait` runs one command line at the shell's prompt and waits for it to
end, rather than sending text and polling with `terminal read`. It needs
the shell's integration: it exits with 8, typing nothing, when there's no
shell at its prompt (or it doesn't mark it), and 9 when the shell didn't
say the command's exit status. With `--when-idle`, it waits for the turn
it started to end and prints the agent's state, and exits with 1 when the
agent stopped without finishing, as when someone canceled it.
Only type into or end terminals you opened, unless the person asks.

## Panes and the app

    insulr pane list --json                  # every pane: kind, title, directory, URL, workspace, tab, terminal, agent state, color, maximized; a browser's tabs
    insulr pane list --usage --json          # also each pane's CPU, memory, processes and the ports they listen on
    insulr tab list                          # every tab: window, workspace, number, its panes' numbers, title
    insulr window list                       # every window: number, profile, workspace shown, tabs
    insulr window toggle                     # bring the window used last here, or hide it while it has the focus
    insulr app list                          # programs kept for application panes, shown in Insulr or not
    insulr app close ID                      # end one, as closing its pane would
    insulr pane focus --pane "$id"           # go to a pane
    insulr pane close --pane "$id"           # close it; one running a program asks the person first, exit 7 if unanswered
    insulr pane output --pane "$id"          # what an application pane's program wrote, as when it failed
    insulr pane reconnect --pane "$id"       # try its dropped connection now; --stop to give up on it
    insulr action list                       # what shortcuts do, by name, with their keys; --all lists all
    insulr action run next-tab               # do one, as its shortcut would; --pane N does it on pane N
    insulr action run quit --yes             # quit, answering Quit Insulr? yes; without --yes, exit 7 if it waits
    insulr layout apply dev                  # the person's layout dev as new tabs; prints their terminals' ids
    insulr layout list                       # the layouts there are
    insulr layout save dev                   # this tab as the layout dev, only when the person asks

A pane the person points you to with Copy Pane ID, from its menu, is a
terminal's id or a pane's number, which `--pane` takes. For one they point
to by where it is, `insulr pane list --json` gives each pane's place in its
tab, as `x`, `y`, `width` and `height` from 0 to 1, and in `neighbors`
the number of the pane to its `left`, `right`, `up` and `down`, or null:

    insulr pane list --json | jq ".[] | select(.pane == $INSULR_PANE) | .neighbors.left"

Panes of other kinds open as terminals do, and each prints the pane's
number:

    insulr open browser :5173                # a new browser pane
    insulr open viewer --tab README.md       # a viewer, on a file or a directory
    insulr open editor --stack notes.md      # an editor pane, on a file
    insulr open local                        # a terminal on this computer, wherever the workspace's connect
    insulr open connection --tab devbox      # a saved connection, or one a source lists, by name
    insulr open type Lazygit                 # one of the profile's own pane types, by name

Change only your own panes and tabs unless the person asks. Each of these
takes `--pane N` for another pane than yours:

    insulr pane rename build                 # this pane's name
    insulr tab rename build                  # its tab's
    insulr pane color teal                   # an accent color or #rrggbb, or --clear; tab color for its tab
    insulr pane move tab                     # to a new tab; also window, right N, stack N, swap N
    insulr tab move window                   # its tab, to a new window, or window N
    insulr tab arrange grid                  # how its tab places its panes: also scroll, main-stack, deck, monocle, manual
    insulr pane change-to editor             # this pane as another kind, as Change To does
    insulr pane resize right 2               # its divider on that side, two steps

A tab can place its panes itself: `insulr tab list --json` says how in
`arrangement`, as main_stack, deck, grid or monocle. In such a tab
`insulr open KIND --split SIDE` puts the new pane where the arrangement
does, after the pane it's split from, whatever the side. `insulr pane move`
with `right`, `down`, `left` or `up`, and `insulr pane resize` on a divider
other than the main pane's, turn the tab manual: its panes stay where they
are and the arrangement places them no more. Leave an arranged tab arranged
unless the person asks.

The person's own view and preferences change only when they ask:

    insulr workspace show app1               # a workspace, or host for the Host view
    insulr workspace archive app1            # out of the sidebar until it's shown again
    insulr workspace unarchive app1          # back in the sidebar, without showing it
    insulr queue list                        # the panes waiting for the person
    insulr notification list                 # the notifications, newest first; mark-read and delete
    insulr preferences get terminal_font     # a preference; set and reset change one
    insulr preferences keys                  # the set of keys: full, compact, prefix or custom
    insulr daemon restart                    # insulrd, which reads its config files again

Insulr has to be open for these, and for the commands above that change
panes. `insulr open` starts it. While it isn't, `insulr pane list`, `tab
list` and `window list` print what its windows show when it opens, without
pane and window numbers.

For a bug report the person files, `insulr debug info` prints the versions
of Insulr and what it runs on, and the profile's choices, with no window
open too.

A host is another machine whose insulrd this one uses, through a link the
person made over ssh. `--host NAME` after a command asks that machine's
insulrd in place of this one's, while its link is up:

    insulr host list                         # the hosts, and whether each link is up
    insulr terminal list --host devbox       # the terminals kept on devbox
    insulr terminal read --pane t1 --host devbox

Making a link logs in over ssh, which may ask the person something. Leave
`insulr host connect`, `open`, `install`, `disconnect` and `forget` to them
unless asked. `insulr host open devbox` opens an Insulr window of devbox's
terminals. A shell kept on another machine, as a connection that keeps
its shell there has, can open terminals there with `insulr open terminal`
and list and arrange their panes, but nothing that runs on this machine.

A layout is a TOML file in `~/.config/insulr/layouts`: tabs of panes, each
saying what it runs (`command`, or `type_in` to type into its shell) and
which side of an earlier pane it splits (`split`, `of` counting from 1).

## Say what you're doing

Insulr marks a pane whose agent is working, waits for the person
(blocked), or has finished a turn the person hasn't seen (done), and
notifies them. Claude Code reports this by itself. Other agents report it
through their hooks, which run a command at points in a turn. Add these
only when the person asks you to set up Insulr's state reporting, show
them the change, and keep any hooks already there:

| When | Run |
|---|---|
| a prompt arrives, or before a tool runs | `insulr agent state working --app NAME` |
| you wait for permission | `insulr agent state blocked --waiting-for permission` |
| you ask the person a question | `insulr agent state blocked --waiting-for question` |
| a turn ends | `insulr agent state done --message-field FIELD` |
| a turn fails | `insulr agent state error` |
| the session ends | `insulr agent state clear` |

`NAME` is your name, such as codex. `--message-field` takes your answer
from that field of the JSON the hook reads on its input, such as
`last_assistant_message`; `--message TEXT` gives it directly. The command
does nothing outside Insulr's terminals, returns at once, and always exits
with 0, so it never holds you up. Find where your own hooks are configured
in your documentation. On a host without Insulr, a hook can print what
Insulr reads to the terminal instead:

    printf '\033]7501;state=done:app=NAME\033\\' > /dev/tty

## Don't

- run `insulr env`, or print environment variables that hold secrets;
- create, change or remove workspaces or profiles, or change the
  person's preferences, unless asked to;
- close panes you didn't open, or end, type into or attach to terminals
  you didn't open, unless asked.

Commands read and type only in terminals of the workspace they run in, and
take no other workspace's secrets. When one is refused for that, ask the
person instead of looking for a way round it.
"#;

/// The part of `MARKER` that never changes, so that `insulr agent guide
/// --install` recognizes a skill file that any version of it wrote. Change
/// only what comes before it.
pub const MARKER_SAYS: &str = "which replaces this file as Insulr changes. Remove this line to keep your own.";

/// The line that marks a skill file as written by `insulr agent guide
/// --install`, which replaces only files that have it.
pub const MARKER: &str = "<!-- Written by insulr agent guide --install, which replaces this file as Insulr changes. Remove this line to keep your own. -->";

/// The guide as a skill: its header, then the guide.
pub fn skill() -> String {
    format!("---\nname: {NAME}\ndescription: {DESCRIPTION}\n---\n\n{MARKER}\n\n{GUIDE}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_has_a_header_and_the_marker() {
        let skill = skill();
        assert!(skill.starts_with("---\nname: insulr\ndescription: Use when INSULR_PANE"));
        assert!(skill.contains(MARKER) && skill.ends_with(GUIDE));
        assert!(MARKER.contains(MARKER_SAYS));
        // a header's description is one line, which YAML reads as it is
        assert!(!DESCRIPTION.contains('\n') && !DESCRIPTION.contains(": ") && !DESCRIPTION.contains(" #"));
    }

    /// The skill in the repository, for an agent to be pointed at, is the
    /// one `insulr agent guide --install` writes.
    #[test]
    fn the_repositorys_skill_is_the_guides() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../skills/insulr/SKILL.md");
        let committed = std::fs::read_to_string(file).unwrap_or_default();
        assert!(
            committed == skill(),
            "skills/insulr/SKILL.md isn't the guide's skill: run `cargo run -q -p insulr -- agent guide --skill > skills/insulr/SKILL.md`"
        );
    }

    #[test]
    fn its_examples_use_one_id() {
        // no other form of an id for an agent to learn
        assert!(!GUIDE.contains("surface:") && !GUIDE.contains("--id-format"));
        assert!(!GUIDE.contains('\u{2014}'), "no em-dashes");
    }
}
