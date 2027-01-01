//! Stories of the lists Insulr finds things in: the rows of the palette,
//! which the queue, the notification history, Go To and the command
//! palette all show; the switcher the keys that go back open; the keys a
//! picker takes; and the finder that finds a file or directory by typing.

use std::path::Path;

use super::cues::{STATES, cue_of, since, state_args, with};
use super::*;
use crate::cue::{Cue, Need};
use crate::data::keep;
use crate::history::Kind as Said;
use crate::i18n::{self, gettext, ngettext, pgettext};

pub(super) fn components() -> Vec<Component> {
    vec![
        Component::new("Lists", "Queue row", queue_row)
            .about(
                "A pane in the queue the bell opens: its mark, its title, where it is, what its agent said, and how \
                 long it has waited. Panes at work and idle agents are folded under the rest. A neighbor that's \
                 done shows how rows line up.",
            )
            .args(with(
                state_args(STATES),
                [
                    text("title", "Title", "claude").under("Row"),
                    text("detail", "What it says", "Claude Code needs your permission: Allow git push?"),
                ],
            ))
            .story("Needs your permission", &[])
            .story(
                "Asks for a password",
                &[("kind", "Sign-in or password"), ("title", "sudo"), ("detail", "A program asks for a password")],
            )
            .story(
                "Failed",
                &[
                    ("state", "Failed"),
                    ("title", "codex"),
                    ("detail", "Codex stopped with an error: Rate limit reached"),
                    ("waited", "12"),
                ],
            )
            .story("Done", &[("state", "Done"), ("detail", "Claude Code is done: Pushed 3 commits"), ("waited", "2")])
            .story("New output", &[("state", "New output"), ("title", "tail -f"), ("detail", "New output")])
            .story("At work, folded", &[("state", "Working"), ("detail", "Claude Code is working")])
            .story(
                "A long title",
                &[
                    ("title", "a pane with a long name of its own that runs on and on"),
                    (
                        "detail",
                        "Claude Code needs your permission: Allow rm -rf target/ and every build artifact under it?",
                    ),
                ],
            )
            .story_by("A list of every kind", every_queue_row),
        Component::new("Lists", "Command palette row", command_row)
            .about(
                "A command in the command palette, under its group's heading while nothing's typed, with its keys \
                 at its end. A shortcut's title, which says all it does, is split where what it is ends, the rest \
                 going on the line under it.",
            )
            .args(vec![
                choice("command", "Command", COMMANDS).under("Row"),
                switch("heading", "Under its group's heading", true),
            ])
            .story("A command with keys", &[])
            .story("A command without keys", &[("command", "split-left")])
            .story("A title that stays whole", &[("command", "close-pane")])
            .story("Found by typing", &[("command", "maximize-pane"), ("heading", "false")])
            .story_by("Commands under their groups", every_command),
        Component::new("Lists", "History row", history_row)
            .about(
                "Something Insulr said, in the notification history beside the queue: its kind's mark, its title, \
                 bold until it's read, where it was said and how long ago, and what it said under that. Grayed once \
                 its pane has closed. The picked row has a button that clears it. Things said while Insulr was \
                 closed are listed under headings of their own.",
            )
            .args(vec![
                choice("kind", "Kind", &KIND_NAMES).under("Row"),
                text("title", "Title", "claude needs you"),
                text("body", "What it said", "Allow git push origin main?"),
                text("place", "Where", "insulr › review"),
                number("minutes", "Minutes ago", (0.0, 600.0), 4.0),
                switch("unread", "Unread", true),
                switch("gone", "Its pane has closed", false),
                switch("picked", "Picked", false),
                choice("section", "Heading", &SECTION_NAMES),
            ])
            .story("Unread", &[])
            .story("Read", &[("unread", "false")])
            .story("Its pane has closed", &[("gone", "true"), ("unread", "false")])
            .story("Picked, with its button", &[("picked", "true")])
            .story(
                "A command failed",
                &[
                    ("kind", "A command failed"),
                    ("title", "cargo build failed (exit status 101)"),
                    ("body", "error[E0425]: cannot find value `at` in this scope"),
                    ("place", "insulr › build"),
                ],
            )
            .story(
                "While Insulr was closed",
                &[
                    ("kind", "A program failed"),
                    ("title", "ssh prod failed (exit status 255)"),
                    ("body", "Connection to 10.0.0.4 closed by remote host."),
                    ("place", "Host › prod"),
                    ("section", "While Insulr was closed"),
                    ("minutes", "95"),
                ],
            )
            .story_by("A row of each kind", every_history_row),
        Component::new("Lists", "Switcher", switcher_card)
            .about(
                "The panes, tabs, workspaces, or profiles used last, the one in use first, while the keys that go \
                 back to them are held. It shows once they're held a moment, with the one before picked; the keys \
                 again pick the next, a number goes straight to one, and letting go goes to the one picked. It \
                 lists twelve at most.",
            )
            .args(vec![
                choice("level", "Goes back through", &["Panes", "Tabs", "Workspaces", "Profiles"]).under("Switcher"),
                number("count", "How many", (2.0, 16.0), 5.0),
                number("picked", "The one picked", (1.0, 12.0), 2.0),
                switch("long", "Long titles", false),
            ])
            .frame(Frame::Centered)
            .backdrop(Backdrop::Terminal)
            .docs(Docs::Grid)
            .story("Recent panes", &[])
            .story("Recent tabs", &[("level", "Tabs")])
            .story("Recent workspaces", &[("level", "Workspaces")])
            .story("Recent profiles", &[("level", "Profiles"), ("count", "3")])
            .story("Further back", &[("picked", "4")])
            .story("Long titles", &[("long", "true")])
            .story("More than it lists", &[("count", "16"), ("picked", "12")]),
        Component::new("Lists", "Key hints", key_hints)
            .about(
                "The keys a picker takes, under its list: keycaps, then what each does. They wrap onto more lines \
                 when the picker is narrow.",
            )
            .args(vec![
                choice("picker", "Picker", &["A connection pane's", "An application pane's", "Choosing a connection"])
                    .under("Hints"),
                switch("narrow", "Narrow", false),
            ])
            .story("In a connection pane", &[])
            .story("In an application pane", &[("picker", "An application pane's")])
            .story("Choosing a connection", &[("picker", "Choosing a connection")])
            .story("Wrapped when narrow", &[("narrow", "true")]),
        Component::new("Lists", "Finder", finder)
            .about(
                "Finds a file or directory by typing, as fzf does: a few letters of its path, matched fuzzily and \
                 ranked, the letters that matched in bold. While nothing's typed it lists what it was given to \
                 offer, as a viewer's launcher offers the files it shows, or else what its keys do. Typing here \
                 finds in a canned directory, not one on disk.",
            )
            .args(vec![
                text("typed", "Typed", "").under("Finder"),
                choice("want", "Finds", &["Files", "Directories"]),
                switch("offered", "Offers files while nothing's typed", true),
                switch("reading", "Still reading the directory", false),
            ])
            .story("Offering files", &[])
            .story("Nothing typed", &[("offered", "false")])
            .story("Matches", &[("typed", "winrs")])
            .story("Finding a directory", &[("want", "Directories"), ("typed", "src")])
            .story("Nothing matches", &[("typed", "zqx")])
            .story("Still looking", &[("typed", "zqx"), ("reading", "true")]),
    ]
}

