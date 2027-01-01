---
name: insulr
description: Use to keep a server, watcher, or log running in a pane beside you, to show the person a file, picture, or web page, to read, wait on, or type into another terminal or the agent in it, to take a screenshot of a pane, to look at or use the page in the person's browser pane, or when they mention Insulr or ask to open, arrange, or close panes or tabs. It works only where INSULR_PANE or INSULR_TERMINAL is set in the environment, as in every terminal of Insulr, a desktop app that shows terminals, browsers, editors, and other programs side by side.
---

<!-- Written by insulr agent guide --install, which replaces this file as Insulr changes. Remove this line to keep your own. -->

Your terminal is a pane of Insulr, a desktop app where the person has
terminals, browsers, editors, and other programs side by side, in split
panes, tabs, and workspaces. The `insulr` command does there what they can do
by hand.

Its commands are a noun and a verb, as in `insulr pane close`, and `insulr
open KIND` makes a pane. `insulr --help` lists the nouns, `insulr NOUN
--help` the verbs, and `insulr NOUN VERB --help` the options, exit codes, and
examples.

A command acts on your own pane, or on the one `--pane` names: by its number,
as yours is in `INSULR_PANE`, or by its terminal's id, as yours is in
`INSULR_TERMINAL`. `insulr pane list` has both for every pane.

## Run something beside you

Run what ends by itself, such as a build or a search, in your own shell. Open
a pane for what keeps running, such as a dev server, a watcher, or a log, and
for what the person wants to watch. Run it in a shell there:

    id=$(insulr open terminal --split down --name 'dev server')
    insulr terminal send --pane "$id" 'npm run dev\n'      # \n is Enter
    insulr terminal wait --pane "$id" --match 'ready in' --timeout 60
    insulr terminal read --pane "$id"

For a command that ends, `send --wait` prints what it printed, and exits as it
did. It waits for the shell's prompt first, so give it a shell of its own:

    tests=$(insulr open terminal --split down --pane "$id" --name tests)
    insulr terminal send --pane "$tests" --wait --timeout 10m 'npm test'

Give both `--timeout`, as they have no limit without it. Exit code 124 means
that the time ran out, and the command may still run.

The shell has the workspace's environment, not yours: activate your
virtualenv and export your variables there first.

`insulr open terminal --split down -- npm run dev` runs a command with no
shell. Its pane closes when it ends well. When it fails, the pane stays, and
`insulr pane screenshot --pane "$id"` shows why, as `terminal read` can't read
what has ended.

Keep what `open` prints, which names the pane later: a terminal's id, or the
number of any other pane.

A program with windows, started from your own shell, shows in a pane beside
you. One that only uses X11 needs `insulr open app -- PROGRAM`.

## Put it where the person sees it

New tabs scroll sideways, with two columns in sight at first. A split to the
right, the default, adds a column beside yours: a second one fits, and a third
pushes others out of sight. `--split down` stays in sight, and takes half of
the pane it splits. The person reads you in yours, so split that once at most,
and then the largest pane you opened, with `--split down --pane "$id"`.
`visible` in `insulr pane list --json` is true even out of sight, but `insulr
tab screenshot` shows what the person sees.

What you open doesn't take the focus, so they can go on typing where they
are. `--focus` takes it, and scrolls the pane into sight. Use that only when
they've asked to see something now and it would be out of sight. `--window`,
`--peek`, and `insulr pane move` take the focus too, so choose the place as
you open a pane.

## Close what you opened

Once the work is done, close the panes you opened, unless the person wants
them:

    insulr pane close --opened-by --yes      # all that were opened from your terminal

It ends what runs in them, but leaves those the person has typed or clicked
in since, and says which. They're the person's now. Don't name them in another
`insulr pane` or `insulr tab` command, or the next `--opened-by` closes them
too.

When one is to stay, such as a server they want, or another agent shares your
terminal, close yours one by one:

    insulr pane close --pane "$id"

Without `--yes`, it asks the person while something runs there, and closes
anything else at once. If they press Cancel (exit code 1) or don't answer (7),
leave that pane alone. Don't use `--opened-by --yes` after that, as it would
close the pane without asking.

## Show the person a file or a page

    insulr open viewer --split down docs/plan.md     # prints the pane's number, such as 5
    insulr open viewer --reuse=5 data/tides.csv      # shows another file there
    insulr open browser --reuse --json :5173         # or a URL, or a file
    insulr open editor --reuse --json src/main.rs:42

