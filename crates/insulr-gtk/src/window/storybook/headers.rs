//! Stories of panes: a pane's header with its band, mark and chips, a
//! stack of panes, a tab's panes split with the focus frame round one,
//! and a tab whose panes scroll sideways, with the marks of those out of
//! view at its edges.

use insulr_core::agents::AgentState;
use insulr_core::windows::Shape;

use super::cues::{STATE, STATES, agent, agent_of, cue_of, state_args, with};
use super::*;
use crate::cue::{Cue, Need, Tone};
use crate::settings::StackTabs;

pub(super) fn components() -> Vec<Component> {
    vec![
        Component::new("Panes", "Pane header", pane_header)
            .about(
                "A pane's header: the mark of its state before its title, a band across it in the state's color \
                 while an agent needs you, failed, or is done, and chips for its modes (SYNC, READ-ONLY, LOG, KEYS, \
                 SHORTCUTS, SIZED), icons alone when it's narrow. The frame means focus only.",
            )
            .args(with(
                state_args(STATES),
                [
                    text("message", "What the agent said", "Allow git push origin main?")
                        .when("state", &["Needs you", "Failed", "Done"]),
                    switch("focused", "Focused", false).under("Pane"),
                    choice("width", "Width", &["Wide", "Narrow"]),
                    switch("sync", "SYNC", false).under("Modes"),
                    switch("read_only", "READ-ONLY", false),
                    switch("log", "LOG", false),
                    switch("keys", "KEYS", false),
                    switch("shortcuts", "SHORTCUTS", false),
                    switch("sized", "SIZED", false),
                    number("hidden", "Maximized, hiding", (0.0, 9.0), 0.0),
                    switch("usage", "Usage", false).under("Usage"),
                    number("cpu", "CPU, in percent", (0.0, 800.0), 12.5).when("usage", &["true"]),
                    number("memory", "Memory, in MB", (0.0, 64000.0), 420.0).when("usage", &["true"]),
                    number("ports", "Ports it listens on", (0.0, 3.0), 1.0).when("usage", &["true"]),
                ],
            ))
            .story("Needs you", &[])
            .story("Needs you, focused", &[("focused", "true")])
            .story("Needs you, and what it said", &[("said_in_pane", "true")])
            .story("Asks a question", &[("kind", "Question"), ("message", "Which branch should I push?")])
            .story("Failed", &[("state", "Failed"), ("message", "Rate limit reached")])
            .story("Done", &[("state", "Done"), ("message", "Pushed 3 commits")])
            .story("Working", &[("state", "Working")])
            .story("Idle agent", &[("state", "Idle")])
            .story("Progress", &[("state", "Progress")])
            .story("No agent", &[("state", "None")])
            .story("Two modes", &[("state", "None"), ("sync", "true"), ("read_only", "true")])
            .story("Three modes", &[("state", "None"), ("sync", "true"), ("read_only", "true"), ("log", "true")])
            .story(
                "Four modes, two and +2",
                &[("state", "None"), ("sync", "true"), ("read_only", "true"), ("log", "true"), ("shortcuts", "true")],
            )
            .story(
                "Three modes, narrow",
                &[("state", "None"), ("sync", "true"), ("read_only", "true"), ("log", "true"), ("width", "Narrow")],
            )
            .story("Maximized, hiding one that needs you", &[("state", "None"), ("hidden", "3")])
            .story("Usage", &[("state", "None"), ("usage", "true")])
            .story_by("Every band", every_band),
        Component::new("Panes", "Stack", stack)
            .about(
                "Panes that share one place, as tabs within a pane: in the header, down either side, or as an \
                 accordion. A tab of a pane that needs you or failed is tinted, in front or behind, with the mark \
                 before its name. With tabs in the header the header itself takes no band, and leaves what its \
                 agent said to the tab's tooltip.",
            )
            .args(vec![
                choice("at", "Tabs", &["In the header", "Down the left", "Down the right", "As an accordion"])
                    .under("Stack"),
                choice("front", "The pane in front", &["Needs you", "Failed", "Working", "None"]),
                choice("behind", "A pane behind", &["Failed", "Needs you", "Done", "None"]),
                switch("new", "Another behind has new output", true),
                text("message", "What the agent in front said", "Allow git push origin main?"),
                number("waited", "Waited, in minutes", (0.0, 120.0), 4.0),
            ])
            .story("Header tabs, waiting in front", &[])
            .story("Header tabs, waiting behind", &[("front", "Working"), ("behind", "Needs you")])
            .story("Header tabs, and what it said", &[("said_in_pane", "true")])
            .story("Down the left", &[("at", "Down the left"), ("front", "Working"), ("behind", "Needs you")])
            .story("Down the right", &[("at", "Down the right"), ("front", "Working")])
            .story("As an accordion", &[("at", "As an accordion"), ("front", "Working")]),
        Component::new("Panes", "Split panes", split_panes)
            .about(
                "A tab's panes as its root lays them out: split side by side and one above another, with the \
                 focused pane's border, its glow, and the gaps and corners round them, as the Panes preferences \
                 in the toolbar set them. Panes without the focus fade and go gray as those say. Clicking the \
                 button under it moves the focus, to see the border move.",
            )
            .args(vec![
                choice("shape", "Panes", &["Two side by side", "Three, one split down", "Four in a grid"]).under("Tab"),
                number("focused", "The focused pane", (1.0, 4.0), 1.0),
                choice("state", "The second pane's agent", &["None", "Needs you", "Failed", "Done", "Working"]),
                switch("sync", "Input synchronized", false),
                switch("mover", "A button that moves the focus", true),
            ])
            .frame(Frame::Fill)
            .story("Two side by side", &[])
            .story("Three, one split down", &[("shape", "Three, one split down"), ("focused", "2")])
            .story("Four in a grid", &[("shape", "Four in a grid"), ("focused", "4")])
            .story("An agent needs you", &[("shape", "Three, one split down"), ("state", "Needs you")])
            .story("Focus moved by a click", &[("shape", "Four in a grid")])
            .played(click_mover)
            .story("Synchronized input", &[("shape", "Three, one split down"), ("sync", "true"), ("mover", "false")])
            .story("Gaps, corners, and a glow", &[("gaps", "16"), ("corners", "16"), ("glow", "12"), ("border", "3")])
            .story("A border that runs to another color", &[("border_gradient", "#e66100"), ("border", "4")])
            .story("Without gaps", &[("gaps", "0"), ("corners", "0")])
            .story("Faded and gray without the focus", &[("fade", "40"), ("desaturate", "80")]),
        Component::new("Panes", "Scrolling tab", scrolling_tab)
            .about(
                "A tab whose panes scroll sideways as columns, as windows do in niri. Its gutters are 12 px and \
                 keep their bar; each shows the marks of the panes out of view on its side, and a dim count of \
                 them. With edge marks off they show the next column dimmed instead.",
            )
            .args(vec![
                number("columns", "Columns", (2.0, 8.0), 5.0).under("Tab"),
                number("shown", "Scrolled to column", (1.0, 8.0), 3.0),
                choice("left", "Out of view on the left", &["Failed", "Needs you", "Done", "New output", "None"]),
                choice("right", "Out of view on the right", &["Needs you", "Failed", "Done", "New output", "None"]),
            ])
            .frame(Frame::Fill)
            .story("In the middle, marks both sides", &[])
            .story("At the start, needs you to the right", &[("shown", "1"), ("left", "None")])
            .story("Without edge marks", &[("edge_marks", "false")]),
    ]
}

