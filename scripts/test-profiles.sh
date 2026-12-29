#!/usr/bin/env bash
# Writes the [TEST] profiles, each set up as people commonly set Insulr up,
# for trying a change against more than your own preferences. Each one's
# gui.toml has only what differs from the defaults. Its Host view's startup
# layout is a terminal that prints what the profile is for and what it
# sets, from about.txt beside its gui.toml, the first time the Host view
# opens with no panes kept. A missing profile is created through insulrd;
# one that's there gets its name, preferences and those two files back,
# undoing what testing changed.
#
#   scripts/test-profiles.sh                    every profile below
#   scripts/test-profiles.sh eye-candy sysadmin just those, by id after test-
#
# Insulr keeps the preferences of a profile it has loaded, and saves them
# over the file with its next change, so writing those of one that's there
# needs Insulr closed. Creating one doesn't. It runs $INSULR, else insulr
# from PATH, else target/release/insulr. `insulr profile delete test-NAME`
# deletes one.
set -euo pipefail
cd "$(dirname "$0")/.."
unset INSULR_HOST

insulr=${INSULR:-$(command -v insulr || echo target/release/insulr)}
config=${XDG_CONFIG_HOME:-$HOME/.config}/insulr

declare -A names settings abouts
order=()

# profile ID NAME, with its gui.toml on stdin.
profile() {
  order+=("$1")
  names[$1]=$2
  settings[$1]=$(cat)
}

# about ID, with what its Host view prints on stdin.
about() {
  abouts[$1]=$(cat)
}

profile defaults "Defaults" <<'EOF'
color = "slate"
icon = "emblem-system-symbolic"
EOF

about defaults <<'EOF'
What a new user gets: nothing set but this color and icon.
Layout     full sidebar, tabs on the right, columns scrolling sideways
Panes      6px gaps, 8px corners, 2px border
Programs   built-in terminal, browser and viewer
EOF

profile tiling-wm "Tiling WM" <<'EOF'
color = "teal"
icon = "utilities-terminal-symbolic"
animations = "off"
browser = "chromium"
browser_tabs = "off"
terminal = "builtin"
editor = "neovim"
terminal_scheme = "nord"
terminal_cursor = "block"
terminal_cursor_blink = "off"
paste_check = "never"

[notifications]
programs = "ignored"

[queue]
count = "hidden"

[layout]
sidebar = "hidden"
workspace_tabs = "top"
header_bar = "top_edge"
arrangement = "main_stack"
main_side = "left"
main_share = 55
pane_headers = "focused"
pane_headers_keep_room = true
focus_follows_mouse = true
gaps = 0
corners = 0
border = 1
EOF

about tiling-wm <<'EOF'
For someone coming from i3, sway or Hyprland.
Layout     main and stack, no sidebar, tabs along the top
Header     only at the window's top edge
Panes      header on the focused one, room kept on the rest; no gaps, 1px border
Behavior  focus follows the mouse, animations off
Programs   built-in terminal (Nord, steady block), Neovim, Chromium
Quiet      queue count hidden, program notifications ignored, pastes unchecked
EOF

profile gnome-light "GNOME light" <<'EOF'
color = "yellow"
accent = "desktop"
icon = "weather-clear-symbolic"
theme = "light"
animations = "system"
browser = "builtin"
browser_tabs = "top"
search_engine = "duckduckgo"
editor = "gnome_text_editor"
terminal_scheme = "gnome"
terminal_cursor = "ibeam"
terminal_cursor_blink = "on"

[notifications]
in_use = "toast"

[layout]
sidebar = "full"
tabs_in_sidebar = "grouped"
header_bar = "always"
arrangement = "manual"
even_panes = "keep_dragged"
EOF

about gnome-light <<'EOF'
A GNOME user who wants Insulr to look like the rest of the desktop.
Look       light style, the desktop's accent, animations as the desktop says
Layout     tabs under each workspace in the sidebar, header always shown
Panes      arranged by hand; dividers you drag stay put
Programs   GNOME Text Editor, built-in browser with DuckDuckGo, tabs on top
Terminal   GNOME colors, blinking I-beam cursor
Notices    toasts while Insulr is in use
EOF

profile eye-candy "Eye candy" <<'EOF'
color = "purple"
icon = "applications-graphics-symbolic"
editor = "zed"
terminal_scheme = "catppuccin-mocha"

