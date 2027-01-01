//! What `insulr --help` says, and what each command's help says after its
//! options. The top level groups the commands by what they're for, a line
//! for each, so it's written here rather than left to clap; the tests
//! check it names every command.

use clap::builder::StyledStr;

/// The groups `insulr --help` lists, each with its lines: the command on
/// it and what it does.
pub const GROUPS: [(&str, &[(&str, &str)]); 6] = [
    ("Open", &[("open", "Open a terminal, a browser, a viewer, an editor, or an app")]),
    (
        "What's open",
        &[
            ("pane", "List, go to, close, name, color, move, or resize panes"),
            ("tab", "List, name, color, move, or arrange tabs"),
            ("window", "List the windows"),
            ("terminal", "List, read, type into, wait on, log, or attach to terminals"),
            ("app", "List or close the programs kept for application panes"),
            ("browser", "Read and use a browser pane that lets agents in"),
        ],
    ),
    (
        "Workspaces",
        &[
            ("workspace", "List, create, show, change, or delete workspaces"),
            ("profile", "List, create, show, rename, or delete profiles"),
            ("env", "List, create, set, or delete a workspace's variables"),
            ("connection", "List, save, or delete what connection panes offer"),
            ("layout", "Apply or save a layout of tabs and panes"),
        ],
    ),
    (
        "What happens",
        &[
            ("queue", "List the panes that need you, or put one last or aside"),
            ("notification", "List the notifications, or mark or delete one"),
            ("event", "Print what happened lately or as it happens, or wait for it"),
        ],
    ),
    (
        "Automation",
        &[
            ("action", "List what keyboard shortcuts do, or do one"),
            ("agent", "Print the guide for AI agents, or report their state"),
        ],
    ),
    (
        "Setup",
        &[
            ("preferences", "Print or change preferences"),
            ("host", "Use the insulrd of another machine, over ssh"),
            ("daemon", "Install, start, or restart insulrd"),
            ("script", "Print a script that other programs or machines run"),
            ("debug", "Print what a bug report needs"),
        ],
    ),
];

/// What the manual page for insulr says it is.
pub const TOP_DESCRIPTION: &str = "\
insulr opens Insulr, and with a command acts on what it shows: it opens \
terminals and panes, reads and types into terminals, moves and names panes \
and tabs, and changes workspaces, profiles, environment variables, \
connections, layouts, and preferences. Run in a pane's terminal, a command acts on that pane, in \
its workspace. Run anywhere else, it acts on the active pane of the window \
used last. Terminals, workspaces, profiles, variables, and events are there \
with no window open; every other command needs Insulr open, except open, \
which starts it.";

/// What `insulr --help` says after the groups.
const TOP_FOOT: &str = "\
Options:
  -h, --help            Print this, or after a command, that command's help
  -V, --version         Print the versions of insulr and the insulrd running

A command run in a pane acts on that pane, in its workspace. Run anywhere
else, it acts on the active pane of the window used last. To pick another:
      --pane PANE       A pane's number or its terminal's id (insulr pane)
      --workspace NAME  A workspace's name, or its key, as in work/app1

A command asks the insulrd of this machine. To ask another machine's:
      --host NAME       A host insulr host connect has linked to, or
                        $INSULR_HOST

Terminals, workspaces, profiles, variables, and events are there with no
window open. Every other command needs Insulr open, except open, which
starts it.

The reference has every option: man insulr, or man insulr-COMMAND.";

/// How wide the names column of `insulr --help` is.
const NAMES: usize = 16;

const BOLD: &str = "\x1b[1m";
const HEADING: &str = "\x1b[1m\x1b[4m";
const PLAIN: &str = "\x1b[0m";

/// `insulr --help`, styled as clap styles a command's help.
pub fn top() -> StyledStr {
    let mut text = format!(
        "{HEADING}Usage:{PLAIN} {BOLD}insulr{PLAIN} [COMMAND] [OPTIONS]\n\n\
         With no command, opens Insulr or brings its window forward.\n\n"
    );
    for (group, lines) in GROUPS {
        text.push_str(&format!("{HEADING}{group}:{PLAIN}\n"));
        for (names, what) in lines {
            let pad = " ".repeat(NAMES.saturating_sub(names.len()));
            text.push_str(&format!("  {BOLD}{names}{PLAIN}{pad}{what}\n"));
        }
    }
    text.push('\n');
    text.push_str(&styled_text(TOP_FOOT));
    text.into()
}