/// A pane with nothing in it but its header, as the windows make one, with
/// `title` and `directory` in its header.
pub(super) fn pane(title: &str, directory: &str) -> gtk::Box {
    let host: panes::Host = Rc::new(|_, _| {});
    let content = gtk::Box::builder().height_request(24).css_classes(["view"]).build();
    let leaf = panes::new_leaf(panes::Kind::Terminal, &content, &host);
    name_pane(&leaf, title, directory);
    leaf.set_vexpand(false);
    leaf.set_hexpand(false);
    leaf.set_width_request(560);
    // What its chips do, as a terminal has them.
    acting(&leaf, "term", &["read-only", "log-output", "take-size"]);
    crate::terminal::furnish(&leaf);
    leaf
}

/// Has the header of `leaf` say it runs `title` in `directory`, as a
/// terminal's says what runs in it.
pub(super) fn name_pane(leaf: &gtk::Box, title: &str, directory: &str) {
    let host: panes::Host = Rc::new(|_, _| {});
    panes::set_title(leaf.upcast_ref(), data(title).to_string().into(), &host);
    let (program, directory) = (title.to_string(), data(directory).to_string());
    panes::set_running(
        leaf.upcast_ref(),
        Rc::new(move || Some(panes::Running { program: Some(program.clone()), directory: directory.clone() })),
    );
}