[agents]
shape = "dots"

[layout]
arrangement = "scroll"
scroll_columns = 3
stack_tabs = "accordion"
opacity = 85
chrome_opacity = 75
blur_behind = true
blur_dialogs = true
gaps = 12
corners = 14
terminal_padding = 16
border = 3
border_gradient = "pink"
glow = 12
dim = 15
fade = 10
desaturate = 30
animation_speed = 75
EOF

about eye-candy <<'EOF'
Every look setting turned up, to see how they combine.
Opacity    panes 85%, bars 75%, blur behind the window and dialogs
Panes      12px gaps, 14px corners, 3px border running to pink, 12px glow
Unfocused  dimmed 15%, faded 10%, desaturated 30%
Layout     3 columns scrolling sideways, accordion stack tabs, slower animations
Programs   Zed, Catppuccin Mocha with 16px padding, agent marks as dots
EOF

profile agent-wrangler "Agent wrangler" <<'EOF'
color = "orange"
icon = "applications-engineering-symbolic"
terminal_scheme = "one-dark"
terminal_bell = "mark"
terminal_mark = "settled"

[notifications]
programs = "said"

[agents]
said_in_pane = true
said_in_tab = true
said_in_header_bar = true
said_while_working = true

[layout]
sidebar = "full"
tabs_in_sidebar = "mixed"
sidebar_queue = true
arrangement = "grid"
grid_columns = 3
usage_in_panes = true
usage_in_tabs = true
usage_in_workspaces = true
usage_in_profiles = true
EOF

about agent-wrangler <<'EOF'
Many Claude Code or Codex panes at once.
Layout     grid of 3 columns, every tab mixed in the sidebar, queue there too
Marks      new output marks a pane once it settles; the bell marks it too
Agents     what they say shows in the pane, tab and header, while working too
Notices    programs' own notifications are said
Usage      figures in panes, tabs, workspaces and the header
Terminal   One Dark
EOF

profile external-apps "External apps" <<'EOF'
color = "green"
icon = "computer-symbolic"
terminal = "kitty"
browser = "chromium"
editor = "vscode"
app_browser_profile = "default"
editor_profile = "default"

[layout]
sidebar_side = "right"
workspace_tabs = "left"
arrangement = "deck"
stack_tabs = "right"
EOF

about external-apps <<'EOF'
Your own terminal, browser and editor, in application panes.
Programs   Kitty, Chromium, VS Code
Profiles   each app uses its usual profile or data directory, so a copy
           already running outside Insulr gets in the way
Layout     main and deck, sidebar on the right, tabs on the left
Stacks     tabs down the right
EOF

profile small-laptop "Small laptop" <<'EOF'
color = "pink"
icon = "emoji-travel-symbolic"
theme = "system"
terminal_font = "DejaVu Sans Mono 9"
terminal_scheme = "dracula"

[layout]
sidebar = "compact"
sidebar_meter = false
workspace_tabs = "left"
tab_sidebar_hidden = true
arrangement = "monocle"
pane_headers = "top_edge"
gaps = 0
terminal_padding = 4
usage_in_panes = false
usage_in_tabs = false
usage_in_workspaces = false
usage_in_profiles = false
EOF

about small-laptop <<'EOF'
A small laptop screen.
Style      as the desktop says
Layout     compact sidebar without the meter, tab list hidden until hovered
Panes      one at a time (monocle), headers only at the top edge, no gaps
Terminal   DejaVu Sans Mono 9, Dracula, 4px padding
Usage      no figures
EOF

profile sysadmin "Sysadmin" <<'EOF'
color = "red"
icon = "network-server-symbolic"
editor = "vim"
terminal_scheme = "gruvbox-dark"
terminal_cursor = "underline"
terminal_scrollback = 100000
terminal_bell = "sound"
terminal_mark = "off"
paste_check = "lines"
paste_strip_prompt = true
login_shells = true
sync_scope = "workspace"
notify_command_seconds = 30

[notifications]
in_use = "desktop"

[agents]
enabled = false

[layout]
sidebar_side = "right"
header_bar = "always"
arrangement = "manual"
even_panes = "all"
EOF

