# Configuration files

Insulr keeps its settings in TOML files under `~/.config/insulr`, or `$XDG_CONFIG_HOME/insulr`. Preferences changes nearly all of them for you, and [`insulr preferences`](/reference/insulr#insulr-preferences) does from a shell.

| File | What it holds |
|---|---|
| [`config.toml`](#config-toml) | where secrets are kept |
| [`gui.toml`](#gui-toml) | the shortcuts and other settings every profile shares |
| `profiles/<id>/profile.toml` | a [profile's](#profiles) name |
| `profiles/<id>/gui.toml` | a [profile's preferences](#a-profile-s-gui-toml) |
| `profiles/<id>/connections.toml` | a profile's saved connections and [connection sources](/reference/connection-sources) |
| `workspaces/<name>.toml` | a [workspace](#workspaces) |
| `layouts/<name>.toml` | a [layout](#layouts) |

## Editing the files by hand

| File | How to edit it |
|---|---|
| a `gui.toml` | close Insulr first, as it writes the whole file when a setting changes |
| `connections.toml`, a layout | at any time. Insulr reads it again when it needs it |
| `config.toml`, a `profile.toml`, a workspace's file | restart insulrd after the edit, with Restart insulrd in the main menu or [`insulr daemon restart`](/reference/insulr#insulr-daemon). Where insulrd doesn't run as a service, that ends the terminals it keeps |

Insulr doesn't keep comments in a file it saves.

| When a file has a mistake | What happens |
|---|---|
| `config.toml`, a `profile.toml`, or a workspace's file | the window shows the file and the line in a banner. Terminals go on running, and nothing else works until you've fixed the file and restarted insulrd. An unknown key is a mistake |
| `connections.toml` | a connection pane says what's wrong, and Insulr saves nothing to the file |
| a `gui.toml` that isn't TOML | Insulr copies it to `gui.toml.bad` and starts with the defaults |
| a value in `gui.toml` that Insulr doesn't take | Insulr says so once and uses the default. The file keeps the value |

`version`, at the top of a file, is the format it's in. You can leave it out of a file you write.

Configuration files, on the General page of Preferences, opens `config.toml` and `~/.config/insulr`.

### Going back to an older Insulr

An older Insulr refuses a file that a newer one has saved, and can't save changes to such a `gui.toml`. Before a newer Insulr writes over a file in an older format, it copies it to `<name>.v<N>`, such as `config.toml.v1`. To go back, close Insulr and rename each copy to `<name>`. Changes made since are lost.

## `config.toml`

| Key | Default | What it holds |
|---|---|---|
| `secret_store` | `"auto"` | where [secrets](/guide/environment) are kept: `"keyring"`, the desktop's; `"file"`, files in `~/.local/share/insulr/secrets/` that only you can read; or `"auto"`, the keyring when there is one and files otherwise |

## `gui.toml`

| Key | Default | What it holds |
|---|---|---|
| `profile` | `"default"` | the id of the profile Insulr starts on, which is the one used last |
| `profile_order` | `[]` | the profiles' ids in the order they're listed. The others follow |
| `usage_seconds` | `2` | how often resource usage is read, in seconds |
| `shell_search` | `true` | GNOME Shell's search finds panes and workspaces |
| `icon_count` | `true` | Insulr's icon in the dock counts the panes that need attention |
| `tray_icon` | `true` | Insulr has an icon in the tray |
| `show_hide_key` | `false` | a key of the desktop's [shows and hides Insulr](/guide/windows) |
| `ask_before_quit` | `true` | quitting always asks |
| `ask_before_palette_changes` | `true` | the command palette asks before it changes a preference |
| `toured` | `false` | the tour doesn't start by itself again |
| `notes_shown` | `[]` | the notes about what Insulr did by itself that have been shown: `programs_in_panes`, `xdg_open_in_workspace`, and `programs_clipboard`. `insulr preferences reset notes_shown --app` shows them again |
| `window_width`, `window_height` | `0` | the size of new windows, 0 for the default |
| `maximized` | `false` | new windows are maximized |
| `pass_shortcuts` | `false` | Insulr's shortcuts go to the pane |
| `peek_escape` | `"closes"` | <kbd>Escape</kbd> in a peek or preview `"closes"` it, or goes to the `"pane"` |
| `peek_width`, `peek_height` | `0` | a peek's size, in percent of the window, 0 for the default |
| `[shortcuts]` | empty | the keys of each shortcut changed, in GTK's syntax with spaces between, or `""` for none |
| `[shortcuts_left]` | empty | the kinds of pane each shortcut is left to: `terminal`, `browser`, and `app`, with spaces between |
| `[prefix_keys]` | empty | the keys that do each shortcut after the [prefix](/reference/shortcuts#a-prefix-as-tmux-has), with spaces between: GDK's names, such as `v`, `backslash`, or `<Shift>Left`, or `""` for none |

[Keyboard shortcuts](/reference/shortcuts) has the shortcuts' names. One with a digit has all nine of its keys:

```toml
[shortcuts]
sidebar = "F8"
rename-tab = ""
go-to-pane = "<Super>1 <Super>2 <Super>3 <Super>4 <Super>5 <Super>6 <Super>7 <Super>8 <Super>9"

[shortcuts_left]
next-pane = "browser app"
```

## Profiles

A profile's files are in `~/.config/insulr/profiles/<id>/`. The id comes from the profile's first name, in lower-case letters, digits, and `-`, and stays when you rename it. The first profile's is `default`. Deleting a profile deletes the directory.

`profile.toml` has one key, `name`, the profile's name, up to 40 characters.

## A profile's `gui.toml`

A color is `blue`, `teal`, `green`, `yellow`, `orange`, `red`, `pink`, `purple`, `slate`, or `#rrggbb`. An icon is a symbolic icon's name or a picture's absolute path. A workspace is written as its [key](#workspaces).

### The profile's look and its panes

| Key | Default | What it holds |
|---|---|---|
| `color` | `""` | the profile's color, `""` for none |
| `accent` | `""` | the accent color: `""` for the profile's color or else the desktop's accent, or `"desktop"` |
| `icon` | `""` | the profile's icon, `""` for a person |
| `theme` | `"dark"` | `"system"`, `"light"`, or `"dark"` |
| `animations` | `"system"` | `"system"`, `"on"`, or `"off"` |
| `interface_font` | `""` | the interface's font, such as `"Cantarell 11"`, `""` for the desktop's |
| `keep_panes` | `true` | terminals and application panes go on running when Insulr closes, and show again when it opens |
| `end_leftovers` | `true` | closing a terminal also ends what outlives it, such as `nohup` jobs. For new terminals |
| `fullscreen_in_pane` | `false` | a fullscreen page or window stays in its pane, in new browser and application panes |
| `stack_new_windows` | `true` | a program's new window gets a pane of its own, stacked on the first. Off, both share a pane |
| `finder_skipped` | `["node_modules", "target", "__pycache__", "venv", "dist", "build"]` | the names of directories the file finder skips |
| `[[pane_types]]` | none | [pane types of your own](/guide/panes): `name`, `command`, `key` (the letter or digit that picks it), `terminal` (`false` to run in an application pane), and `ask_before_closing`. The last two are `true` by default |

### Workspaces and hosts

| Key | Default | What it holds |
|---|---|---|
| `workspace_order` | none | the workspaces in the sidebar's order. The others follow |
| `archived_workspaces` | none | the [archived](/guide/workspaces) workspaces |
| `[workspace_looks]` | none | each workspace's `color` and `icon` |
| `[workspace_browser_profiles]` | empty | the browser profile of each workspace's browser panes: `"isolated"`, `"private"`, or `"shared:NAME"`, where `"shared:shared"` is the built-in shared one |
| `workspace_hosts` | none | the workspaces whose machine's usage shows under Host |
| `[[usage_hosts]]` | none | [other machines whose usage shows](/guide/resources): `name` and `command`, which runs `sh` there, such as `ssh devbox sh` |
| `hidden_hosts` | none | the machines left out of the sidebar's meter. This computer is `"This computer"` |

### `[layout]`

How the profile's windows look. What you change in a window, such as the sidebar with <kbd>F9</kbd>, is saved here too.

| Key | Default | What it holds |
|---|---|---|
| `sidebar` | `"full"` | `"full"`, `"compact"`, or `"hidden"` |
| `sidebar_width` | `0` | in pixels, 0 for the default |
| `sidebar_side` | `"left"` | `"left"` or `"right"` |
| `sidebar_meter` | `true` | the Host meter shows in the sidebar |
| `sidebar_queue` | `false` | the queue shows in the sidebar |
| `sidebar_brand` | `true` | Insulr's name and logo show in the sidebar |
| `workspace_tabs` | `"right"` | where a workspace's tabs are: `"top"`, or in a tab sidebar on the `"left"` or `"right"` |
| `tabs_in_sidebar` | `"apart"` | the sidebar lists tabs too: `"apart"` for no, `"grouped"` under their workspaces, or `"mixed"` in one tree |
| `tab_sidebar_hidden` | `false` | the tab sidebar is hidden |
| `tab_sidebar_width` | `0` | in pixels, 0 for the default |
| `header_bar` | `"windowed"` | the header bar shows `"always"`, except in fullscreen (`"windowed"`), or only at the window's top edge (`"top_edge"`) |
| `pane_headers` | `"always"` | headers show `"always"`, on the `"focused"` pane, or only at a pane's top edge (`"top_edge"`) |
| `pane_headers_keep_room` | `false` | with `"focused"`, the other panes keep an empty strip for theirs |
| `pane_headers_off` | `[]` | the kinds of pane whose headers show only at the top edge: `terminal`, `browser`, `app`, `viewer`, `editor`, `connection` |
| `stack_tabs` | `"top"` | a new stack's tabs: `"top"`, `"left"`, `"right"`, or `"accordion"` |
| `stack_tabs_width` | `0` | the width of tabs down a stack's side, in pixels, 0 for the default |
| `side_buttons` | `false` | a mouse's back and forward buttons go through the panes used |
| `focus_follows_mouse` | `false` | moving the pointer into a pane gives it the focus |
| `even_panes` | `"off"` | in a Manual tab, panes get equal shares again when one opens or closes: `"off"`, `"all"`, or `"keep_dragged"` to leave dividers you've moved |
| `split_alike` | `["connection"]` | the kinds of pane that split into another like themselves, not a terminal: `connection`, `browser`, `viewer`, `editor`, `app`, and `type` for your own |
| `name_new_tabs` | `true` | a new tab asks for its name |
| `arrangement` | `"scroll"` | how new tabs arrange their panes: `"scroll"`, `"main_stack"`, `"deck"`, `"grid"`, `"monocle"`, or `"manual"` |
| `main_side` | `"left"` | the main pane's side: `"left"`, `"top"`, `"right"`, or `"bottom"` |
| `main_share` | `55` | the main pane's share, from 10 to 90 percent |
| `grid_columns` | `0` | a grid's columns, from 1 to 8, or 0 for about as many as rows |
| `scroll_columns` | `2` | how many columns fit across a tab that scrolls sideways, from 1 to 6 |
| `column_widths` | `[33, 50, 67, 100]` | the widths <kbd>Alt+Shift+W</kbd> steps a column through, in percent |
| `edge_marks` | `true` | a mark shows that there are more columns past the edge. Off, a little of the next column does |
| `wheel_by_column` | `true` | a mouse wheel scrolls such a tab a column at a time |
| `sideways_scroll` | `true` | scrolling sideways moves along such a tab without <kbd>Alt</kbd> |
| `opacity` | `100` | the panes' background, in percent. Below 100, the desktop shows through |
| `chrome_opacity` | `100` | the same for the header bar, the tab bar, and the sidebars |
| `blur_behind` | `true` | the desktop blurs what shows through. It takes GTK 4.24 and GNOME 51, KDE Plasma 6.7, or niri 26.04 |
| `blur_dialogs` | `false` | the panes blur behind the palette, Go To, peeks, and dialogs |
| `dim` | `0` | how far panes without the focus fade, up to 90 percent |
| `fade` | `0` | how see-through panes without the focus are, up to 90 percent |
| `desaturate` | `0` | how much color panes without the focus lose, in percent |
| `gaps` | `6` | the space between panes, up to 48 pixels. 0 for a line |
| `corners` | `8` | how round panes' corners are, up to 32 pixels. Needs `gaps` |
| `terminal_padding` | `8` | the space around a terminal's text, up to 32 pixels |
| `border` | `2` | the focused pane's border, up to 8 pixels |
| `border_gradient` | `""` | a second color for the border, `""` for none |
| `glow` | `0` | the focused pane's glow, up to 32 pixels. Needs `gaps` |
| `border_motion` | `"glide"` | how the border moves with the focus: `"glide"`, `"fade"`, or `"none"` |
| `animation_speed` | `100` | from 25 to 400 percent |
| `animate_panes` | `true` | panes glide to their places |
| `animate_stacks` | `true` | panes slide in as a stack changes |
| `usage_in_panes`, `usage_in_tabs`, `usage_in_workspaces`, `usage_in_profiles` | `false` | resource usage shows in pane headers, the tab sidebar, the workspaces' rows, and the header bar |
| `usage_tabs_below` | `false` | a tab's usage shows under its name |
| `usage_cpu`, `usage_memory`, `usage_processes`, `usage_ports` | `true` | which figures show |

### Terminals

[Terminals](/panes/terminals) describes these.

| Key | Default | What it holds |
|---|---|---|
| `terminal` | `"builtin"` | `"builtin"`, `"ghostty"`, `"kitty"`, `"alacritty"`, or `"custom"` |
| `custom_terminal` | `""` | the command for `"custom"`, such as `foot` or `wezterm start --always-new-process` |
| `custom_terminal_exec` | `""` | what goes between it and a command to run, such as `-e` |
| `login_shells` | `false` | shells are login shells, which read `~/.profile` |
| `shell_integration` | `true` | bash, zsh, and fish tell Insulr where commands start and end |
| `term_program` | `"insulr"` | `TERM_PROGRAM` in terminals, `""` to leave it unset |
| `terminal_scheme` | `""` | the color scheme's id, `""` for the default |
| `terminal_tint` | `10` | how much of the profile's color the background takes, in percent |
| `[[custom_schemes]]` | none | your color schemes: `id` (`custom-` and a number), `name`, and `dark` and `light`, each with `foreground`, `background`, and `palette` |
| `terminal_font` | `""` | the font, such as `"JetBrains Mono 12"`, `""` for the desktop's monospace |
| `terminal_scrollback` | `4096` | lines kept above the screen |
| `terminal_cursor` | `"block"` | `"block"`, `"ibeam"`, or `"underline"` |
| `terminal_cursor_blink` | `"system"` | `"system"`, `"on"`, or `"off"` |
| `terminal_bell` | `"off"` | what the bell does: `"off"`, `"mark"` the pane, or `"sound"`, which marks it too |
| `terminal_mark` | `"immediate"` | when new output marks a pane out of sight: `"immediate"`, `"settled"`, or `"off"` |
| `terminal_settle_seconds` | `2.0` | how long output stops before `"settled"` marks the pane, from 0.1 to 3,600 |
| `terminal_grace_seconds` | `2.0` | how long output doesn't count after a pane goes out of sight, up to 3,600 |
| `terminal_title` | `""` | what terminal panes are called, with `${title}` for the program's title |
| `terminal_sixel` | `true` | terminals draw SIXEL images |
| `terminal_program_background` | `"padding"` | a full-screen program's background color fills the `"padding"`, the `"header"` too, or neither (`"off"`) |
| `terminal_background_image` | `""` | the path of a picture behind the text |
| `terminal_image_fit` | `"fill"` | `"fill"`, `"fit"`, `"stretch"`, `"tile"`, `"center"`, or `"span"` for one picture across the window |
| `terminal_image_opacity` | `30` | how much of the picture shows, in percent |
| `terminal_image_blur` | `0` | how far the picture is blurred, up to 64 |
| `terminal_copy` | `true` | programs can copy to the clipboard with OSC 52 |
| `terminal_focus_click` | `false` | the click that focuses a terminal reaches its program too |
| `reconnect_dropped` | `true` | a dropped ssh connection is [made again](/panes/connections) |
| `connection_file_links` | `"ask"` | what <kbd>Ctrl</kbd>+click on a path in a connection pane does: `"ask"`, `"fetch"` a copy, open the path `"here"`, or `"copy"` it |
| `paste_check` | `"sudo"` | when a paste asks first: `"sudo"` for text with sudo in it, `"lines"` for text with a line break too, or `"never"` |
| `paste_strip_prompt` | `false` | pasting leaves out a `$` or `#` prompt at the start of each line |
| `paste_strip_trailing` | `false` | pasting leaves out spaces and line breaks at the end |
| `paste_tab_spaces` | `0` | Paste Special turns a tab into this many spaces, 0 to keep it |
| `paste_unix_endings` | `true` | Paste Special turns Windows line endings into Unix ones |
| `secret_enter` | `false` | typing a secret presses <kbd>Enter</kbd> after it |
| `sync_scope` | `"tab"` | synchronized input reaches the terminals of the `"tab"`, or of every synchronized tab in the `"workspace"` or the `"profile"` |
| `programs_in_panes` | `true` | programs started in terminals open their windows in application panes |
| `programs_clipboard` | `true` | those programs can read and write the clipboard at any time, as `wl-copy` and `wl-paste` need |
| `[[custom_links]]` | none | text to make a link: `pattern`, a PCRE2 regular expression, and `command`, a URL or a command line, with `$0` for the match and `$1` to `$9` for its groups |
| `[[triggers]]` | none | what to do when a line matches: `pattern`, `action` (`"notify"`, `"rename"`, `"mark"`, `"send"`, `"run"`, or `"secret"`), and `parameter`, with `$0` to `$9` too |

### Notifications, the queue, and agents

[Notifications](/guide/notifications) and [Agents](/automation/agents) describe these. The notifications here are the desktop's.

| Key | Default | What it holds |
|---|---|---|
| `notify_command_done` | `true` | notify when a command finishes out of sight |
| `notify_command_seconds` | `10` | only for a command that ran this long |
| `notify_bell` | `false` | notify when a program out of sight rings the bell or asks for attention |
| `notify_silence_seconds` | `10` | how long a terminal is quiet before a pane that's watched for it notifies |

Under `[notifications]`:

| Key | Default | What it holds |
|---|---|---|
| `in_use` | `"history"` | where notifications go while you use Insulr: only the `"history"`, a `"toast"`, or the `"desktop"` |
| `toast_seconds` | `3` | how long a toast stays |
| `programs` | `"kept"` | programs' own notifications are `"kept"` in the history, `"said"` as Insulr's are, or `"ignored"` |
| `keep` | `true` | the history is kept when Insulr restarts |
| `days` | `7` | for how many days |
| `under_workspace` | `true` | a workspace's latest unread notification shows under its name |

Under `[queue]`:

| Key | Default | What it holds |
|---|---|---|
| `count` | `"marks"` | beside the bell: `"marks"` for each state, the `"count"` of panes, or `"hidden"` for no bell |
| `new_output` | `true` | panes with new output join the queue |

Under `[agents]`:

| Key | Default | What it holds |
|---|---|---|
| `enabled` | `true` | agents' status is read |
| `done`, `working` | `true` | these states show |
| `password_prompts` | `true` | a password prompt out of sight marks its pane |
| `pane_header`, `tab`, `workspace_mark` | `true` | the mark shows in the pane's header, on its tab, and by its workspace |
| `window_title` | `false` | the window's title says the state |
| `header_tint` | `true` | the pane's header takes the state's color |
| `blocked_color`, `error_color`, `done_color` | `""` | the states' colors as `#rrggbb`, `""` for the default |
| `said_in_pane`, `said_in_tab`, `said_in_header_bar` | `false` | the agent's message shows in the pane's header, its tab, and the header bar |
| `said_under_workspace` | `true` | it shows under the workspace's name |
| `said_while_working` | `false` | messages show while the agent works too |
| `notify_blocked`, `notify_done` | `true` | notify when an agent needs you, and when one is done or failed out of sight |
| `sound_blocked`, `sound_done` | `false` | those play a sound |

### Browsers

[Browsers](/panes/browsers) describes these.

| Key | Default | What it holds |
|---|---|---|
| `browser` | `"builtin"` | `"builtin"`, `"firefox"`, `"chromium"` (or Google Chrome when that's what's installed), or `"custom"` |
| `custom_browser` | `""` | the command for `"custom"` |
| `browser_tabs` | `"top"` | built-in browsers' tabs: `"top"`, `"left"`, `"right"`, or `"hidden"`. With `"off"` a new tab is a tab of the workspace's, and with `"stack"` a pane stacked on this one |
| `browser_tab_width` | `0` | the width of the tab list, in pixels, 0 for the default |
| `search_engine` | `"google"` | `"google"`, `"duckduckgo"`, `"kagi"`, `"startpage"`, `"brave"`, or `"custom"` |
| `custom_search` | `""` | the search URL for `"custom"`, with `%s` for the words |
| `shared_browser_profiles` | `[]` | the shared browser profiles you've added |
| `app_browser_profile` | `"workspace"` | the profile Firefox and Chromium start with in application panes: their own `"default"`, one per Insulr `"profile"`, or one per `"workspace"` |
| `browse_in_workspace` | `true` | `BROWSER` in a workspace's terminals opens pages in the workspace |
| `xdg_open_in_workspace` | `true` | `xdg-open` there does too |
| `browse_through_connection` | `true` | a workspace on another machine browses through that machine |
| `agents_use_browser_panes` | `false` | agents can use every browser pane. Only Preferences changes it, and a new profile starts with it off |

### Editors, viewers, and applications

[Editors](/panes/editors), [Viewers](/panes/viewers), and [Applications](/panes/applications) describe these.

| Key | Default | What it holds |
|---|---|---|
| `editor` | none | `"neovim"`, `"vim"`, `"helix"`, `"emacs"`, `"micro"`, `"nano"`, `"vscode"`, `"vscodium"`, `"zed"`, `"gnome_text_editor"`, or `"custom"`. Without it, the one `$VISUAL` or `$EDITOR` names, or the first installed |
| `custom_editor` | `""` | the command for `"custom"` |
| `custom_editor_in_terminal` | `false` | it runs in a terminal |
| `editor_profile` | `"workspace"` | the data directory VS Code, VSCodium, and Zed start with in application panes: `"default"`, `"profile"`, or `"workspace"` |
| `edit_in_workspace` | `false` | `EDITOR` and `VISUAL` in a workspace's terminals open files in an editor pane |
| `viewer` | `"builtin"` | `"builtin"` or `"custom"` |
| `custom_viewer` | `""` | the command for `"custom"` |
| `custom_viewer_in_terminal` | `false` | it runs in a terminal |
| `custom_viewer_types` | `""` | the extensions of the files it shows, `""` for all |
| `markdown_renderer` | `"local"` | new viewers render Markdown on this computer (`"local"`) or with `"github"` |
| `viewer_page_width` | `980` | the widest a page gets, in pixels |
| `viewer_full_width` | `false` | pages fill the pane |
| `viewer_wrap_lines` | `false` | long lines of code wrap |
| `viewer_smooth_scrolling` | `true` | viewers scroll smoothly |
| `app_stop_seconds` | `5` | how long a program has to end once its last pane has closed, before it's stopped |
| `programs_take_shortcuts` | `false` | a program that asks for every key gets them without asking you |
| `x11_in_panes` | `true` | X11 programs run in application panes. Needs xwayland-satellite |
| `agents_use_app_panes` | `false` | agents can take screenshots of every application pane. Only Preferences changes it, and a new profile starts with it off |
| `[[launchers]]` | none | the launcher's buttons, in place of Insulr's own: `label` and `command` |

## Workspaces

A workspace is the file `workspaces/<name>.toml`. In a profile other than the default one, it's `workspaces/<id>/<name>.toml`, and the workspace's key is `<id>/<name>`, such as `work/app1`. In the default profile the key is the name.

A name is up to 64 characters, without `/` or a space at either end, and doesn't start with `-`, `@`, or `.`.

| Key | Default | What it holds |
|---|---|---|
| `profile` | its directory's | the id of its profile, which has to match the directory the file is in |
| `directory` | none | the directory its panes start in |
| `[[environment]]` | none | its variables: `name`, `default` (whether new terminals get it), and `source` |
| `[connection]` | none | what its terminals connect to: `name` and `command`, and `env`, `remote_sh`, `tunnel`, `forward`, `waypipe`, `sound`, `keep`, and `source` when they're set, as a [saved connection](/reference/connection-sources#saved-connections) has |

| A variable's `source.kind` | Its value |
|---|---|
| `"value"` | `source.value`, as plain text |
| `"secret"` | stored [apart](#config-toml), and never in this file |
| `"command"` | what the command in `source.command` prints on this computer, as each terminal starts |

```toml
profile = "default"
directory = "/home/you/src/app1"

[[environment]]
name = "RUST_LOG"
default = true
source = { kind = "value", value = "debug" }

[[environment]]
name = "GH_TOKEN"
default = true
source = { kind = "command", command = "gh auth token" }

[[environment]]
name = "API_KEY"
default = false
source = { kind = "secret" }

[connection]
name = "devbox"
command = "ssh devbox"
```

## Layouts

| File | What it holds |
|---|---|
| `layouts/<name>.toml` | a layout |
| `layouts/workspaces/<name>.toml` | the startup layout of a workspace of the default profile |
| `layouts/workspaces/<profile>/<name>.toml` | that of another profile's workspace |
| `layouts/workspaces/@host.toml`, `layouts/workspaces/<profile>/@host.toml` | that of a profile's Host view |

[Layout files](/reference/layout-files) has the format.