/// Shows `state` and `cue` on `leaf`, as an agent there would, as the
/// storybook's preferences show it.
fn canned(leaf: &gtk::Box, state: Option<AgentState>, cue: Option<Cue>, args: &Args) {
    crate::cue::set_canned(leaf.upcast_ref(), cue);
    if let Some(state) = &state {
        crate::cue::set_canned_since(leaf.upcast_ref(), state.since);
    }
    if cue == Some(Cue::New) {
        panes::mark_unseen(leaf.upcast_ref());
    } else {
        panes::mark_seen(leaf.upcast_ref());
    }
    marks::show_in_pane(leaf.upcast_ref(), state.as_ref(), &args.look());
}

/// The args for a pane's modes, each with the class of its chip.
const MODES: [(&str, &str); 6] = [
    ("sync", "sync-button"),
    ("read_only", "read-only-button"),
    ("log", "log-button"),
    ("keys", "takes-keys-button"),
    ("shortcuts", "keeps-keys-button"),
    ("sized", "sized-button"),
];

/// Shows on `leaf`, a terminal's pane, the chips of the modes the args
/// turn on, and while it's maximized, how many panes that hides, the most
/// urgent of them `most`.
fn show_chips(leaf: &gtk::Box, args: &Args, most: Option<Cue>) {
    for (key, class) in MODES {
        let on = args.on(key);
        match class {
            "takes-keys-button" => panes::set_takes_keys(leaf.upcast_ref(), on, None),
            "keeps-keys-button" => panes::set_keeps_keys(leaf.upcast_ref(), on, None),
            "sized-button" => crate::terminal::show_sized(leaf.upcast_ref(), on.then_some("another Insulr window")),
            class => panes::show_tool(leaf.upcast_ref(), class, on),
        }
    }
    panes::show_maximized_chip(leaf.upcast_ref(), args.count("hidden"), most);
}

/// What a pane's processes use, as the args say.
fn figures_of(args: &Args) -> crate::usage::Figures {
    let ports = (0..args.count("ports"))
        .map(|i| crate::usage::Port {
            address: format!("127.0.0.1:{}", 5173 + i).parse().expect("an address"),
            udp: false,
            // No process has it, so nothing can stop one by it.
            pid: 9_000_000 + i as i32,
            name: data("node").into(),
        })
        .collect();
    crate::usage::Figures {
        cpu: args.number("cpu"),
        mem: (args.number("memory") * 1_000_000.0) as u64,
        processes: 4,
        ports,
        tree: Vec::new(),
        host: None,
    }
}

/// The preferences that change how a pane shows its agent.
const PANE_LOOK: &[&str] = &["header_mark", "header_tint", "said_in_pane"];

/// What a pane header's args change in place, as Insulr changes its panes.
const HEADER_CHANGES: &[&str] = &[
    "message",
    "focused",
    "width",
    "sync",
    "read_only",
    "log",
    "keys",
    "shortcuts",
    "sized",
    "hidden",
    "usage",
    "cpu",
    "memory",
    "ports",
];

fn pane_header(args: &Args) -> gtk::Widget {
    let leaf = pane("claude", "~/src/insulr");
    updating(&leaf, args, &[STATE, HEADER_CHANGES, PANE_LOOK].concat(), |leaf, args| {
        let state = args.get("state");
        let cue = cue_of(state, args).filter(|cue| *cue != Cue::New);
        name_pane(leaf, if matches!(state, "Progress" | "None") { "cargo build" } else { "claude" }, "~/src/insulr");
        leaf.set_width_request(if args.get("width") == "Narrow" { 320 } else { 560 });
        set_class(leaf, "active", args.on("focused"));
        canned(leaf, agent_of(state, args, args.get("message")), cue, args);
        show_chips(leaf, args, Some(Cue::Blocked(Need::Permission)));
        let figures = figures_of(args);
        let layout = Layout { usage_processes: true, usage_ports: true, ..Layout::default() };
        let badge = args.on("usage").then(|| crate::usage::Badge::of_pane(&figures, &layout));
        panes::set_usage(leaf.upcast_ref(), badge, Some(&figures));
    });
    leaf.upcast()
}