/// A row of the queue's list for a pane showing `cue`.
fn queue_entry(cue: Cue, title: &str, detail: &str, age: &str) -> gtk::ListBoxRow {
    let (said, title_said) = (format!("Go to {title}"), title.to_string());
    let entry = crate::palette::Entry {
        item: crate::palette::Item {
            title: data(title).into(),
            group: data("insulr › review").into(),
            keys: None,
            shortcut: None,
            run: Box::new(move |_| act(said.clone())),
            preview: None,
            pane: None,
        },
        id: String::new(),
        mark: Some(crate::palette::Mark { icon: "", classes: Vec::new(), tooltip: cue.words(), cue: Some(cue) }),
        detail: Some(data(detail).into()),
        age: Some(age.into()),
        folded: matches!(cue, Cue::Working | Cue::Idle),
        dismiss: None,
        later: None,
        unread: false,
        gone: false,
        section: None,
    };
    let _ = title_said;
    crate::palette::row(&entry, 1, true, None)
}

fn queue_row(args: &Args) -> gtk::Widget {
    let list = gtk::ListBox::builder().css_classes(["palette-list"]).width_request(520).build();
    if let Some(cue) = cue_of(args.get("state"), args) {
        let age = crate::queue::age(since(args), crate::queue::now());
        list.append(&queue_entry(cue, args.get("title"), args.get("detail"), &age));
    }
    list.append(&queue_entry(Cue::Done, "codex", "Codex is done: Pushed 3 commits", "2m"));
    list.upcast()
}