about sysadmin <<'EOF'
Servers and careful pasting, without AI agents.
Agents     off
Pasting    asks before anything with a line break; strips $ and # prompts
Terminal   bell sounds, no output marks, 100,000 lines, login shells
Look       Gruvbox, underline cursor; Vim for editing
Notices    on the desktop; a command counts as done after 30 s
Layout     arranged by hand, panes evened out as they open and close,
           input sync across the workspace, sidebar on the right
EOF

chosen=("$@")
[ ${#chosen[@]} -gt 0 ] || chosen=("${order[@]}")
for id in "${chosen[@]}"; do
  if [ -z "${names[$id]+set}" ]; then
    echo "There's no test profile $id. They're: ${order[*]}" >&2
    exit 2
  fi
done

# Whether insulrd runs as its service here: the user manager has its socket
# unit, and is on the bus the service would have. units::service() in
# crates/insulr-core/src/units.rs, which insulr checks, is the same.
service() {
  local env bus dir
  systemctl --user show --property=FragmentPath --value insulrd.socket 2>/dev/null | grep -q . &&
    env=$(systemctl --user show-environment 2>/dev/null) &&
    bus=$(printf "%s\n" "$env" | sed -n "s/^DBUS_SESSION_BUS_ADDRESS=//p") &&
    dir=$(printf "%s\n" "$env" | sed -n "s/^XDG_RUNTIME_DIR=//p") &&
    busctl --address="${bus:-unix:path=${dir:-/run/user/$(id -u)}/bus}" status org.freedesktop.systemd1 >/dev/null 2>&1
}

if ! "$insulr" profile list >/dev/null 2>&1; then
  if service; then
    "$insulr" daemon start >/dev/null
  else
    # Without its service, insulrd runs as Insulr's sidecar, and ends as
    # Insulr quits. This runs one of its own, which ends as this does,
    # rather than one an Insulr opened next would keep.
    insulrd=$(dirname "$insulr")/insulrd
    [ -x "$insulrd" ] || insulrd=insulrd
    exec {sidecar}> >(INSULR_LOG=warn exec "$insulrd" --sidecar)
    for _ in {1..50}; do
      "$insulr" profile list >/dev/null 2>&1 && break
      sleep 0.1
    done
  fi
fi

listed=$("$insulr" profile list --json)
ids=$(python3 -c 'import json, sys; print("\n".join(p["id"] for p in json.load(sys.stdin)))' <<<"$listed")
there() {
  grep -qx "test-$1" <<<"$ids"
}

# Whether either build's Insulr is open. The window list doesn't say: with
# Insulr closed, insulrd lists the windows it keeps for the next one.
open() {
  local app
  for app in dev.insulr.Insulr dev.insulr.Insulr.Devel; do
    INSULR_APP_ID=$app "$insulr" queue >/dev/null 2>&1 && return 0
  done
  return 1
}

for id in "${chosen[@]}"; do
  if there "$id" && open; then
    echo "Insulr is open, and would save the preferences it has of test-$id over these. Quit it, then run this again." >&2
    exit 1
  fi
done

for id in "${chosen[@]}"; do
  name="[TEST] ${names[$id]}"
  dir=$config/profiles/test-$id
  mkdir -p "$dir" "$config/layouts/workspaces/test-$id"
  printf '%s\n' "${settings[$id]}" >"$dir/gui.toml"
  {
    printf '\033[1m%s\033[0m\n' "$name"
    printf '%s\n\n' "${abouts[$id]}"
    printf 'scripts/test-profiles.sh %s puts it back, with Insulr closed.\n' "$id"
  } >"$dir/about.txt"
  # Arranged as the profile arranges a new tab, which a layout's tab
  # without an arrangement isn't. A space first keeps the line out of the
  # shell's history, where it ignores those.
  arrange=$(sed -n 's/^arrangement = "\(.*\)"$/\1/p' <<<"${settings[$id]}")
  printf '[[tab]]\narrange = "%s"\n\n[[tab.pane]]\ntype_in = " clear; cat %s"\n' "${arrange:-scroll}" "'$dir/about.txt'" \
    >"$config/layouts/workspaces/test-$id/@host.toml"
  if there "$id"; then
    "$insulr" profile rename "test-$id" "$name"
    echo "test-$id: written again"
  else
    made=$("$insulr" profile create "$name")
    if [ "$made" != "test-$id" ]; then
      echo "$name was created as $made, so its preferences in test-$id aren't its own" >&2
      exit 1
    fi
    echo "test-$id: created"
  fi
done