fn every_band(args: &Args) -> gtk::Widget {
    let rows = column();
    let since = crate::queue::now() - 4 * 60;
    let cases: [(&str, Option<AgentState>, Option<Cue>, bool); 7] = [
        (
            "needs you, focused",
            Some(agent("blocked", Some("permission"), Some("Allow git push origin main?"), since)),
            Some(Cue::Blocked(Need::Permission)),
            true,
        ),
        (
            "needs you",
            Some(agent("blocked", Some("question"), Some("Which branch?"), since)),
            Some(Cue::Blocked(Need::Question)),
            false,
        ),
        ("failed", Some(agent("error", None, Some("Rate limit reached"), since)), Some(Cue::Error), false),
        ("done", Some(agent("done", None, Some("Pushed 3 commits"), since)), Some(Cue::Done), false),
        ("working", Some(agent("working", None, None, since)), Some(Cue::Working), false),
        ("idle agent", Some(agent("idle", None, None, since)), Some(Cue::Idle), false),
        ("progress", None, Some(Cue::Progress(Some(0.6), Tone::Going)), false),
    ];
    for (name, state, cue, active) in cases {
        let leaf = pane(if state.is_some() { "claude" } else { "cargo build" }, "~/src/insulr");
        if active {
            leaf.add_css_class("active");
        }
        canned(&leaf, state, cue, args);
        rows.append(&named(name, &leaf));
    }
    rows.upcast()
}

/// What a stack's args change in place, as Insulr changes its stacks.
const STACK_CHANGES: &[&str] = &["at", "front", "behind", "message", "waited"];

fn stack(args: &Args) -> gtk::Widget {
    let front = pane("claude", "~/src/insulr");
    front.set_size_request(560, 150);
    let root = panes::new_root(&front);
    let mut behind = vec![pane("codex", "~/src/insulr")];
    if args.on("new") {
        behind.push(pane("tail -f", "~/src/insulr"));
    }
    for leaf in &behind {
        panes::stack_behind(front.upcast_ref(), leaf.upcast_ref());
    }
    front.add_css_class("active");
    updating(&root, args, &[STACK_CHANGES, PANE_LOOK].concat(), move |root, args| {
        let behind_state = args.get("behind");
        canned(&behind[0], agent_of(behind_state, args, "Rate limit reached"), cue_of(behind_state, args), args);
        if let Some(new) = behind.get(1) {
            canned(new, None, Some(Cue::New), args);
        }
        let at = match args.get("at") {
            "Down the left" => StackTabs::Left,
            "Down the right" => StackTabs::Right,
            "As an accordion" => StackTabs::Accordion,
            _ => StackTabs::Top,
        };
        panes::set_stack_tabs(front.upcast_ref(), at);
        let front_state = args.get("front");
        canned(&front, agent_of(front_state, args, args.get("message")), cue_of(front_state, args), args);
        panes::show_hidden_cues(root.upcast_ref());
    });
    root.upcast()
}

/// The shape of the panes the args ask for, each pane by its place.
fn shape_of(args: &Args) -> Shape {
    let leaf = |i| Box::new(Shape::Planned(i));
    let split = |down, first, second| Shape::Split { down, share: 0.5, extent: 0, first, second };
    match args.get("shape") {
        "Three, one split down" => split(false, leaf(0), Box::new(split(true, leaf(1), leaf(2)))),
        "Four in a grid" => {
            split(false, Box::new(split(true, leaf(0), leaf(2))), Box::new(split(true, leaf(1), leaf(3))))
        }
        _ => split(false, leaf(0), leaf(1)),
    }
}

