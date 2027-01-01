//! Stories of what shows over a window for a moment: the cheatsheet, the
//! card of the keys after the prefix, a step of the tour, the expo of
//! every pane, and the toasts that say something in the window.

use std::collections::BTreeMap;

use insulr_core::terminals::Size;

use super::headers::pane;
use super::*;

use crate::data::keep;

pub(super) fn components() -> Vec<Component> {
    vec![
        Component::new("Overlays", "Cheatsheet", cheatsheet_card)
            .about(
                "The keys for moving between panes, stacks, tabs, workspaces, and profiles, as they are now, over \
                 the panes while the cheatsheet's keys are held. Pressed only a moment, they leave it open. A \
                 shortcut without keys is left out, and so is a part with none.",
            )
            .args(vec![
                choice("keys", "Keys", &["As they start", "Some of your own", "None for profiles"]).under("Keys"),
            ])
            .frame(Frame::Centered)
            .backdrop(Backdrop::Terminal)
            .story("As the keys start", &[])
            .story("With keys of your own", &[("keys", "Some of your own")])
            .story("A part without keys", &[("keys", "None for profiles")]),
        Component::new("Overlays", "Prefix card", prefix_card)
            .about(
                "What the keys after the prefix do, shown where the cheatsheet shows a moment after the prefix is \
                 pressed, until a key is. Past twelve it lists them in two columns. Preferences › Prefix changes \
                 them, and a shortcut whose keys are taken away there is left out.",
            )
            .args(vec![
                choice("keys", "Keys after the prefix", &["As they start", "Some of your own", "Only a few"])
                    .under("Keys"),
            ])
            .frame(Frame::Centered)
            .backdrop(Backdrop::Terminal)
            .story("As the keys start", &[])
            .story("With keys of your own", &[("keys", "Some of your own")])
            .story("Few enough for one column", &[("keys", "Only a few")]),
        Component::new("Overlays", "Tour card", tour_card)
            .about(
                "A step of the tour, in a corner of the window: what it's about, the keys to try as they are now, \
                 and what to do to move on, which turns to Done once it's done. Back and Next move through the \
                 steps here too, and the × puts it away.",
            )
            .args(vec![
                number("step", "Step", (1.0, crate::tour::steps() as f64), 1.0).under("Tour"),
                switch("done", "What it suggests is done", false),
            ])
            .story("Welcome", &[])
            .story("Keys with digits", &[("step", "2")])
            .story("Something to try", &[("step", "3")])
            .story("Tried", &[("step", "3"), ("done", "true")])
            .story("Panes that need you", &[("step", "8")])
            .story("The last step", &[("step", "10")]),
        Component::new("Overlays", "Expo", expo_view)
            .about(
                "Every pane of the workspaces open in a window at once, each tab drawn small with its panes where \
                 they are, the tab shown in each workspace tinted. A pane out of sight shows what it showed last, \
                 and nothing until a picture of it has been taken. The panes behind another in its stack are named \
                 along its top. With several profiles, a check button shows every profile's workspaces.",
            )
            .args(vec![
                number("workspaces", "Workspaces", (1.0, 3.0), 2.0).under("Expo"),
                switch("behind", "Panes stacked behind another", false),
                switch("profiles", "Several profiles", false),
                switch("pictures", "Pictures of the panes", true),
            ])
            .frame(Frame::Fill)
            .story("Two workspaces", &[])
            .story("One workspace", &[("workspaces", "1")])
            .story("Stacked panes", &[("workspaces", "1"), ("behind", "true")])
            .story("Several profiles", &[("profiles", "true"), ("workspaces", "3")])
            .story("Before any picture is taken", &[("pictures", "false")]),
        Component::new("Overlays", "Toast", toast)
            .about(
                "What the window says at its foot. A pane's notification, while its profile's preferences say to \
                 say it there, has Go To and Preview while the pane is out of sight. A note, said once the first time \
                 Insulr does something by itself, stays until it's dismissed and has a button to the setting. \
                 Anything else is a line that goes after six seconds. The button raises it again.",
            )
            .args(vec![
                choice("kind", "Toast", &["A pane's, out of sight", "A pane's, in sight", "A note", "A message"])
                    .under("Toast"),
                text("said", "What it says", "claude needs you in 3: claude, docs")
                    .when("kind", &["A pane's, out of sight", "A pane's, in sight"]),
                number("seconds", "Stays for, in seconds, 0 till dismissed", (0.0, 30.0), 0.0)
                    .when("kind", &["A pane's, out of sight", "A pane's, in sight"]),
                choice(
                    "note",
                    "Note",
                    &["A program opened a pane", "A page went to the browser", "A program used the clipboard"],
                )
                .when("kind", &["A note"]),
                text("message", "What it says", "Its pane has closed").when("kind", &["A message"]),
            ])
            .story("Notification, out of sight", &[])
            .story(
                "Notification, in sight",
                &[("kind", "A pane's, in sight"), ("said", "cargo test finished in 3: zsh")],
            )
            .story("A note", &[("kind", "A note")])
            .story("A note about xdg-open", &[("kind", "A note"), ("note", "A page went to the browser")])
            .story("A message", &[("kind", "A message")])
            .story(
                "A long notification",
                &[(
                    "said",
                    "claude needs you: Allow rm -rf target/ and every build artifact under it? in 3: claude, docs",
                )],
            ),
    ]
}

