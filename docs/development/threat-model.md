# Threat model

This page says what Insulr trusts, where its trust boundaries are, and what crosses each of them, as the code stands. Each section lists the gaps known in it.

## Assumptions

- The user's account and desktop session are trusted: the compositor, the session bus, the keyring, and the programs the user installed. Insulr has the user's access and no more.
- Other users of the same machine are adversaries. File modes and a uid check on each socket keep them out.
- A process that runs as the same user is not an adversary. It can read the user's files, trace their processes, and call their session bus without Insulr, so Insulr's sockets check a peer's uid and nothing else.
- What a terminal prints is untrusted, whichever program printed it. It may come from another machine or from a file.
- Web pages, and the documents viewers show, are untrusted.
- Another machine is untrusted for anything that happens on this computer, even where the account there is the user's own. That machine trusts this computer as far as its ssh login goes.
- Insulr relies on the kernel's file modes and `SO_PEERCRED`, on OpenSSH as the only authentication to another machine, on WebKitGTK's web process sandbox, on VTE and the `vt100` crate to parse terminal output, on smithay for Wayland, and on the desktop's Secret Service.

### What is a boundary

These are security boundaries, and a way across one that this page doesn't describe is a vulnerability:

- the user's uid, against other users
- a terminal's byte stream
- the WebKit web process, for web pages and for documents in viewers
- a connection or a link to another machine
- the Wayland connection of a client in a sandbox (`wp_security_context_v1`)

A workspace, a profile, and a pane are not boundaries, and neither is where an `insulr` command says it ran. They sort work and keep well-behaved programs apart. `reachable()` in `crates/insulrd/src/api.rs` is an example: it keeps a command to the terminals of its own workspace by the token in its terminal's environment, and a process of the user can leave the token out.

## Summary