`--reuse` alone takes a viewer or a browser of your tab, such as the person's,
or an editor of any tab, which may not be the one shown. When there's none, it
opens one to your right. It doesn't go with `--split`, and prints the pane
only with `--json`. The viewer renders Markdown with Mermaid and math, CSV,
images, video, and PDFs, and shows a file again when it changes. In a browser
pane, a page gets a new tab, or with `--replace` the place of the one that
shows.

## Use the person's browser pane

Only the person can let you use a browser pane, even one you opened. Ask
them, and go on once that exits with 0:

    insulr pane request-access               # exits with 1 for no, 7 for no answer yet
    insulr browser read                      # its address, title, and text
    insulr browser snapshot                  # what can be used: - button "Save" [ref=e3]
    insulr browser click e3
    insulr browser fill e5 'ada@example.com' # doesn't send the form

After 7, don't ask again, as that puts the question up anew if they've said
no. They've allowed it once the pane has `"agents": true` in `insulr pane
list --json`.

`insulr browser` has `eval`, `console`, and `screenshot` too. Take another
snapshot once the page has changed, as refs are the last one's.

The pane is signed in as the person. Don't sign in, buy, send, or delete
anything there unless they ask.

## Read and use other panes

    insulr terminal read --pane 4 --last-command --with-command
    insulr terminal read --pane 4 --scrollback 200   # its screen, and 200 lines above
    insulr pane screenshot --pane 4                  # prints the picture's path
    insulr terminal send --pane "$id" --key C-c
    insulr terminal send --pane "$id" --when-idle --wait --timeout 10m 'Review the diff'

The last is for a pane where another agent runs. It waits until that agent is
free and nobody is typing there, and returns when the turn ends. Exit code 4
means that the agent waits on a person, so tell yours.

To find the pane the person means, `insulr pane list --json` has each one's
kind, title, directory, URL or file, and `neighbors`, for "the one on the
left". A number they read off a pane's header is its `number` there, and not
the one that `--pane` takes, which is `pane`.

## When Insulr asks the person

Exit code 7 means that Insulr has asked the person something in its window,
and they haven't answered within 20 seconds. Nothing is done, and the question
is still up. Tell them, and do something else or end your turn. Don't answer
for them with `--yes`.

## The rest

`insulr --help` lists every command. There are also `insulr open app`,
`insulr open connection`, `insulr open local`, and `insulr open type` for
other kinds of pane, `insulr window`, `insulr event` to wait for anything that
happens, `insulr queue` and `insulr notification` for what waits for the
person, `insulr action` for what a shortcut does, `insulr workspace`,
`insulr layout`, `insulr preferences`, `insulr connection`, `insulr host`,
`insulr app`, `insulr debug`, and `insulr daemon`. Unless insulrd is a systemd
service, restarting it ends every terminal, yours too.

The manual is at https://insulr.dev/llms.txt.

## Say what you're doing

Insulr marks a pane whose agent is working, needs the person, or is done, and
notifies them. Claude Code reports this by itself, and other agents from their
hooks. When the person asks you to set those up, find where yours are
configured, and show them the change before you write it. Keep the hooks that
are there:

| When | What the hook runs |
|---|---|
| a prompt arrives, or before a tool runs | `insulr agent state working --app NAME` |
| you wait for permission | `insulr agent state blocked --waiting-for permission` |
| you ask a question | `insulr agent state blocked --waiting-for question` |
| a turn ends | `insulr agent state done --message-field FIELD` |
| a turn fails | `insulr agent state error` |
| the session ends | `insulr agent state clear` |

`NAME` is yours, such as codex, and stays until `clear`, so the other rows
don't need it. `FIELD` is where your answer is in the JSON that the hook reads
on its input, such as `last_assistant_message`.

A wrong hook still exits with 0, so look at `agent` for your pane in `insulr
pane list --json`, a second later. Try `working`, and `done` with your hook's
JSON on its input: `agent` has its message, and the state `idle` if the person
is in your pane. Don't try `blocked`, which sends them a notification.

## Leave these alone unless the person asks

- Panes, tabs, and terminals you didn't open: don't close, end, type into,
  move, rename, or arrange them. You may read what the task needs.
- Workspaces, profiles, preferences, layouts, connections, and hosts.
- Secrets: don't run `insulr env`, or print variables that may hold them.

`insulr` refuses some things, such as reading a terminal of another workspace.
Then ask the person, and don't look for a way around it.