fn cheatsheet_card(args: &Args) -> gtk::Widget {
    let chosen: &[(&str, &str)] = match args.get("keys") {
        "Some of your own" => &[
            ("focus-left", "<Super>h"),
            ("focus-right", "<Super>l"),
            ("focus-up", "<Super>k"),
            ("focus-down", "<Super>j"),
            ("next-tab", "<Super>Tab"),
        ],
        "None for profiles" => {
            &[("previous-profile", ""), ("next-profile", ""), ("recent-profile", ""), ("go-to-host", "")]
        }
        _ => &[],
    };
    let chosen: BTreeMap<String, String> = chosen.iter().map(|(id, keys)| (id.to_string(), keys.to_string())).collect();
    shortcuts::set_chosen(&chosen);
    let sheet = Cheatsheet::new();
    sheet.toggle(0);
    shortcuts::set_chosen(&BTreeMap::new());
    sheet.widget().clone().upcast()
}

fn prefix_card(args: &Args) -> gtk::Widget {
    const FEW: [&str; 8] =
        ["split-right", "split-down", "focus-left", "focus-right", "focus-up", "focus-down", "close-pane", "next-tab"];
    let chosen: BTreeMap<String, String> = match args.get("keys") {
        "Some of your own" => [("split-right", "bar"), ("split-down", "minus"), ("close-pane", "x"), ("go-to", "w")]
            .into_iter()
            .map(|(id, keys)| (id.to_string(), keys.to_string()))
            .collect(),
        "Only a few" => SHORTCUTS
            .iter()
            .filter(|s| shortcuts::takes_prefix(s) && !FEW.contains(&s.id))
            .map(|s| (s.id.to_string(), String::new()))
            .collect(),
        _ => BTreeMap::new(),
    };
    shortcuts::set_after_prefix(&chosen);
    let card = prefix::card();
    shortcuts::set_after_prefix(&BTreeMap::new());
    // Where the window shows it, in the cheatsheet's place.
    let sheet = Cheatsheet::new();
    sheet.show_card(&card);
    sheet.widget().clone().upcast()
}

fn tour_card(args: &Args) -> gtk::Widget {
    // Over a window's room, as the tour is, which lays it out as wide as
    // it asks: a box would ask how tall its text is at its narrowest.
    let room = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let over = gtk::Overlay::builder().child(&room).build();
    let last = crate::tour::steps() - 1;
    show_step(&over, (args.count("step").max(1) - 1).min(last), args.on("done"));
    over.upcast()
}