fn every_queue_row(_: &Args) -> gtk::Widget {
    let list = gtk::ListBox::builder().css_classes(["palette-list"]).width_request(560).build();
    let cases: [(Cue, &str, &str, &str); 7] = [
        (
            Cue::Blocked(Need::Permission),
            "claude",
            "Claude Code needs your permission: Allow git push origin main?",
            "4m",
        ),
        (Cue::Blocked(Need::Auth), "sudo", "A program asks for a password", "1m"),
        (Cue::Error, "codex", "Codex stopped with an error: Rate limit reached", "12m"),
        (Cue::Done, "claude", "Claude Code is done: Pushed 3 commits", "2m"),
        (Cue::New, "tail -f", "New output", "30s"),
        (Cue::Working, "claude", "Claude Code is working", "5m"),
        (Cue::Idle, "claude", "Claude Code is waiting", "1h"),
    ];
    for (cue, title, detail, age) in cases {
        list.append(&queue_entry(cue, title, detail, age));
    }
    list.upcast()
}

/// The commands the command palette row story picks from, by shortcut.
const COMMANDS: &[&str] = &["split-right", "split-left", "close-pane", "maximize-pane", "next-tab", "go-to"];

/// The command palette's entry for the shortcut `id`, as the window's
/// palette lists it.
fn command_entry(id: &str) -> Option<crate::palette::Entry> {
    let shortcut = shortcuts::find(id)?;
    let said = format!("Ran {}", shortcut.title.english());
    Some(crate::palette::command_entry(crate::palette::Item {
        title: shortcut.title.get(),
        group: shortcut.section.get(),
        keys: shortcuts::accels(shortcut).first().and_then(|a| shortcuts::accel_label(a)),
        shortcut: Some(shortcut.id),
        run: Box::new(move |_| act(said.clone())),
        preview: None,
        pane: None,
    }))
}

/// A list of `rows` as a palette's, each under its heading when it's the
/// first with that one.
fn palette_list(rows: Vec<(Option<String>, gtk::ListBoxRow)>, width: i32) -> gtk::ListBox {
    let list = gtk::ListBox::builder().css_classes(["palette-list"]).width_request(width).build();
    let headings: Vec<Option<String>> = rows.iter().map(|(heading, _)| heading.clone()).collect();
    list.set_header_func(move |row, before| {
        let of = |row: &gtk::ListBoxRow| usize::try_from(row.index()).ok().and_then(|i| headings.get(i).cloned()?);
        match of(row).filter(|heading| before.and_then(of).as_ref() != Some(heading)) {
            Some(heading) => row.set_header(Some(&crate::palette::heading(&heading))),
            None => row.set_header(None::<&gtk::Widget>),
        }
    });
    for (_, row) in rows {
        list.append(&row);
    }
    list
}