/// `text` with its headings, the lines that end with a colon and start a
/// paragraph with no space, styled as clap styles its own.
pub fn styled(text: &str) -> StyledStr {
    styled_text(text).into()
}

fn styled_text(text: &str) -> String {
    let mut starts = true;
    text.lines()
        .map(|line| {
            let heading = starts && line.ends_with(':') && !line.starts_with(' ') && !line.contains(". ");
            starts = line.is_empty();
            match heading {
                true => format!("{HEADING}{line}{PLAIN}"),
                false => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub const APP: &str = "\
A program in an application pane runs in a process of its own when the
pane's profile keeps its panes as Insulr closes. That process keeps the
program and its windows, shown or not, until the pane closes; these list
the processes and end them, with Insulr open or not.

Examples:
  insulr app list
  insulr app close 3f9a0c2d17b4e865";

pub const OPEN: &str = "\
Where, for every kind:
  --tab              In a new tab
  --child-tab        In a new tab under this pane's, in the tab tree
  --sibling-tab      In a new tab after this pane's
  --window           In a new window
  --split SIDE       On SIDE of this pane: right, down, left, up, or auto
                     for its longer side
  --stack            In front of this pane, in a stack
  --peek             In a peek over the window
  --pane PANE        Beside PANE, in its window and workspace, not the pane
                     this runs in
  --workspace NAME   In workspace NAME, in a new tab there when it isn't
                     this pane's

With none of them, it opens beside this pane, to its right. In a tab that
scrolls sideways, as new ones do, a split to the right or left is a column
of its own beside the pane's, which may be out of sight or push others
there, and one down or up takes half of the pane. In a tab whose arrangement
places its panes (insulr tab arrange), that picks the place, whatever SIDE
says. insulr open KIND --help says what else each kind takes.

The new pane takes the focus when a person types the command at a
terminal's prompt. Run by a program, such as an agent, or while an agent in
that terminal is working, it leaves the focus where it is: a tab it opens
isn't shown, and a pane it stacks goes behind. A page opened beside a pane
leaves the focus either way, and insulr open editor --wait takes it either
way. --focus and --no-focus say which, whatever runs it. A new window and a
peek take the focus regardless.

--label KEY=VALUE gives the pane a label, for programs to find it by in
insulr pane list --json (see insulr pane label --help).

Each prints the new pane's number, which --pane takes, and a terminal its
id, which --pane takes too. With --json each prints {\"pane\": N,
\"terminal\": ID}, the terminal's id or null, and so does --reuse, for the
pane it shows the page or the file in. Without --json, --reuse prints
nothing, even when it opens a pane.

Examples:
  insulr open terminal --split down -- npm run dev
  insulr open browser :5173
  insulr open viewer --tab README.md
  insulr open editor --reuse src/main.rs:42";

pub const OPEN_TERMINAL: &str = "\
Prints the new terminal's id, which --pane takes. The pane closes when
COMMAND ends well. One that fails stays open and says how it ended.

COMMAND gets the workspace's environment and not this shell's, so what was
exported or activated here isn't there. With --wait too, what it prints
shows in its pane alone, and once it has ended insulr terminal read can't
read it. insulr pane screenshot shows it while a failed one's pane is open.
To have the output, open a shell and run the command in it with insulr
terminal send --wait. That shell has the workspace's environment too.

Given to insulr with no command name, these options and a command open one
in a new tab, as insulr -t NAME -- COMMAND does.

Examples:
  insulr open terminal
  insulr open terminal --tab -w ~/src/app -- npm run dev
  id=$(insulr open terminal --split down --name server -- make serve)
  insulr open terminal --split down --wait -- make test && echo passed
  insulr open terminal --peek -- htop";

pub const OPEN_BROWSER: &str = "\
URL is an address, a file that's there, :5173 for that port on this
computer, or a host such as example.com/docs. Anything else is what the
address bar opens for it, which for words is a search.

With --reuse, the page opens in a tab of its own in a browser pane of this
tab, or in the browser the profile picks, and else in a new pane beside
this one. --reuse=PANE opens it in a tab of its own in that browser pane.
The focus stays where it is, as for a page a script opens.

--replace, with --reuse, shows the page in place of the one the browser pane
shows. It needs Insulr's built-in browser: Firefox and Chromium open each
page in a tab or window of their own.

Examples:
  insulr open browser :5173
  insulr open browser --tab https://docs.rs
  insulr open browser --reuse=4 https://docs.rs
  insulr open browser --reuse=4 --replace :5173/login";

pub const OPEN_VIEWER: &str = "\
Markdown shows as GitHub renders it, with Mermaid diagrams and math, CSV and
TSV files as tables, and code with its colors. Images, video, audio, and
PDFs show too, and a directory as its files with its README. A file that
changes is shown again by itself.

With --reuse, it shows in a viewer of this tab that can show it, and else in
a new one beside this pane. Run outside a pane, that's a new tab of the
window used last.

Examples:
  insulr open viewer docs/plan.md
  insulr open viewer --reuse screenshot.png";

pub const OPEN_EDITOR: &str = "\
With --reuse, it opens in an editor pane of this workspace that takes files
(Neovim, VS Code, VSCodium, or Zed), one in this tab first, and else in a new
one beside this pane. With --wait, it returns once the file is closed: other
editors open it in a pane of their own, and VS Code, VSCodium, and Zed wait
themselves, in a pane that's there with --reuse. So EDITOR=\"insulr open
editor --reuse --wait\" works for git and the like.

Examples:
  insulr open editor src/main.rs:42
  insulr open editor --reuse +42 src/main.rs";

pub const OPEN_APP: &str = "\
Without a command, the pane opens on its launcher. It prints the pane's
number.

A program started in one of Insulr's terminals as any other is, with no
insulr open app, shows its windows in panes too, unless the profile's
preferences turn that off. One that only uses X11 opens on the desktop then.
insulr open app shows it in a pane, where xwayland-satellite is installed.

With --here, insulr turns into COMMAND in this terminal: it gets this
environment, prints here, and stops at Ctrl+C, and each window it opens shows
in a pane. It exits with 127 when COMMAND can't be run, and otherwise as
COMMAND does. A program that only uses X11 fails to start with it.

With --connection, COMMAND runs on the machine that connection reaches, as
insulr connection list names it, and its windows show in the pane here.
waypipe carries them, so both machines need it installed. -w is then a
directory on that machine.

Examples:
  insulr open app -- gnome-calculator
  insulr open app --connection devbox -- gitg
  insulr open app --split down --name docs -- chromium --app=https://docs.rs
  insulr open app --here -- electron .
  eval \"$(insulr open app --env)\"";

pub const PANES: &str = "\
A line each: its number, terminal, kind, workspace, tab, agent's state, and
title. insulr terminal list lists the terminals kept running, which includes
those no window shows.

With --json, visible is true for every pane of the tab shown that no other
covers, also for one in a column scrolled out of sight. x, y, width, and
height are shares of the whole tab, with the columns out of sight.";

pub const TERMINALS: &str = "\
A line each: its id, its process, attached (N) with how
many show it or detached, its size, its title, its directory, what an agent
there says it's doing, and the file it's logged to. One whose program has
ended says ended (STATUS) or killed (SIGNAL).

insulr pane list lists the panes of every window, of every kind.";

pub const READ: &str = "\
With --follow, each line is printed once the program has gone on to the
next, as the terminal showed it then. Nothing is printed while a program
is on the alternate screen, as full-screen ones are.

Exit status:
  0  It printed it
  1  An error
  3  The terminal isn't there, or has ended, though its pane may still show
     what it printed
  With --follow, the program's own once it ends, or 128 and the signal's
  number, as with wait --exit

Examples:
  insulr terminal read --pane 3
  insulr terminal read --pane \"$id\" --last-command
  insulr terminal read --pane \"$id\" --follow | grep --line-buffered ERROR";

pub const SEND_KEYS: &str = "\
Keys:
  Enter, Escape, Tab, Backspace, Space, Up, Down, Left, Right, Home, End,
  PageUp, PageDown, Insert, Delete, F1 to F12, or a character, after any of
  Ctrl, Alt, Shift, and Super: ctrl+left, <Control>Left, or C-Left, with M-
  for Alt and S- for Shift. Each goes as a terminal sends it to the program
  there, in the modes the program has set.";

pub const SEND: &str = "\
A line break in the text, or \\n, is Enter.

With --wait, the text is a command line for the shell at its prompt, which
it waits for, and then prints what the command printed. That's no more than
the last 10,000 lines or so, and it doesn't say that it left some out. A \\n
written out stays as it is there, but at the end. The shell has to mark its
prompt, as Insulr's shell integration does. With --when-idle too, it's for
the agent there, and it waits for the agent to end the turn it starts, then
prints the agent's state as JSON.

Exit status:
    0  It was sent
    1  An error
    3  The terminal isn't there, or has ended
    4  With --when-idle, the agent waited on a person until the time ran
       out, and nothing was typed. With --wait too, it may instead have
       stopped to ask one in the turn this started
    5  With --when-idle, no agent runs there: its shell is at its prompt
    6  With --when-idle, the agent didn't say it was working on it
    8  With --wait, there's no shell at its prompt to run it: an agent runs
       there, or the shell doesn't mark its prompt
    9  With --wait, the command ended and the shell didn't say its exit
       status
  124  With --when-idle or --wait, the time ran out
  With --wait and none of these, the command's own exit status.

Examples:
  insulr terminal send --pane \"$id\" 'npm test\\n'
  insulr terminal send --pane 3 --key C-c
  insulr terminal send --pane 3 --when-idle 'Fix the failing test'
  insulr terminal send --pane \"$id\" --wait 'cargo test' && git push";

/// `insulr terminal send --help`'s foot: the keys `--key` takes, the exit
/// statuses and examples.
pub fn send() -> StyledStr {
    styled(&format!("{SEND_KEYS}\n\n{SEND}"))
}

pub const PASTE: &str = "\
Each file is copied first to the machine the pane's connection reaches, as
dropping it on the pane does.";

pub const WAIT_USAGE: &str = "\
insulr terminal wait --pane PANE --match REGEX [--timeout DURATION]
       insulr terminal wait --pane PANE --settled [DURATION] [--timeout DURATION]
       insulr terminal wait --pane PANE --state STATE [--timeout DURATION]
       insulr terminal wait --pane PANE --exit [--timeout DURATION]
       insulr terminal wait --pane PANE --prompt [--timeout DURATION]";

pub const WAIT: &str = "\
Exit status:
    0  It happened
    1  An error
    3  The terminal isn't there, or has ended
    4  With --state, the agent waits on a person, so no other state comes
    8  With --prompt, the shell doesn't mark its prompt
  124  The time ran out
  With --exit and none of these, the program's own exit status, or 128 and
  the number of the signal that stopped it.

Examples:
  id=$(insulr open terminal --split down -- make serve)
  insulr terminal wait --pane \"$id\" --match 'listening on' --timeout 1m
  insulr terminal wait --pane \"$id\" --exit && echo passed

insulr event wait waits for an event instead.";

pub const EVENT_WAIT: &str = "\
With --pane, only events about that terminal count. With --after, an event
that came after that cursor counts, though it came before this was run.

Exit status:
    0  It happened
    1  An error, as when insulrd no longer has the events after --after's
       cursor
    3  With --pane, the terminal isn't there, or has ended
  124  The time ran out

Examples:
  insulr event wait terminal.bell
  insulr event wait command.finished --where command=make --where status!=0
  insulr event wait pane.closed --after \"$cursor\" --where pane=3

insulr event --help lists the kinds of event.";

pub const LOG: &str = "\
It appends what the terminal's program writes from now on, as it comes,
escape sequences and all, and prints the file. What a terminal shows can
hold secrets, and so can the file.";

pub const ATTACH: &str = "\
What you type goes to that terminal's program, and what it writes comes
here, until the program ends or this terminal goes. The program runs under
insulrd, so it stays when this terminal closes. ~. at the start of a line
leaves it running and goes, and ~~ types one ~.

COMMAND starts in the directory you're in, with this environment.

With --host the terminal is one the insulrd of that machine keeps. COMMAND,
or your shell there without one, starts as a login there: in your home
directory or --directory, with that machine's environment, this terminal's
TERM and language, and the ssh agent of the link. --take NAME adds a
variable from the login that made the link. A link that's down is made
first, as insulr host connect does. When the link drops, the terminal runs
on there: this tries once to link again, and then waits for Enter.

Exit status:
  The program's own exit status, or 128 and the number of the signal that
  stopped it. 0 after ~. and when this terminal closes. 255 when the link
  to the host is lost or can't be made.";

pub const KILL: &str = "\
The terminal is hung up, and a second later what's still running there is
ended. A pane that shows it closes, without asking first. It works with no
window open.";

pub const CLOSE: &str = "\
A pane that runs something asks first, as closing it by hand does, and the
command waits for the answer: it exits with 1 when the person says no, or
the dialog closes before they answer, and with 7 when they haven't answered
in time, the dialog still up. A program in an application pane may ask
whether to save before it closes, and the command waits for that too, and
exits with 7 while the pane is still open. With --yes, what isn't saved is
lost. --whole closes the others of its stack too, as its header's close
button does.
insulr terminal kill ends a terminal no window shows.

--opened-by PANE closes every pane opened from PANE's terminal, by insulr
open or by a program started there, and asks once for them all. Without
PANE, it's this pane's terminal. It leaves open the panes the person has
typed or clicked in since they opened, and says which; --all closes those
too. With none of them open, it says so and exits with 0. insulr pane list
--json gives the terminal that opened each pane as opened_by.

It no longer leaves such a pane open once PANE's terminal has named it in an
insulr pane or insulr tab command, even one that only prints, that failed, or
that the person said no to, or in insulr terminal paste. With --yes, it then
closes the pane without asking. Lists, screenshots, and the other insulr
terminal commands don't count.

Without --opened-by, a pane closes whether or not the person has used it, and
asks only while a command or a program, such as an editor, runs there. A
shell at its prompt, a viewer, and a browser close at once.

Examples:
  insulr pane close --pane 4
  insulr pane close --opened-by --yes";

pub const RECONNECT: &str = "\
A connection over ssh that opens a shell is made again by itself when it
drops, where ssh logs in without asking for anything. While it's down, this
has it tried at once, as Enter in the pane does, and with --stop no more, as
Escape does. One that has ended or was stopped is made again. insulr pane
list --json has \"reconnecting\" for a pane whose connection is down.

Examples:
  insulr pane reconnect 4
  insulr pane reconnect 4 --stop";

pub const REQUEST_ACCESS: &str = "\
It works from a terminal of Insulr's, on its workspace's panes. Insulr asks
the person in the pane's window, and only they can answer. Once they allow
it, every agent in the workspace's terminals can use the pane, until they
turn off Let Agents Use This Pane in its menu. insulr pane list --json has
\"agents\": true for a pane they can use, and no agents for one they can't.

Asked again while the question is up, it waits for the answer to that one.
Once the person has said no, it asks anew, with --timeout 0 too. Closing the
pane takes the question down.

Exit codes:
  0  allowed, now or before
  1  the person said no, or an error
  7  nobody answered in time; the question stays up, and is printed";

pub const PANE_SCREENSHOT: &str = "\
Panes show as the window draws them. It works from a terminal of Insulr's,
on its workspace's panes. A browser or application pane needs the person's
leave first (insulr pane request-access). A pane that isn't drawn, as one
behind another in a stack or in a tab not shown, is an error without --show,
which gives the pane the focus.

Examples:
  insulr pane screenshot
  insulr pane screenshot --pane 4 --pane 5 panes.png";

pub const TAB_SCREENSHOT: &str = "\
The tab shows as the window draws it. Browser and application panes that
don't let agents in are blank, with their titles. It works from a terminal
of Insulr's, on its workspace's tabs. With --show, the tab takes the focus,
whatever runs this.";

pub const LABEL: &str = "\
Labels are for programs that open panes to mark them, and find them again in
insulr pane list --json or the pane.opened event. Insulr doesn't read them.
A key is up to 64 letters, digits, and - _ . / : characters, and a value up
to 1024 bytes. insulr open --label gives them as it opens a pane. Without
KEY=VALUE or --remove, it prints the pane's labels, one KEY=VALUE a line.

Examples:
  insulr open terminal --label role=server -- npm run dev
  insulr pane label --pane 4 task=review
  insulr pane label --pane 4 --remove task";

pub const COLOR: &str = "\
The accent colors: blue, teal, green, yellow, orange, red, pink, purple, and
slate.";

pub const MOVE_USAGE: &str = "\
insulr pane move [--pane PANE] [--whole] tab [PANE]
       insulr pane move [--pane PANE] [--whole] window
       insulr pane move [--pane PANE] [--whole] right|down|left|up PANE
       insulr pane move [--pane PANE] [--whole] stack|swap PANE";

pub const MOVE: &str = "\
Where:
  tab [PANE]                To PANE's tab, beside its active pane, or to a
                            new tab under its own
  window                    To a new window
  right|down|left|up PANE   Beside PANE, on that side
  stack PANE                In front of PANE, in its stack
  swap PANE                 Where PANE is, and PANE where it was

The pane that moves takes the focus, whatever runs this.

In a tab whose arrangement places its panes, right, down, left, and up turn
the tab manual, unless they take the pane out of a stack you made.

insulr tab move moves a pane's whole tab to another window.";

pub const CHANGE: &str = "The new pane takes the focus, whatever runs this.";

pub const TAB_MOVE: &str = "The tab takes the focus with it, whatever runs this.";

pub const ARRANGE: &str = "\
The arrangements:
  scroll       In columns that scroll sideways
  main-stack   A main pane, the others sharing the rest of the tab
  deck         A main pane, the others in one stack beside it
  grid         In equal shares, in rows
  monocle      All in one stack
  manual       Where each split puts them

--main, --share, and --mains are for main-stack and deck, and --columns for
grid and scroll. In a tab that scrolls, --columns is how many fit across it,
from 1 to 6, each column it has taking that share of it; 0 has as many as
the window has. With one of them and no NAME, the tab keeps its
arrangement.";

pub const RESIZE: &str = "\
In a tab that scrolls sideways, it widens or narrows the pane's column. In a
tab whose arrangement places its panes, any divider but the main pane's turns
the tab manual.";

pub const WORKSPACE: &str = "\
NAME is a workspace's name. When two profiles have one called that, it's the
workspace's key: its profile's id, a slash, and the name, as in work/app1.

A workspace's environment variables are under insulr env, and its startup
layout under insulr layout. insulr open terminal --workspace NAME opens a
terminal in one.";

pub const WORKSPACE_RENAME: &str = "\
Its secret values and browser data go with it. Terminals started from then
on see the new name in INSULR_WORKSPACE.

While anything is open in the workspace, this fails and says what. With --yes
it closes that, and ends what runs there.";

pub const WORKSPACE_MOVE: &str = "\
Its secret values and browser data go with it, and it keeps its name there.

While anything is open in the workspace, this fails and says what. With --yes
it closes that, and ends what runs there.";

pub const WORKSPACE_DELETE: &str = "\
Its files stay where they are.

While anything is open in the workspace, this fails and says what. With --yes
it closes that, and ends what runs there.";

pub const PROFILE_DELETE: &str = "\
Its workspaces must be moved or deleted first, and the default profile stays.

While anything is open in its Host view, this fails and says what. With --yes
it closes that, and ends what runs there.";

pub const ENV: &str = "\
A workspace's environment is the variables its terminals get. A variable's
value is plain text kept with the workspace's settings, a secret stored in
the desktop keyring or a private file, as secret_store in config.toml says,
or what a command run as each terminal starts prints.

Examples:
  insulr env create RUST_LOG --value debug
  insulr env create GH_TOKEN --command 'gh auth token'
  insulr env create API_KEY --secret
  printf %s \"$KEY\" | insulr env set API_KEY --workspace app1";

pub const SOURCES: &str = "\
SOURCE is a built-in source's id, ssh, docker, podman, sbx, kubernetes, or
shells, or any source's title.";

pub const LAYOUT: &str = "\
A layout is a file in ~/.config/insulr/layouts/, NAME.toml, which describes
tabs and the panes in them. insulr layout save writes one from a tab. This
one is a dev server with its page beside it:

  [[tab]]
  name = \"dev\"

  [[tab.pane]]
  command = [\"npm\", \"run\", \"dev\"]

  [[tab.pane]]
  split = \"right\"
  kind = \"browser\"
  url = \":5173\"

A pane splits the one before it, or with of = 1, the tab's first. With
type_in in place of command, the command is typed into a shell, which stays
once it ends.";

pub const ACTION: &str = "\
insulr action run does an action in the window used last, or with --pane in
that pane's window, on that pane. One that asks first, as quit does while
something runs, waits for the answer: it exits with 1 when the person says
no, or the dialog closes before they answer, and with 7 when they haven't
answered in time, the dialog still up. It waits for a program that asks
whether to save too, and exits with 7 while that's still open. --yes answers
yes in their place, and what isn't saved is lost.

Examples:
  insulr action list
  insulr action run go-to-tab 2
  insulr action run maximize-pane --pane 3
  insulr action run quit --yes";

pub const DEBUG_INFO: &str = "\
It asks the Insulr that's open, and works with no window open too. It names
no workspace, file, or secret, so it can go in a bug report as it is. Copy
Debug Info, in the main menu, copies the same.

Examples:
  insulr debug info
  insulr debug info --json";

pub const BROWSER: &str = "\
Only the workspace's own browser panes are looked at, and only those the
person has let agents use, from the pane's menu or in Preferences. insulr
pane request-access asks them to.

snapshot prints a line for each thing, such as - button \"Save\" [ref=e3], and
click and fill take its ref. Refs are those of the last snapshot, so take
another once the page has changed. eval prints what the script gives back as
JSON, and console what the page logged since agents were let in.

fill also picks an option of a dropdown, by its text. It doesn't press Enter
or send a form, so click the form's button. read leaves out what's in the
fields, which snapshot shows.

Experimental: this may change or go in any release, and the release notes
say when.

Examples:
  insulr browser snapshot
  insulr browser click e12
  insulr browser fill e7 hello@example.com
  insulr browser screenshot --full";

pub const AGENT_STATE: &str = "\
It always exits with 0 at once, and does nothing away from Insulr's
terminals, so a hook can run it every time. It does so for a STATE or KIND
it doesn't know too: agent in insulr pane list --json has what arrived.
working never sends the person a notification, blocked does, and done and
error do while the pane is out of sight. In the pane the person is in, done
shows as idle at once, with its message. So this tests --message-field, and
agent has the message a second later:

  echo '{\"answer\": \"Test\"}' | insulr agent state done --message-field answer

Have hooks run it with:

  working        When a prompt arrives, and before a tool runs
  blocked        When the agent waits for permission or an answer
  done           When a turn ends
  error          When a turn fails
  clear          When the session ends

Insulr keeps the name --app gave until clear, so only working needs it.

Where insulr isn't installed, as on another machine, a hook can write what
Insulr reads to its terminal instead:

  printf '\\033]7501;state=done:app=NAME\\033\\\\' > /dev/tty

Examples:
  insulr agent state working --app codex
  insulr agent state blocked --waiting-for permission
  insulr agent state done --message-field last_assistant_message";

pub const PREFERENCES: &str = "\
Without --profile or --app, these are the preferences of the profile the
window shows. --profile and --app go before the command's name or after it.
Preferences print as TOML.

Examples:
  insulr preferences get terminal_font
  insulr preferences set layout.sidebar_meter false
  insulr preferences --app
  insulr preferences keys compact";

pub const DAEMON_INSTALL: &str = "\
The service is started by its socket, so insulrd runs once something asks
for it. When a package installed the units, this enables them.

The service needs systemd's user manager on the session bus, to ask it for
each terminal's scope, and this refuses without it.";

pub const DAEMON_START: &str = "\
With the service installed, and systemd's user manager on the session bus
it needs, this starts its socket, and insulrd runs once something asks for
it. Without them, insulrd starts on its own, apart from this terminal and
this login, and writes its log in the state directory. It then stays while
it keeps a terminal or something is connected to it, and exits a minute
after the last of both. Either way this returns once insulrd answers. An
insulrd that runs already is left as it is.";

pub const HOST: &str = "\
A host is another machine whose insulrd this one's insulr and Insulr use.
Its link is one ssh connection of Insulr's own, which forwards that
insulrd's socket to a socket here. Nothing listens on the network and
nothing but ssh logs in. Whoever can run programs as you here can use the
insulrd there while the link is up, its terminals and stored secrets
included, as they could use your ssh agent.

Experimental: this may change or go in any release, and the release notes
say when.

With a link up, --host NAME after a command asks that insulrd, and so does
INSULR_HOST=NAME in the environment:
  insulr terminal list --host devbox
  insulr terminal attach work --host devbox

Commands about this machine's own files and service say so and stop:
insulr daemon, insulr connection, insulr layout list, insulr workspace
shell.";

pub const HOST_CONNECT: &str = "\
Run it in a terminal: ssh asks there for whatever it needs to log in, once.
The connection is Insulr's own, apart from one your ssh configuration
shares, and stays after this returns, until insulr host disconnect or the
machine goes. It needs insulr on the other machine, on your PATH there or
in ~/.local/bin, where insulr host install puts it. The insulrd there is
started when it isn't running.

Several run at once make one connection: the others wait for it.

Examples:
  insulr host connect devbox
  insulr host connect me@build.example.org --name build";

pub const HOST_OPEN: &str = "\
Brings the link up first when it's down, as insulr host connect does, so
ssh asks in this terminal. The Insulr it opens is one of its own, apart
from the one of this machine: it shows and makes the host's terminals and
workspaces, which run there, and keeps going when this terminal closes. Its
application, browser, and viewer panes run on this machine.

Example:
  insulr host open devbox";

pub const HOST_INSTALL: &str = "\
Copies insulr and insulrd to ~/.local/bin on the other machine, over one
ssh connection, and without root. On a machine with this one's processor,
it tries the insulr and insulrd beside this insulr first. Next it tries
static ones for that machine's processor, which run whatever its C
library: those make hosts built here, and then, for a release build of
insulr, the release's, fetched from insulr.dev and checked against its
signed SHA256SUMS. It sends the first that runs there.

Static programs are for x86_64 and aarch64 (64-bit ARM). When none runs
there, nothing there is changed, and it says how to build them.

Where systemd runs your services and is on a session bus, it installs
insulrd's there (insulr daemon install) and turns lingering on, so that the
terminals outlive your last login. Elsewhere insulrd starts when a link
first needs it.";

pub const LINK: &str = "\
insulr host connect runs this over ssh on the machine it links to. It
starts insulrd when it isn't running, tells it of the link, with the ssh
agent and environment of this login, prints a line of JSON that says where
insulrd's socket is, and stays until the ssh session ends.";

pub const DAEMON_RESTART: &str = "\
insulrd reads config.toml, and each profile's and workspace's file, as it
starts. With its service, it restarts as it does for an upgrade, and the
terminals it keeps run on.

Without the service, insulrd is Insulr's own process, and its terminals end
with it. This asks Insulr to restart it then, which it does once you agree.";

pub const USAGE_REPORTER: &str = "\
Install it on a host or in an image, and run it with & in a shell there:
the shell's pane then shows what its processes use.";

/// `insulr event --help`'s foot: the kinds there are.
pub fn events() -> StyledStr {
    let kinds: Vec<&str> = insulr_core::events::kinds().collect();
    let mut lines = vec![String::from("Kinds:")];
    let mut line = String::from(" ");
    for kind in kinds {
        if line.len() + kind.len() + 2 > 78 {
            lines.push(line.trim_end_matches(',').to_string());
            line = String::from(" ");
        }
        line.push_str(&format!(" {kind},"));
    }
    lines.push(line.trim_end_matches(',').to_string());
    lines.push("\nAn event's tab is the tab's id in insulr tab list --json.".into());
    styled(&format!(
        "{}\n\nExamples:\n  insulr event list --follow --json\n  insulr event list --kind terminal.exited\n  insulr event list --follow --workspace app1 --where status!=0",
        lines.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    /// Every command people use is on a line of `insulr --help`, once.
    #[test]
    fn the_top_lists_every_command() {
        let listed: Vec<&str> =
            GROUPS.iter().flat_map(|(_, lines)| lines.iter()).flat_map(|(names, _)| names.split(", ")).collect();
        let command = crate::cli::Cli::command();
        let commands: Vec<&str> =
            command.get_subcommands().filter(|c| !c.is_hide_set()).map(|c| c.get_name()).collect();
        for name in &commands {
            assert_eq!(listed.iter().filter(|l| *l == name).count(), 1, "{name} isn't listed once");
        }
        for name in &listed {
            assert!(commands.contains(name), "{name} is listed but isn't a command");
        }
    }

    /// A paragraph's last line can end with a colon and be no heading,
    /// which clap would wrap by the codes of its style too.
    #[test]
    fn a_heading_starts_a_paragraph() {
        let text = "Examples:\n  insulr\n\nWith a link up, --host does, and so does\nINSULR_HOST in the environment:\n  insulr";
        let heading = format!("{HEADING}Examples:{PLAIN}");
        assert_eq!(styled_text(text), text.replace("Examples:", &heading));
    }

    /// The help reads in 80 columns, without em dashes.
    #[test]
    fn the_help_fits() {
        fn after(command: &clap::Command, texts: &mut Vec<String>) {
            for sub in command.get_subcommands() {
                if let Some(after) = sub.get_after_help() {
                    texts.push(after.to_string());
                }
                after(sub, texts);
            }
        }
        let mut texts = vec![top().to_string()];
        after(&crate::cli::Cli::command(), &mut texts);
        for text in texts {
            for line in text.lines() {
                assert!(line.chars().count() <= 80, "too wide: {line}");
                assert!(!line.contains('\u{2014}'), "an em dash: {line}");
            }
        }
    }
}