/// Shows step `index` of the tour over `over`'s room, in place of the one
/// shown, its buttons going to the steps they name as the tour's do.
fn show_step(over: &gtk::Overlay, index: usize, done: bool) {
    let room = over.child();
    let shown: Vec<gtk::Widget> =
        std::iter::successors(over.first_child(), |w| w.next_sibling()).filter(|w| Some(w) != room.as_ref()).collect();
    for card in shown {
        over.remove_overlay(&card);
    }
    let weak = over.downgrade();
    let card = crate::tour::step_card(index, done, move |to| match to {
        Some(to) if to < crate::tour::steps() => {
            act(format!("Showed step {}", to + 1));
            if let Some(over) = weak.upgrade() {
                show_step(&over, to, false);
            }
        }
        Some(_) => act("Finished the tour"),
        None => act("Put the tour away"),
    });
    card.set_halign(gtk::Align::Start);
    card.set_valign(gtk::Align::Start);
    // As far from the room's edges as from a window's.
    for set in [
        gtk::Widget::set_margin_start,
        gtk::Widget::set_margin_end,
        gtk::Widget::set_margin_top,
        gtk::Widget::set_margin_bottom,
    ] {
        set(card.upcast_ref(), 16);
    }
    // The room is as large as the card, once its style says how large.
    card.connect_realize(move |card| {
        let (_, natural) = card.preferred_size();
        if let Some(room) = &room {
            room.set_size_request(natural.width(), natural.height());
        }
    });
    over.add_overlay(&card);
}

thread_local! {
    /// The look the expo is given for terminals without one of their own,
    /// which no canned pane asks for: one for every story, as its CSS is
    /// for a class nothing in the storybook has.
    static TERMINALS: Rc<crate::terminal::Shared> = crate::terminal::Shared::new(Rc::default());
}

/// What a canned pane shows: its title, what's on its screen with the
/// SGR colors insulrd gives, and how many rows and columns that is.
type Screen = (&'static str, &'static str);

const ZSH: Screen = (
    "zsh",
    "\x1b[32m~/src/insulr\x1b[0m \x1b[1m❯\x1b[0m cargo test\n   \x1b[1;32mCompiling\x1b[0m insulr-gtk v0.1.0\n    \
     \x1b[1;32mFinished\x1b[0m test profile in 12.31s\n     \x1b[1;32mRunning\x1b[0m 214 tests\n\ntest result: \
     \x1b[32mok\x1b[0m. 214 passed; 0 failed\n\n\x1b[32m~/src/insulr\x1b[0m \x1b[1m❯\x1b[0m ",
);
const CLAUDE: Screen = (
    "claude",
    "\x1b[1m> \x1b[0mPush the branch and open a pull request\n\n\x1b[33m●\x1b[0m Bash(git push origin main)\n\n  \
     Allow this command?\n  \x1b[36m❯ 1. Yes\x1b[0m\n    2. Yes, and don't ask again\n    3. No",
);
const CARGO_WATCH: Screen = (
    "cargo watch",
    "[Running 'cargo check']\n    \x1b[1;32mChecking\x1b[0m insulr-gtk v0.1.0\n\x1b[1;33mwarning\x1b[0m: unused \
     variable: `at`\n  \x1b[1;34m-->\x1b[0m src/expo.rs:212:13\n    \x1b[1;32mFinished\x1b[0m dev profile in 3.02s\n\
     [Finished running. Exit status: 0]",
);
const NVIM: Screen = (
    "nvim",
    "\x1b[34m# Insulr\x1b[0m\n\nWorkspaces of terminals, browsers, and apps.\n\n\x1b[34m## Panes\x1b[0m\n\nSplit a \
     pane with \x1b[33mCtrl+Alt+R\x1b[0m.\n\x1b[2m~\x1b[0m\n\x1b[2m~\x1b[0m",
);
const TAIL: Screen = (
    "tail -f",
    "\x1b[2m12:04:01\x1b[0m GET /api/panes \x1b[32m200\x1b[0m 3ms\n\x1b[2m12:04:02\x1b[0m GET /api/tabs \
     \x1b[32m200\x1b[0m 2ms\n\x1b[2m12:04:05\x1b[0m POST /api/split \x1b[31m500\x1b[0m 41ms\n\x1b[2m12:04:07\x1b[0m GET \
     /api/panes \x1b[32m200\x1b[0m 3ms",
);
const HTOP: Screen = (
    "htop",
    "  CPU[\x1b[32m||||||\x1b[31m||\x1b[0m       31.2%]\n  Mem[\x1b[32m||||||||||\x1b[34m|||\x1b[0m  4.1G/15.5G]\n\n\
     \x1b[30;42m  PID USER   CPU% MEM% Command      \x1b[0m\n 4121 you    12.0  2.1 insulr-app\n 4188 you     \
     3.1  0.4 insulrd\n 5230 you     1.0  1.2 claude",
);