/// `list` scrolled as the palette's dialog scrolls it, as tall as it is.
/// It's measured as it is there: a list with headings measured for its
/// width at a given height asks its rows for the wrong heights.
fn scrolled(list: &gtk::ListBox) -> gtk::Widget {
    gtk::ScrolledWindow::builder()
        .child(list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .build()
        .upcast()
}

fn command_row(args: &Args) -> gtk::Widget {
    let Some(entry) = command_entry(args.get("command")) else { return caption("No such shortcut").upcast() };
    let heading = args.on("heading").then(|| entry.item.group.clone());
    scrolled(&palette_list(vec![(heading, crate::palette::row(&entry, 0, false, None))], 580))
}

fn every_command(_: &Args) -> gtk::Widget {
    let mut sections: Vec<crate::i18n::Text> = Vec::new();
    let mut rows = Vec::new();
    for shortcut in SHORTCUTS.iter().filter(|s| !s.digits && !shortcuts::accels(s).is_empty()) {
        let shown = rows
            .iter()
            .filter(|(heading, _): &&(Option<String>, _)| heading.as_deref() == Some(&*shortcut.section.get()));
        if shown.count() == 3 || (!sections.contains(&shortcut.section) && sections.len() == 3) {
            continue;
        }
        if !sections.contains(&shortcut.section) {
            sections.push(shortcut.section);
        }
        if let Some(entry) = command_entry(shortcut.id) {
            rows.push((Some(shortcut.section.get()), crate::palette::row(&entry, 0, false, None)));
        }
    }
    rows.sort_by_key(|(heading, _)| sections.iter().position(|s| Some(s.get()) == *heading));
    scrolled(&palette_list(rows, 580))
}

/// What the history row story's kinds are called, and each kind.
const KINDS: [(&str, Said); 11] = [
    ("An agent needs you", Said::Blocked),
    ("An agent is done", Said::Done),
    ("An agent failed", Said::AgentFailed),
    ("A command finished", Said::Finished),
    ("A command failed", Said::Failed),
    ("A program failed", Said::Ended),
    ("A bell", Said::Bell),
    ("A terminal went quiet", Said::Quiet),
    ("A trigger matched", Said::Trigger),
    ("A program's notification", Said::Program),
    ("An error in Insulr", Said::Crashed),
];

const KIND_NAMES: [&str; 11] = {
    let mut names = [""; 11];
    let mut i = 0;
    while i < KINDS.len() {
        names[i] = KINDS[i].0;
        i += 1;
    }
    names
};

const SECTION_NAMES: [&str; 4] =
    ["None", history::SECTIONS[0].english(), history::SECTIONS[1].english(), history::SECTIONS[2].english()];

/// The history's row for something of `kind` said `minutes` ago, with the
/// button that clears it.
fn history_entry(kind: Said, title: &str, body: &str, place: &str, minutes: f64) -> crate::palette::Entry {
    let now = crate::queue::now();
    let time = now.saturating_sub((minutes * 60.0) as u64);
    let when = glib::DateTime::from_unix_local(time as i64)
        .ok()
        .and_then(|time| time.format("%Y-%m-%d %H:%M").ok())
        .map(|time| time.to_string())
        .unwrap_or_default();
    let (said, cleared) = (format!("Went to where {title} was said"), format!("Cleared {title}"));
    crate::palette::Entry {
        item: crate::palette::Item {
            title: data(title).into(),
            group: data(place).into(),
            keys: None,
            shortcut: None,
            run: Box::new(move |_| act(said.clone())),
            preview: None,
            pane: None,
        },
        id: String::new(),
        mark: Some(history::history_mark(kind, &when)),
        detail: Some(data(body).to_string()).filter(|body| !body.is_empty()),
        age: Some(crate::queue::age(time, now)),
        folded: false,
        dismiss: Some(Box::new(move |_| act(cleared.clone()))),
        later: None,
        unread: true,
        gone: false,
        section: None,
    }
}

/// The history's row for `entry`, with its button that clears it.
fn history_list_row(entry: &crate::palette::Entry) -> gtk::ListBoxRow {
    let clear = crate::palette::row_clear(&pgettext("an action", "Clear"));
    let cleared = format!("Cleared {}", entry.item.title);
    clear.connect_clicked(move |_| act(cleared.clone()));
    crate::palette::row(entry, 2, true, Some(clear))
}

fn history_row(args: &Args) -> gtk::Widget {
    let kind = KINDS.iter().find(|(name, _)| *name == args.get("kind")).map_or(Said::Blocked, |(_, kind)| *kind);
    let mut entry = history_entry(kind, args.get("title"), args.get("body"), args.get("place"), args.number("minutes"));
    entry.unread = args.on("unread");
    entry.gone = args.on("gone");
    let section = history::SECTIONS.into_iter().find(|section| section.english() == args.get("section"));
    let heading = section.map(|section| section.get());
    let row = history_list_row(&entry);
    let list = palette_list(vec![(heading, row.clone())], 580);
    if args.on("picked") {
        list.select_row(Some(&row));
    }
    scrolled(&list)
}

fn every_history_row(_: &Args) -> gtk::Widget {
    let said: [(&str, &str, &str); 11] = [
        ("claude needs you", "Allow git push origin main?", "insulr › review"),
        ("claude is done", "Pushed 3 commits", "insulr › review"),
        ("codex failed", "Rate limit reached", "insulr › agents"),
        ("Finished: cargo test", "test result: ok. 214 passed; 0 failed", "insulr › tests"),
        (
            "cargo build failed (exit status 101)",
            "error[E0425]: cannot find value `at` in this scope",
            "insulr › build",
        ),
        ("ssh prod failed (exit status 255)", "Connection to 10.0.0.4 closed by remote host.", "Host › prod"),
        ("Bell", "4: zsh", "insulr › review"),
        ("2: tail -f is quiet", "Nothing new for 30 seconds", "website › logs"),
        ("Errors in the server log", "2: tail -f", "website › logs"),
        ("Deploy finished", "prod is on v2.3.1", "website › deploy"),
        ("insulrd had an error", "called `Option::unwrap()` on a `None` value\nsrc/daemon.rs:812:31", ""),
    ];
    let rows = KINDS
        .iter()
        .zip(said)
        .enumerate()
        .map(|(i, ((_, kind), (title, body, place)))| {
            let mut entry = history_entry(*kind, title, body, place, (i * 7) as f64);
            entry.unread = i < 4;
            (None, history_list_row(&entry))
        })
        .collect();
    palette_list(rows, 580).upcast()
}

/// What the switcher story lists for `level`, the one in use first: each
/// one's number, title and what it says beside it.
fn recent(level: Level, count: usize, long: bool) -> Vec<switcher::Entry> {
    let canned: Vec<(Option<usize>, String, String)> = match level {
        Level::Pane => [
            (Some(1), "claude", panes::Kind::Terminal),
            (Some(3), "cargo watch", panes::Kind::Terminal),
            (Some(2), "localhost:5173", panes::Kind::Browser),
            (None, "tail -f", panes::Kind::Terminal),
            (Some(4), "README.md", panes::Kind::Viewer),
            (Some(5), "prod", panes::Kind::Connection),
        ]
        .into_iter()
        .map(|(n, title, kind)| (n, title.to_string(), kind.label().to_string()))
        .collect(),
        Level::Tab => [(Some(1), "review", 3), (Some(3), "docs", 1), (Some(2), "server", 2), (Some(4), "tests", 1)]
            .into_iter()
            .map(|(n, title, panes)| {
                let detail = if panes > 1 { ngettext!("{n} pane", "{n} panes", panes) } else { String::new() };
                (n, title.to_string(), detail)
            })
            .collect(),
        Level::Workspace => [
            (Some(1), "insulr", String::new()),
            (Some(0), "Host", crate::far::host_detail()),
            (Some(2), "website", String::new()),
        ]
        .into_iter()
        .map(|(n, title, detail)| (n, title.to_string(), detail))
        .collect(),
        Level::Profile => [(Some(1), "Personal", 4, 1), (Some(2), "Work", 7, 0), (Some(3), "Writing", 1, 0)]
            .into_iter()
            .map(|(n, title, workspaces, waiting)| {
                let mut detail = vec![ngettext!("{n} workspace", "{n} workspaces", workspaces)];
                if waiting > 0 {
                    detail.push(ngettext!("{n} waiting", "{n} waiting", waiting));
                }
                (n, title.to_string(), i18n::list(&detail))
            })
            .collect(),
    };
    let kind = format!("{level:?}").to_lowercase();
    let more = (canned.len() + 1..).map(|n| (Some(n).filter(|n| *n <= 9), format!("{kind} {n}"), String::new()));
    canned
        .into_iter()
        .chain(more)
        .take(count)
        .map(|(number, title, detail)| {
            let title = match long {
                true => format!("{title}, with a long name of its own that runs on and on"),
                false => title,
            };
            data(&title);
            let said = format!("Went to {title}");
            switcher::Entry { number, title, detail, go: Box::new(move |_| act(said.clone())) }
        })
        .collect()
}

fn switcher_card(args: &Args) -> gtk::Widget {
    let level = match args.get("level") {
        "Tabs" => Level::Tab,
        "Workspaces" => Level::Workspace,
        "Profiles" => Level::Profile,
        _ => Level::Pane,
    };
    let entries = recent(level, args.count("count").max(2), args.on("long"));
    // The keys that opened it, as `Switcher::open` reads them.
    let accel = shortcuts::find(level.id()).and_then(|s| shortcuts::accels(s).into_iter().next());
    let key = accel.and_then(gtk::accelerator_parse).map_or(gdk::Key::VoidSymbol, |(key, _)| key);
    let (card, rows) = switcher::card(&level.heading(), &entries, key);
    let picked = (args.count("picked").max(1) - 1).min(rows.len() - 1);
    rows[picked].add_css_class("selected");
    card
}

fn key_hints(args: &Args) -> gtk::Widget {
    let hints = match args.get("picker") {
        "An application pane's" => crate::app::LAUNCHER_KEYS,
        "Choosing a connection" => crate::connection::CHOOSER_KEYS,
        _ => crate::connection::PICKER_KEYS,
    };
    let flow = crate::picker::key_hints(hints);
    if !args.on("narrow") {
        return flow.upcast();
    }
    let clamp = adw::Clamp::builder().maximum_size(320).tightening_threshold(320).child(&flow).build();
    clamp.set_halign(gtk::Align::Start);
    clamp.upcast()
}

/// What the finder story finds in: paths under a project's directory,
/// each with whether it's a directory.
const PATHS: &[(&str, bool)] = &[
    ("README.md", false),
    ("Cargo.toml", false),
    ("docs", true),
    ("docs/guide.md", false),
    ("docs/storybook.md", false),
    ("docs/insulr.pdf", false),
    ("docs/images", true),
    ("docs/images/expo.png", false),
    ("crates", true),
    ("crates/insulr-core", true),
    ("crates/insulr-core/src", true),
    ("crates/insulr-core/src/terminals.rs", false),
    ("crates/insulr-gtk", true),
    ("crates/insulr-gtk/src", true),
    ("crates/insulr-gtk/src/window.rs", false),
    ("crates/insulr-gtk/src/window", true),
    ("crates/insulr-gtk/src/window/storybook.rs", false),
    ("crates/insulr-gtk/src/finder.rs", false),
    ("crates/insulr-gtk/src/viewer.rs", false),
    ("crates/insulr-gtk/src/style.css", false),
    ("screencasts/tour.mp4", false),
];

/// Where the finder story's paths are, which isn't on disk.
const BASE: &str = "/storybook/insulr";

fn finder(args: &Args) -> gtk::Widget {
    let want =
        if args.get("want") == "Directories" { crate::finder::Want::Folders } else { crate::finder::Want::Files };
    let paths: Vec<(&str, bool)> =
        PATHS.iter().copied().filter(|(_, dir)| *dir || want == crate::finder::Want::Files).collect();
    for (path, _) in &paths {
        data(path);
    }
    let base = Path::new(BASE);
    let finder = crate::finder::Finder::of_paths(base, want, &paths, args.on("reading"), |path| {
        act(format!("Picked {}", path.display()))
    });
    if args.on("offered") && want == crate::finder::Want::Files {
        let offered: Vec<_> = ["README.md", "docs/guide.md", "docs/images/expo.png", "docs/insulr.pdf"]
            .into_iter()
            .map(|path| base.join(path))
            .collect();
        finder.offer(&offered);
    }
    let browse = gtk::Button::builder()
        .label(gettext("Browse…"))
        .tooltip_text(gettext("Open one with the file chooser"))
        .build();
    browse.connect_clicked(|_| act("Opened the file chooser"));
    finder.bar.append(&browse);
    finder.entry.set_text(args.get("typed"));
    let holder = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .width_request(560)
        .height_request(380)
        .css_classes(["picker"])
        .build();
    holder.append(&finder.widget);
    // What holds it keeps it, as a viewer's launcher does.
    keep(&holder, "insulr-finder", finder);
    holder.upcast()
}