| Boundary | Position | Today |
|---|---|---|
| [Terminal output](#terminal-output) | untrusted | defended, with a gap in links in Ghostty, Kitty, and Alacritty panes |
| [Web content](#web-content) | untrusted | defended, with gaps in how much a page can download and in the workspace's proxy |
| [Other users](#local-processes) | untrusted | defended by modes and uid checks, but for loopback ports |
| [Same-user processes](#local-processes) | trusted | not defended, by design |
| [Other machines](#other-machines) | untrusted for this computer | partly: what they ask of the app is filtered, with the gaps below |
| [Agents in panes](#agents-in-panes) | trusted as the user, with guardrails | guardrails only |
| [Wayland clients](#wayland-clients) | trusted unless in a sandbox | defended by filtered globals and limits, but for floods of requests |
| [Files in repositories](#files-in-repositories) | untrusted content | defended: nothing there configures Insulr |

## Terminal output

On one side is whatever writes to a terminal: a program on this computer, a shell on another machine, or a file that `cat` prints. On the other are insulrd, which parses the bytes with the `vt100` crate (`crates/insulrd/src/screen.rs`), and the app, where VTE parses the same bytes again. With Ghostty, Kitty, or Alacritty as the terminal, that program parses them in VTE's place.

| What crosses | What Insulr does with it | Limits and gaps |
|---|---|---|
| OSC 52 | Puts the text on the clipboard or the primary selection. It never answers a request to read either | 4 MB a copy. On by default; a profile or a pane turns it off |
| OSC 8 links, and links found in the text | Nothing until Ctrl+click. `http` and `https` open in the workspace's browser pane. A path opens in a viewer or an editor pane and is never run. `mailto` goes to the desktop's handler. Any other scheme, and a `file:` link to something a viewer doesn't show, goes there too, once the user has seen the address and agreed. Pointing at an OSC 8 link shows its target | The address is shown with all but printable ASCII as percent codes, and without its middle when it's over 400 characters. A custom link whose template names the scheme doesn't ask. Gap: Ghostty, Kitty, and Alacritty open links their own way, and hand most of them to the desktop without asking |
| OSC 9, 99, and 777 | A desktop notification, an entry in the history, and an event | Four from one read of output, 4,096 bytes each. Control characters, bidirectional ones, and invisible ones are removed. A desktop notification's body is escaped where the server reads markup in it, as the freedesktop specification has it. GNOME Shell shows it as written |
| OSC 0 and 2 titles | Shown in pane headers, tabs, the window's title, events, and GNOME's search | 4,096 bytes at most. Bidirectional and invisible characters are removed, whether the title comes from insulrd, from VTE, or from another terminal's window, and control characters by insulrd |
| OSC 7 | The directory new splits start in. A split of a connection passes it to the shell there only when it starts at `/` and has no quote, backslash, `$`, backtick, or `!` | 16 KB, which has room for any path. A longer one is dropped |
| OSC 7501 | The agent state on the pane, its tab, and its workspace, and notifications | A report over 4,096 bytes is dropped, as is one whose title or message isn't one line of base64. Bidirectional and invisible characters are removed |
| OSC 133 and 666 | Marks for prompts, commands, and progress, which `insulr terminal send --wait` and `insulr terminal wait` go by | A program can print them itself, so a script that waits on them trusts the terminal's program |
| Queries | insulrd answers status, cursor position, device attributes, and modes with fixed or numeric replies, and colors with what the window reported. The answer to whether `OSC 99` is read has the id the program gave, and no other repeats text the program sent. What a terminal answers by itself goes to its own program, and not to the terminals it synchronizes input with | Of the id, only letters, digits, and `_-+.` go back, 512 at most. Gap: answers are told from typing by their form (`crates/insulr-core/src/typed.rs`). Every OSC, DCS, and APC string is one, but a CSI sequence or plain text that isn't known there would be typed in the others |
| Text that triggers and custom links match | Does what the user's trigger says: notify, rename, type text, or run a command with `sh -c` | A command gets `$0` to `$9` as sh's own parameters, never as part of its script. Typed text takes `\n` as Enter only from the parameter, and what matched goes in without control characters |
| Pasted text | Asks before a paste with `sudo` in it. A preference adds pastes of several lines to a program that hasn't turned bracketed paste on | `insulr terminal send --paste` takes the control characters but tabs and line breaks out of a bracketed paste, as VTE does, so nothing in it ends the paste. To a program without bracketed paste it types the text as it is |
| Paths in a connection's output | Ctrl+click asks what to do. A fetched copy gets a name of letters, digits, and `._-+`, and 64 MB at most | The copy goes under `$TMPDIR/insulr-fetched-UID`, which is refused when it's a link, someone else's, or open to others |

A program can draw anything in its own pane, a false prompt included. Insulr doesn't mark where a program's output ends and its own display begins, beyond the pane's header.

This boundary covers bytes. A program the user runs on this computer has the user's access already (see [Local processes](#local-processes)).

## Web content

### Browser panes

A browser pane is a WebKitGTK view. A workspace's own browser profile keeps its cookies and storage under the profile's data directory, in `browser/<workspace>`. Pages run in WebKit's web process, in its sandbox.

| What crosses | What Insulr does | Limits and gaps |
|---|---|---|
| Page scripts | They run, as in any browser. Pages get no Insulr interface | Developer extras are on in every pane |
| Permission requests | All refused, without asking: camera, microphone, screen, location, notifications, clipboard reads, and pointer lock. WebKitGTK's default refuses all but pointer lock | A page can still go fullscreen after a click, as `requestFullscreen` asks for no permission |
| Downloads | Saved in the Downloads directory with a toast that names the file (`window/downloads.rs`). The name is the last part of the one suggested, with no leading dot and no control, bidirectional, or invisible characters. A file that's there is never written over: WebKitGTK's own default deletes it | A page can download without a click. Gap: nothing limits how many files or how much |
| Navigation | WebKitGTK's defaults, except that a file WebKit can't show is downloaded. A web page can't load, embed, or go to a `file:` or `insulr-view:` address | A page opened from a file can show and run other files of this computer, but not read them: WebKit gives each a separate origin |
| Media a page plays | WebKit puts a player on the session bus (MPRIS) with the page's or the media's title, for the desktop's media controls | Private and container tabs, and viewers, put none there |
| `window.open` | Opens a tab in the same pane, in the same session | |
| Agent commands (`insulr browser read`, `snapshot`, `click`, `fill`, `eval`, `console`, `screenshot`) | Refused until a person lets agents use the pane, or every browser pane of the profile. They go through WebKit's own calls, with no debugging port. `eval` runs in the page's script world, the rest in one apart from it | A page's text reaches the agent as input, so a page can try to instruct it |
| The workspace's proxy | A workspace that connects to another machine sends its browser through a SOCKS proxy on `127.0.0.1` that the source's tunnel command keeps | Gap: the port takes any local process, another user's included. `ssh -D` has no way to ask for a password |
| `xdg-open` and `BROWSER` in workspace terminals | Hand `http` and `https` addresses to the workspace's browser, and the rest to the desktop's `xdg-open`. For a link clicked in Ghostty, Kitty, or Alacritty, a file a viewer shows opens in one | |

### Viewers

A viewer shows files through the `insulr-view:` scheme, whose addresses are paths.

| What crosses | What Insulr does | Limits and gaps |
|---|---|---|
| Markdown | Rendered by comrak, then cut down by ammonia: no scripts, styles, forms, or frames | |
| Scripts in a document | Don't run: the view has `enable_javascript_markup` off, except while PDF.js shows a PDF. `page.js`, Mermaid (`securityLevel: 'strict'`), and MathJax run in a script world of their own | |
| What a page can load | Each response has a Content-Security-Policy (`POLICY` in `viewer.rs`): images, video, and audio from anywhere, inline styles, and no script, frame, form, or `<base>`. It stops scripts with `enable_javascript_markup` on too, and in a browser pane that a local page sends to an `insulr-view:` address | Inline styles are allowed, as Mermaid's drawings need them. The frame PDF.js runs in isn't bound by it, and a PDF's page may have a frame on a `blob:` address, which Save needs |
| Saving a PDF | PDF.js's Save puts a copy in the Downloads directory, as a [download](#web-content) does, under the name of the file shown, or of the one picked with PDF.js's own Open. Each save takes a click or a key in the page, so a script in the PDF can't start one as it opens. A file attached to the PDF isn't saved | A script in the PDF can save one copy after a click meant for something else |
| Links out of a document | A web, mail, or `file:` address opens only when a link to it is clicked, not when a page refreshes to it or has it in a frame | |
| HTML and other text files | Shown as highlighted source | HTML over 4 MB, or with a NUL in it, is shown as a page, within the policy |
| Links to local files | `insulr-view:` serves any file the user can read, to pages of local schemes only. Pages in browser panes can't load or link to it | A document can link to and embed other files of this computer |
| Remote images | Fetched by a session kept in memory, with no cookies | Opening a document can make a request its author sees |
| Video and audio | A server on `127.0.0.1` serves only the files a viewer asked for, each at a random address, and waits for the requests of 64 connections at most | Another user who learns an address can fetch that file, and one who keeps 64 connections waiting keeps video and audio from playing |
| Render with GitHub | Off unless asked for. Sends the file's text to `api.github.com`, with the token `gh auth token` prints. The HTML that comes back isn't cut down by ammonia, as GitHub has cleaned it and changes what it uses, so an allowlist would drop parts of pages without a word | Should it be hostile, the policy and the view's settings still keep scripts, frames, and forms out of it, and it could load what a Markdown file's images can |

## Local processes

Insulr's local services are sockets, a name on the session bus, and files.

| Surface | Who reaches it | What it gives |
|---|---|---|
| `$XDG_RUNTIME_DIR/insulr/daemon.sock` | The user. The directory is 0700 and the socket 0600. `serve()` drops a peer whose uid differs, and takes 4,096 connections at most, half of them from one process | All of insulrd: open a terminal with any command, read and type into any terminal, read secrets' values, change workspaces, follow every event |
| The answer channel on that socket (`crates/insulr-gtk/src/answers.rs`) | Any client of the socket | `Request::Ask` hands the app something to do, with a `caller` the client describes itself, but for the terminal of one that shows a token. `Request::Answer` makes a connection the one that answers for an application id, in place of the app |
| The keepers' sockets, for programs kept running for application panes | The user: 0600, and a uid check | Showing a kept program's windows and typing into them, while no Insulr shows them |
| `$XDG_RUNTIME_DIR/insulr-apps-dev-insulr-Insulr`, a Wayland socket | The user | A pane for the client's windows, as for any [Wayland client](#wayland-clients) |
| `$XDG_RUNTIME_DIR/insulr/bus-insulr-wayland-<pid>-<n>`, while a Ghostty that panes share runs (`crates/insulr-gtk/src/ghostty_bus.rs`) | The user: 0600, and a uid check | The session bus, as the app: the relay passes on everything but the links Insulr opens itself |
| `$XDG_RUNTIME_DIR/insulr/typing-<pid>`, once Insulr has opened a terminal other than the built-in one for a shell insulrd keeps (`crates/insulr-gtk/src/typing.rs`) | The user: 0600, and a uid check. The first thing a connection says is a ticket: 32 random bytes that the app made for one pane, good once | While that pane synchronizes input, what's typed in the others that do, passwords included, and typing in them |
| `dev.insulr.Insulr` on the session bus | Any peer on the bus | Opening Insulr or bringing it forward, and going to a pane by its number (`app.show-pane`). GNOME's search provider goes to a pane or a workspace, and gives their names, archived workspaces' among them, unless the search is off in Preferences. The tray's menu names the panes that wait, and picking from it does what a click does, Quit included. The count on the dock's icon is a signal that every peer can read. The windows' actions are in a group GTK doesn't export, and of a command line sent there only `--no-window` is read |
| Files | By mode | Secrets are in the keyring, or in `~/.local/share/insulr/secrets` (0600 files in a 0700 directory). A session's secrets are staged in `$XDG_RUNTIME_DIR/insulr/sessions` (the same modes) for its shell to read and delete. The data and state directories, `~/.local/share/insulr` and `~/.local/state/insulr`, are 0700: insulrd and the app set that as they start, unless one is a link or someone else's. Crash reports, the notification history, and the connections, programs, and panes Insulr remembers are 0600 as well. Configuration under `~/.config/insulr` has the user's default modes |
| Ports on `127.0.0.1` | Any local user | The SOCKS proxy and the viewers' media server, above |

Against other users, the modes and the uid checks are the defense. Without `XDG_RUNTIME_DIR`, the runtime directory is `insulr-<uid>` in the temporary directory, and `check_runtime_dir()` refuses one that isn't the user's alone.

Against processes of the same user there is no defense, and there needn't be one. Where the code scopes a request, the scope is a convenience:

- `reachable()` scopes `read`, `send`, `run`, `keys`, `log`, `copied`, `process`, `read_lines`, `take_size`, `last_lines`, `drop_typed`, and `wait_prompt` to the caller's workspace, and `secret_value` is scoped the same way. `attach` is too for a caller in a workspace, and one in a Host view attaches to any terminal. `terminals`, `close_terminal`, `not_kept`, which closes a terminal that nothing shows, `report`, `seen`, `subscribe`, and `stage_session` aren't scoped.
- insulrd knows the caller by its terminal's token: 32 random bytes that it makes as it opens the terminal and puts in `INSULR_TERMINAL_TOKEN`, and of which it keeps only the SHA-256. `insulr` sends it with a connection's first request, and only to the socket named beside it. A caller that shows no token is scoped to nothing, and one whose token insulrd doesn't know, as after its terminal has ended, is refused whatever is scoped.
- The app acts on what's asked as a command run in `caller.terminal` or `caller.pane` would, and both come from the `INSULR_TERMINAL` and `INSULR_PANE` of whoever asks. insulrd puts the token's terminal in place of `caller.terminal` when there's one it knows.
- What's typed in terminals that synchronize input goes to the panes that take part, and for Ghostty, Kitty, and the like, through the `insulr terminal attach` that runs in the pane. The app gives it a ticket in `INSULR_SHARED_TYPING`, in the environment its terminal starts with, or in the request for another window of a Ghostty that runs already. attach takes that out of its own environment and uses it before it asks insulrd for the shell. So a command in a terminal can't pass for a pane, or hear the others, by what it inherits. A process of the user that reads the ticket in the moment before, from `/proc` or the session bus, can use it in the pane's place.

Request lines on the socket are 16 MiB at most, and what they carry has limits of its own (256 KB to type, 4,096 keys, 256 events).

A gap that holds even so: `stage_session` writes the staged variables to any path its `dotenv` names. The file it leaves has mode 0600, and it refuses another user's file or link, and a link that git tracks.

## Other machines

Insulr reaches another machine in four ways, and each lets a different amount back.

| Channel | What the other machine sends | What Insulr does | Gaps |
|---|---|---|---|
| A connection's terminal (`ssh`, `docker exec`, `kubectl exec`) | Bytes | Treats them as [terminal output](#terminal-output) | |
| The source's `remote_sh` command, which runs `sh` there | Usage readings, the files fetched, and the paths of files pasted | Reads lines in a fixed form, 64 KiB of each at most, and what's read whole up to a limit, 16 MB for most (`insulr_core::limited`). Values from a source's list are quoted as shell words before they reach `sh` here, and a line with one that would read as an option, as it starts with `-`, is left out (`expand_command()` in `connections.rs`) | |
| A link (`insulr host connect`, and shells kept there) | Replies, terminal frames, events, and agent states from that machine's insulrd, over a socket that Insulr's own ssh connection forwards | Frames are 1 MiB at most, reply lines 128 MiB, and what ssh writes to each of the link's logs 64 MiB, past which the machine's end of the link is closed. What a program there asks of the app goes through `far_allows()` in `answers.rs`: list the panes and tabs of that machine, open terminals there, and focus, close, resize, rename, color, or label its own panes. Of the panes beside them it's told nothing, and it can't list the windows. Nothing that runs a program, reads a file, or changes a setting here. What's typed in a pane that shows a shell kept there is read on this side, from the pane's terminal, so that machine has no say in what [Synchronize Input](/panes/terminals) types in terminals here | Of this computer it can learn the workspaces and window numbers its own panes are in, and the actions `insulr action list` has, with the user's keys for them |
| An Insulr opened for a machine (`insulr host open`) | Everything insulrd holds: workspaces, variables, and connections | Terminals run there. Browsers, viewers, and applications run here. A connection from there loses its `remote_sh`, `tunnel`, and `forward` commands, waypipe options, and sound as it arrives (`far::ours`), and this computer's sources say what runs for its command | |
| Applications at the other end (waypipe) | Wayland requests, and sound when the source says | The program is a [Wayland client](#wayland-clients) of its pane's compositor | With sound on, the program reaches this computer's sound server, and can record |

ssh is the only authentication, with the user's own configuration and keys. The link's connection is Insulr's own (`ControlPath` in the link's directory, `ClearAllForwardings=yes`), and nothing listens on the network. A terminal there finds an ssh agent only when the user's ssh configuration forwards one.

`insulr host install` fetches the programs from `insulr.dev/download` and checks them against the `SHA256SUMS` beside them, which has to be signed for that version with the key whose public half is built into `insulr`. Whoever can change the download can't make it run something else.

## Agents in panes

An agent in a terminal on this computer is a process of the user. It has the user's files, the session bus, the daemon socket, `insulr` with `INSULR_TERMINAL`, `INSULR_TERMINAL_TOKEN`, `INSULR_PANE`, and `INSULR_WORKSPACE` set, and the workspace's variables its pane sets, secrets among them. Text it reads may carry someone else's instructions: another terminal's output, a web page, a file.

Insulr treats a local agent as the user and gives it guardrails, which hold while the agent goes through `insulr` and don't confine an agent that goes around it.

| Guardrail | Where | How it's passed |
|---|---|---|
| Commands read, type, and take secrets only in their own workspace, and attach to its terminals alone from a workspace's | `reachable()`, `may_attach()`, and `in_its_own()` in insulrd, and `paste()` in `window/manage.rs` | `INSULR_TERMINAL_TOKEN` unset, the socket directly, or `insulr workspace shell` for another workspace's variables |
| Browser and application panes need a person's leave, by pane or for a profile | `window/access.rs`. `insulr preferences set` refuses the two keys, and `insulr pane request-access` opens a prompt no command answers | The two keys are in the profile's `gui.toml`, and the browser's data is in files, which the agent can write and read |
| A command whose dialog waits for a person, such as closing a pane that runs something, exits with 7 when nobody answers | `window/asking.rs` | `--yes` on the command, or the socket's own requests, such as `close_terminal` |
| Panes a program opens leave the focus where it is | `answers.rs` | |
| The guide tells agents what to leave alone | `insulr agent guide` | It's advice |

Insulr doesn't confine agents. Someone who wants one confined runs it where a boundary already is: in a container, a sandbox, or another machine, through a connection pane. It then reaches this computer as [another machine](#other-machines) does: through its terminal's bytes, and from a shell kept on another machine, through what `far_allows()` lets through.

## Wayland clients

Each program an application pane runs has a compositor of its own (`insulr-keeper`, built on smithay), in the app or in a keeper process that outlives it. Its clients are the programs the pane starts, programs from terminals that connect to the app's own socket by themselves, waypipe for programs on another machine, and the programs of a sandbox.

| What a client gets | Who |
|---|---|
| Windows, input while its view has the focus, shared memory and dmabuf buffers, the clipboard and drags through `wl_data_device`, text input, pointer constraints, `xdg-foreign` | Every client |
| `ext_data_control_v1` and `zwlr_data_control_v1`, which read and set the clipboard with no window | Only clients that connected by themselves, while their profile's preferences allow it (the default), and never one in a sandbox |
| Keyboard shortcut inhibition, and making a security context | Every client but one in a sandbox |
| Screen capture, input injection, layer shell, lists of other clients' windows | Nobody: the compositor has no such global |

A program that reaches the clipboard without a window gets a note in the window the first time.

A client that asks for more than any window needs is disconnected, with an error that says why, or goes without what it asked for (`crates/insulr-keeper/src/limits.rs`). The limits are on the size of a buffer, the memory the copies of buffers take, surfaces, windows, popups, how deep popups and subsurfaces go, regions, damage, clipboard types, and open files.

Input goes to the client of the view that has the focus or the pointer. A client can't take it by itself. A menu that grabs the keyboard is only for a client the user is using, and a window that fills the screen for one they're using or have just started. The pane a new window gets takes the focus on those same terms. The clipboard is offered to the client with the focus. Every client may set it, and one in a sandbox only while the user is using it. `xdg-foreign` handles and activation tokens are good only within one compositor, and a token never moves the focus to another pane.

Gaps:

- Which pane and profile a client that connected by itself belongs to is read from `/proc/<pid>/environ`, which the client controls, so the clipboard preference stops no program that sets out to get past it.
- A client that sends requests without stopping keeps its compositor from everything else, and the app with it when the compositor is in the app. `wayland-backend` reads a client's requests until there are none left, with nowhere to stop it.
- A panic while a request is answered disconnects every client of that compositor. A program from a terminal has a compositor of its own, but the panes of one browser share theirs, and a sandbox shares that of the program that started it. The sandbox's first window opens in that program's pane too, where using the one counts as using the other.
- A compositor inside the app shares its process, so a fault there takes the app with it. A keeper's doesn't.

## Files in repositories

Nothing in a workspace's directory configures Insulr. Layouts, connection sources, triggers, and preferences are all under `~/.config/insulr`.

| What Insulr reads there | What it does with it |
|---|---|
| `.git/HEAD` | The branch's name, for pane and tab names. Insulr never runs `git` |
| `.git/config` | The `origin` remote, for Render with GitHub alone |
| `.git/index` | Whether git tracks a link on the way to the `.env` file Insulr writes |
| Files and directory listings | Shown in [viewers](#viewers), and opened in editor panes, which are the user's own editor |

Insulr writes one file there: the `.env` a workspace's settings ask for, with the workspace's variables. It refuses a path that goes through a link git tracks, which leads where the repository's author chose though git makes it as the user's own. Gap: a link unpacked from an archive with no repository in it can't be told from the user's own, and is followed.

What the user's shell runs as it starts in a directory, and what the user's editor does with a file it opens, are for the shell and the editor to guard.

## Memory safety and parsers

A parser of untrusted input that can be made to crash or corrupt memory breaks whichever boundary it sits on. These are the parsers of the screen, the protocol's lines and frames, the TOML formats, links in output, what a link to another machine sends, and Wayland requests. The targets in `fuzz/` test them, and CI runs those on every push and for longer each night. Most of the `unsafe` code is typed data on GObjects and libc calls in the app.