/// A pane of a tab the expo shows: its screen, and where it is in the
/// tab, in 0..1 coordinates.
type Placed = (Screen, (f64, f64, f64, f64));
/// A tab the expo story shows: its title, its height over its width and
/// its panes.
type Drawn = (&'static str, f64, Vec<Placed>);

/// The workspaces the expo story shows, each with its tabs.
fn workspaces(n: usize) -> Vec<(&'static str, Vec<Drawn>)> {
    let all = vec![
        (
            "insulr",
            vec![
                (
                    "review",
                    0.56,
                    vec![
                        (CLAUDE, (0.0, 0.0, 0.5, 1.0)),
                        (ZSH, (0.5, 0.0, 0.5, 0.5)),
                        (CARGO_WATCH, (0.5, 0.5, 0.5, 0.5)),
                    ],
                ),
                ("docs", 0.56, vec![(NVIM, (0.0, 0.0, 1.0, 1.0))]),
                ("server", 0.56, vec![(TAIL, (0.0, 0.0, 0.5, 1.0)), (HTOP, (0.5, 0.0, 0.5, 1.0))]),
            ],
        ),
        ("Host", vec![("zsh", 0.56, vec![(ZSH, (0.0, 0.0, 1.0, 1.0))])]),
        ("website", vec![("build", 0.56, vec![(CARGO_WATCH, (0.0, 0.0, 0.5, 1.0)), (TAIL, (0.5, 0.0, 0.5, 1.0))])]),
    ];
    all.into_iter().take(n.max(1)).collect()
}

/// A picture of `screen` as the expo draws a terminal out of sight, of a
/// pane `share` of a tab's width and height.
fn picture_of(screen: &str, share: (f64, f64), context: &gtk::pango::Context, dark: bool) -> Option<gdk::Paintable> {
    let settings = crate::settings::Settings::default();
    let font = gtk::pango::FontDescription::from_string(&settings.terminal_font());
    let (cols, rows) = ((share.0 * TAB_COLUMNS).round() as u16, (share.1 * TAB_ROWS).round() as u16);
    crate::screen::draw(screen, Size { rows, cols, ..Size::default() }, context, &font, &settings.terminal_colors(dark))
}

/// How many columns and rows of text a tab the expo story shows is.
const TAB_COLUMNS: f64 = 100.0;
const TAB_ROWS: f64 = 28.0;

fn expo_view(args: &Args) -> gtk::Widget {
    let expo = Expo::new();
    let context = expo.widget().pango_context();
    let mut sections = Vec::new();
    let mut number = 0;
    for (title, tabs) in workspaces(args.count("workspaces")) {
        let mut section = expo::Section { title: data(title).to_string(), tabs: Vec::new() };
        for (title, aspect, placed) in tabs {
            let first_tab = section.tabs.is_empty();
            let mut panes = Vec::new();
            for ((title, screen), (x, y, w, h)) in placed {
                number += 1;
                let leaf = pane(title, "~/src/insulr").upcast::<gtk::Widget>();
                let behind = match args.on("behind") && first_tab && panes.is_empty() {
                    true => ["codex", "tail -f", "htop", "less"]
                        .into_iter()
                        .map(|title| (title.to_string(), pane(title, "~/src/insulr").upcast()))
                        .collect(),
                    false => Vec::new(),
                };
                panes.push(expo::Pane {
                    number,
                    title: panes::title(&leaf).shown,
                    image: args.on("pictures").then(|| picture_of(screen, (w, h), &context, args.on("dark"))).flatten(),
                    focused: number == 1,
                    behind,
                    place: panes::Rect { x, y, w, h },
                    leaf,
                });
            }
            section.tabs.push(expo::Tab { title: data(title).to_string(), selected: first_tab, aspect, panes });
        }
        sections.push(section);
    }
    let picks = expo::Picks {
        go: Rc::new(|leaf: &gtk::Widget| act(format!("Went to {}", panes::title(leaf).shown))),
        preview: Rc::new(|leaf: &gtk::Widget, _| act(format!("Previewed {}", panes::title(leaf).shown))),
        look: TERMINALS.with(Rc::clone),
        all_profiles: args.on("profiles").then(|| expo::AllProfiles {
            on: false,
            keys: shortcuts::label(ALL_PROFILES),
            set: Rc::new(|on| act(format!("All profiles: {on}"))),
        }),
    };
    expo.open(sections, picks);
    // What holds it keeps it, as the window's `App` does.
    // Tall enough to show a workspace on the component's page, where it
    // doesn't fill the stage.
    let holder = gtk::Box::builder().hexpand(true).vexpand(true).height_request(560).build();
    expo.widget().set_hexpand(true);
    holder.append(expo.widget());
    keep(&holder, "insulr-storybook-expo", expo);
    holder.upcast()
}

/// The toast the args say, its buttons telling the Actions panel.
fn toast_of(args: &Args) -> adw::Toast {
    match args.get("kind") {
        "A note" => {
            let text = match args.get("note") {
                "A page went to the browser" => notes::browsed(data("gh")),
                "A program used the clipboard" => notes::used_clipboard("/usr/bin/wl-copy"),
                _ => notes::opened_pane(data("gitg"), true),
            };
            let toast = notes::note_toast(&text);
            toast.connect_button_clicked(|_| act("Opened the setting in Preferences"));
            toast
        }
        "A message" => message_toast(args.get("message")),
        kind => {
            let seconds = args.count("seconds") as u32;
            let (toast, _, preview) = history::pane_toast(args.get("said"), seconds, kind == "A pane's, out of sight");
            if let Some(preview) = preview {
                toast.connect_button_clicked(|_| act("Went to the pane"));
                let shown = toast.downgrade();
                preview.connect_clicked(move |_| {
                    if let Some(toast) = shown.upgrade() {
                        toast.dismiss();
                    }
                    act("Previewed the pane");
                });
            }
            toast
        }
    }
}

fn toast(args: &Args) -> gtk::Widget {
    let raise = gtk::Button::builder()
        .label(data("Raise it again"))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    let under = gtk::Box::builder().height_request(200).width_request(720).build();
    under.append(&raise);
    raise.set_hexpand(true);
    let overlay = crate::longer::toasts();
    overlay.set_child(Some(&under));
    overlay.add_toast(toast_of(args));
    let (weak, args) = (overlay.downgrade(), args.clone());
    raise.connect_clicked(move |_| {
        if let Some(overlay) = weak.upgrade() {
            overlay.add_toast(toast_of(&args));
        }
    });
    overlay.upcast()
}