fn split_panes(args: &Args) -> gtk::Widget {
    let titles = ["zsh", "claude", "cargo watch", "tail -f"];
    let mut built: Vec<(usize, gtk::Box)> = Vec::new();
    let tree = panes::build(&shape_of(args), &mut |shape| {
        let Shape::Planned(i) = shape else { return None };
        let leaf = pane(titles[*i], "~/src/insulr");
        leaf.set_width_request(-1);
        leaf.set_hexpand(true);
        leaf.set_vexpand(true);
        if let Some(content) = leaf.last_child() {
            content.set_vexpand(true);
        }
        built.push((*i, leaf.clone()));
        Some(leaf.upcast())
    })
    .expect("a tree of panes");
    built.sort_by_key(|(i, _)| *i);
    let leaves: Vec<gtk::Box> = built.into_iter().map(|(_, leaf)| leaf).collect();
    let root = panes::new_root(&tree);
    root.set_size_request(760, 420);
    root.set_hexpand(true);
    root.set_vexpand(true);
    // The pane the button focuses the next after, which a change to the
    // args moves too.
    let at = Rc::new(Cell::new(0));
    let shown: gtk::Widget = match args.on("mover") {
        true => {
            let both = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
            both.append(&root);
            let mover = gtk::Button::builder().label(data("Focus the next pane")).halign(gtk::Align::Start).build();
            let (at, leaves) = (at.clone(), leaves.clone());
            mover.connect_clicked(move |_| {
                let next = (at.get() + 1) % leaves.len();
                at.set(next);
                panes::mark_active(leaves[next].upcast_ref());
                act(format!("Focused pane {}", next + 1));
            });
            both.append(&mover);
            both.upcast()
        }
        false => root.upcast(),
    };
    updating(&shown, args, &["focused", "state", "sync"], move |_, args| {
        if let Some(second) = leaves.get(1) {
            let state = args.get("state");
            let mut canned_args = args.clone();
            canned_args.set("kind", "Permission");
            canned_args.set("waited", "4");
            let said = "Allow git push origin main?";
            canned(second, agent_of(state, &canned_args, said), cue_of(state, &canned_args), args);
        }
        // Not held, as it may be what holds this.
        if let Some(root) = panes::root_of(leaves[0].upcast_ref()) {
            panes::set_sync(&root, args.on("sync"));
        }
        let focused = (args.count("focused").max(1) - 1).min(leaves.len() - 1);
        at.set(focused);
        panes::mark_active(leaves[focused].upcast_ref());
    });
    shown
}

fn scrolling_tab(args: &Args) -> gtk::Widget {
    let columns = args.count("columns").max(2);
    let titles = ["zsh", "claude", "cargo watch", "codex", "tail -f", "htop", "nvim", "logs"];
    let shape = Shape::Columns((0..columns).map(|i| (0.5, Shape::Planned(i))).collect());
    let mut leaves: Vec<gtk::Box> = Vec::new();
    let tree = panes::build(&shape, &mut |shape| {
        let Shape::Planned(i) = shape else { return None };
        let leaf = pane(titles[*i % titles.len()], "~/src/insulr");
        leaf.set_width_request(-1);
        leaf.set_vexpand(true);
        if let Some(content) = leaf.last_child() {
            content.set_vexpand(true);
        }
        leaves.push(leaf.clone());
        Some(leaf.upcast())
    })
    .expect("a strip of panes");
    let root = panes::new_root(&tree);
    root.set_size_request(900, 260);
    root.set_hexpand(true);
    root.set_vexpand(true);
    let strip = tree.downcast::<strip::Strip>().ok();
    updating(&root, args, &["shown", "left", "right"], move |root, args| {
        let mut canned_args = args.clone();
        canned_args.set("kind", "Permission");
        canned_args.set("waited", "4");
        // The first column holds what's out of view on the left, and the
        // last what's out of view on the right.
        for (leaf, state) in [(leaves.first(), args.get("left")), (leaves.last(), args.get("right"))] {
            if let Some(leaf) = leaf {
                let said = "Allow git push origin main?";
                canned(leaf, agent_of(state, &canned_args, said), cue_of(state, &canned_args), args);
            }
        }
        // Its gutters show the marks of those out of view.
        crate::strip::redraw_marks(root.upcast_ref());
        let shown = (args.count("shown").max(1) - 1).min(leaves.len() - 1);
        panes::mark_active(leaves[shown].upcast_ref());
        // Once it's laid out, if it isn't yet.
        if let Some(strip) = &strip {
            strip.reveal(leaves[shown].upcast_ref());
        }
    });
    root.upcast()
}

/// Clicks the button under the panes, as someone trying the story would.
fn click_mover(built: &gtk::Widget) {
    if let Some(mover) = built.last_child().and_downcast::<gtk::Button>() {
        mover.emit_clicked();
    }
}
