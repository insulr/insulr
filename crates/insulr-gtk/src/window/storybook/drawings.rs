//! Stories of what Preferences and Resource Usage draw and edit: the
//! pictures beside a layout setting's choices, the pictures and glyph of a
//! tab's arrangement, a workspace's environment, the grid of color
//! swatches, the treemap of what the panes use, and the processes of one
//! pane in detail.

use std::net::SocketAddr;

use insulr_core::api::EnvStatus;
use insulr_core::{EnvSource, EnvVar};

use super::*;
use crate::data::keep;
use crate::i18n::{Text, gettext, gettext_noop, pgettext, pgettext_noop};
use crate::settings::{
    Arrangement, BrowserTabs, Choice, HeaderBar, ImageFit, MainSide, PaneHeaders, Side, SidebarTabs, StackTabs,
    TabPlacement,
};
use crate::usage::{Figures, HostUsage, Port, Proc};

pub(super) fn components() -> Vec<Component> {
    vec![
        Component::new("Preferences", "Picture row", picture_row)
            .about(
                "A row of Preferences that shows a layout setting as small drawings of the window or its panes, \
                 the part the setting is about in the accent color: a card for each choice, or one picture of \
                 how a switch is. The pictures follow the Panes preferences in the toolbar.",
            )
            .args(vec![
                choice("picture", "Setting", PICTURES).under("Row"),
                number("chosen", "Chosen, by its place, or 0 for the default", (0.0, 6.0), 0.0).when("picture", CHOSEN),
                switch("on", "On", true).when("picture", SWITCHED),
            ])
            .docs(Docs::Grid)
            .story("Workspace list", &[])
            .story("Tabs and workspaces", &[("picture", "Tabs and workspaces")])
            .story("Tab list", &[("picture", "Tab list")])
            .story("Header bar", &[("picture", "Header bar")])
            .story("Arrangement", &[("picture", "Arrangement")])
            .story("Main pane", &[("picture", "Main pane")])
            .story("Pane headers", &[("picture", "Pane headers")])
            .story("Stack tabs", &[("picture", "Stack tabs")])
            .story("Image fit", &[("picture", "Image fit")])
            .story("Browser tabs", &[("picture", "Browser tabs")])
            .story("Edge markers", &[("picture", "Edge markers")])
            .story("Keep room for headers, off", &[("picture", "Keep room for headers"), ("on", "false")])
            .story("Another chosen", &[("picture", "Stack tabs"), ("chosen", "4")])
            .story_by("Every picture", every_picture),
        Component::new("Preferences", "Arrangement picture", arrangement_picture)
            .about(
                "A tab's panes as an arrangement lays them out, its main pane in the accent color: the picture \
                 in the cards of the arrange button's menu and of the card the arrange keys show, and the glyph \
                 that is the arrange button's icon in the header bar.",
            )
            .args(vec![
                choice("arrangement", "Arrangement", labels::<Arrangement>()).under("Tab"),
                choice("side", "Main pane on the", labels::<MainSide>()).when("arrangement", MAINS),
                number("mains", "Main panes", (1.0, 3.0), 1.0).when("arrangement", MAINS),
                number("share", "Main panes' share, in percent", (10.0, 90.0), 60.0).when("arrangement", MAINS),
                number("columns", "Columns, or 0 for as many as rows", (0.0, 6.0), 0.0).when("arrangement", &["Grid"]),
            ])
            .docs(Docs::Grid)
            .story("Scroll sideways", &[])
            .story("Main and stack", &[("arrangement", "Main and stack")])
            .story("Main and deck", &[("arrangement", "Main and deck")])
            .story("Grid", &[("arrangement", "Grid")])
            .story("Monocle", &[("arrangement", "Monocle")])
            .story("Manual", &[("arrangement", "Manual")])
            .story("Main pane on the right", &[("arrangement", "Main and stack"), ("side", "Right")])
            .story("Two main panes", &[("arrangement", "Main and stack"), ("mains", "2")])
            .story_by("Every arrangement", every_arrangement),
        Component::new("Preferences", "Environment editor", environment_editor)
            .about(
                "A workspace's variables in its settings dialog: each one's name, where its value comes from \
                 (plain text, a secret stored apart, or what a command prints), and whether new terminals get \
                 it. The Save button under it checks them as the dialog does, and tells the Actions panel.",
            )
            .args(vec![
                choice("variables", "Variables", VARIABLES).under("Workspace"),
                number("open", "Open, by its place, or 0 for none", (0.0, 4.0), 0.0),
            ])
            .story("None yet", &[])
            .story("A few", &[("variables", "A few")])
            .story("Each kind of value", &[("variables", "Each kind of value")])
            .story("A secret, open", &[("variables", "Each kind of value"), ("open", "1")])
            .story("A command, open", &[("variables", "Each kind of value"), ("open", "3")])
            .story("Some to fix", &[("variables", "Some to fix")]),
        Component::new("Preferences", "Color grid", color_grid)
            .about(
                "The swatches a workspace's or profile's color, or a profile's accent, is picked from: the \
                 accent colors, another from the color chooser, then the grid's own choices. The one chosen \
                 has a tick; another color picked shows in its swatch.",
            )
            .args(vec![
                choice("grid", "Picks", GRIDS).under("Grid"),
                choice("color", "Chosen", colors()),
                text("other", "That other color", "#e66100").when("color", &["Another color"]),
            ])
            .story("A workspace's, with none", &[])
            .story("Blue chosen", &[("color", "Blue")])
            .story("Another color chosen", &[("color", "Another color")])
            .story("A profile's color", &[("grid", "A profile's color"), ("color", "Purple")])
            .story("A profile's accent", &[("grid", "A profile's accent"), ("color", "The grid's second")]),
        Component::new("Resource usage", "Treemap", treemap)
            .about(
                "Resource Usage's map: each workspace as big as the memory its panes use, with its panes inside \
                 it, each as strong as the CPU it uses, and Insulr itself in gray. Hovering one says what it \
                 is, and double-clicking a pane goes to it.",
            )
            .args(vec![
                number("workspaces", "Workspaces", (0.0, 8.0), 3.0).under("Panes"),
                number("panes", "Panes in each", (1.0, 12.0), 3.0),
                number("cpu", "The busiest pane's CPU, in percent", (0.0, 400.0), 60.0),
                switch("huge", "One pane uses far more memory", false),
                switch("insulr", "Insulr itself", true),
            ])
            .story("A few workspaces", &[])
            .story("Many panes", &[("workspaces", "7"), ("panes", "9")])
            .story("One huge pane", &[("huge", "true")])
            .story("Busy", &[("cpu", "400")])
            .story("One pane", &[("workspaces", "1"), ("panes", "1"), ("insulr", "false")])
            .story("Nothing yet", &[("workspaces", "0"), ("insulr", "false")]),
        Component::new("Resource usage", "Process details", process_details)
            .about(
                "What shows while the pointer rests on a pane's usage figures, shown here out of its popover: \
                 each process under the one that started it, with what it uses itself and its buttons, and the \
                 ports they listen on. Its processes are made up, with ids no process can have, and its stop \
                 buttons tell the Actions panel instead.",
            )
            .args(vec![choice("case", "Its processes", CASES).under("Pane")])
            .story("A build", &[])
            .story("A server listening", &[("case", "A server listening")])
            .story("No processes of its own", &[("case", "No processes of its own")])
            .story("Inside a connection", &[("case", "Inside a connection")]),
    ]
}

/// What `T`'s choices are called, as Preferences lists them, for an arg
/// that picks one. Made once each time the storybook lists its
/// components.
pub(super) fn labels<T: Choice>() -> &'static [&'static str] {
    Box::leak(T::ALL.iter().map(|choice| choice.text().english()).collect::<Vec<_>>().into_boxed_slice())
}

/// The choice of `T` called `label`, or its default.
pub(super) fn labeled<T: Choice>(label: &str) -> T {
    T::ALL.iter().copied().find(|choice| choice.text().english() == label).unwrap_or_default()
}

/// `rows` in a list as Preferences shows its rows, as wide as its pages.
fn boxed(rows: &[gtk::Widget]) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .width_request(560)
        .css_classes(["boxed-list"])
        .build();
    for row in rows {
        list.append(row);
    }
    list
}

const PICTURES: &[&str] = &[
    "Workspace list",
    "Tabs and workspaces",
    "Tab list",
    "Header bar",
    "Arrangement",
    "Main pane",
    "Pane headers",
    "Stack tabs",
    "Image fit",
    "Browser tabs",
    "Edge markers",
    "Keep room for headers",
];
const CHOSEN: &[&str] = &[
    "Workspace list",
    "Tabs and workspaces",
    "Tab list",
    "Header bar",
    "Arrangement",
    "Main pane",
    "Pane headers",
    "Stack tabs",
    "Image fit",
    "Browser tabs",
];
const SWITCHED: &[&str] = &["Edge markers", "Keep room for headers"];

/// The `n`th of `T`'s choices, counting from 1, or its default for 0.
fn nth<T: Choice>(n: usize) -> T {
    match n {
        0 => T::default(),
        n => T::ALL[(n - 1).min(T::ALL.len() - 1)],
    }
}

/// A row picking one of `T`'s choices by its picture, as `draw` draws
/// them, with the `chosen`th picked.
fn pictured<T: Choice>(
    title: &str,
    tips: &[(T, &str)],
    chosen: usize,
    draw: impl Fn(&sketch::Pen, T) + 'static,
) -> gtk::Widget {
    let picked = |choice: T| act(format!("Chose {}", choice.label()));
    sketch::choice(&sketch::Sketches::default(), title, "", tips, nth(chosen), picked, draw).upcast()
}

/// A row with a switch, `on` or not, over a picture `draw` draws.
fn pictured_switch(title: &str, on: bool, draw: impl Fn(&sketch::Pen, bool) + 'static) -> gtk::Widget {
    let toggled = |on: bool| act(if on { "Switched on" } else { "Switched off" });
    sketch::switch(&sketch::Sketches::default(), title, "", on, toggled, draw).upcast()
}

/// The row of Preferences `picture` names, titled as it is there, drawn
/// as the args say.
fn picture_of(picture: &str, args: &Args) -> gtk::Widget {
    let (layout, chosen, on) = (args.layout(), args.count("chosen"), args.on("on"));
    match picture {
        "Tabs and workspaces" => {
            pictured(&gettext("Tabs and workspaces"), &[], chosen, move |pen, listed: SidebarTabs| {
                sketch::sidebar_tabs(pen, &layout, listed)
            })
        }
        "Tab list" => pictured(&gettext("Tab list"), &[], chosen, move |pen, placed: TabPlacement| {
            sketch::workspace_tabs(pen, &layout, placed)
        }),
        "Header bar" => pictured::<HeaderBar>(&pgettext("a setting", "Show"), &[], chosen, sketch::header_bar),
        "Arrangement" => {
            let tips: Vec<(Arrangement, String)> =
                Arrangement::ALL.iter().map(|how| (*how, crate::settings::arrangement_about(*how).get())).collect();
            let tips: Vec<(Arrangement, &str)> = tips.iter().map(|(how, tip)| (*how, tip.as_str())).collect();
            pictured(&gettext("Arrangement"), &tips, chosen, move |pen, how| sketch::arrangement(pen, &layout, how))
        }
        "Main pane" => pictured(&gettext("Main pane"), &[], chosen, move |pen, side: MainSide| {
            sketch::main_side(pen, &layout, side)
        }),
        "Pane headers" => pictured::<PaneHeaders>(&gettext("Headers"), &[], chosen, sketch::pane_headers),
        "Stack tabs" => pictured::<StackTabs>(&gettext("Stack tabs"), &[], chosen, sketch::stack_tabs),
        "Image fit" => pictured::<ImageFit>(&gettext("Image fit"), &[], chosen, sketch::image_fit),
        "Browser tabs" => pictured::<BrowserTabs>(&gettext("Tabs"), &[], chosen, sketch::browser_tabs),
        "Edge markers" => pictured_switch(&gettext("Edge markers"), on, sketch::edge_marks),
        "Keep room for headers" => pictured_switch(&gettext("Keep room for headers"), on, sketch::header_room),
        _ => pictured(&gettext("Workspace list"), &[], chosen, move |pen, side: Side| {
            sketch::workspace_list(pen, &layout, side)
        }),
    }
}

fn picture_row(args: &Args) -> gtk::Widget {
    boxed(&[picture_of(args.get("picture"), args)]).upcast()
}

fn every_picture(args: &Args) -> gtk::Widget {
    let rows: Vec<gtk::Widget> = PICTURES.iter().map(|picture| picture_of(picture, args)).collect();
    boxed(&rows).upcast()
}

const MAINS: &[&str] = &["Main and stack", "Main and deck"];

/// The arrangement the args give.
fn arranged_of(args: &Args) -> Arranged {
    Arranged {
        arrangement: labeled(args.get("arrangement")),
        side: labeled(args.get("side")),
        share: args.number("share") / 100.0,
        mains: args.count("mains").max(1),
        columns: args.count("columns"),
    }
}

/// `how` as the arrange button shows it: its glyph, in a flat button.
fn arrange_button(how: Arranged) -> gtk::Button {
    let glyph = sketch::Glyph::new();
    glyph.set(how);
    let button = gtk::Button::builder()
        .child(glyph.widget())
        .tooltip_text(gettext("Arrange this tab"))
        .halign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    button.connect_clicked(|_| act("Open the arrangements"));
    button
}

fn arrangement_picture(args: &Args) -> gtk::Widget {
    let how = arranged_of(args);
    let line = gtk::Box::builder().spacing(24).valign(gtk::Align::Start).build();
    let shown: [(gtk::Widget, &str); 3] = [
        (sketch::arranged_picture(how, 0.75), "The arrange keys' card"),
        (sketch::arranged_picture(how, 0.7), "The arrange button's menu"),
        (arrange_button(how).upcast(), "The arrange button"),
    ];
    for (widget, said) in shown {
        let each = column();
        widget.set_halign(gtk::Align::Center);
        each.append(&widget);
        each.append(&caption(said));
        line.append(&each);
    }
    line.upcast()
}

fn every_arrangement(args: &Args) -> gtk::Widget {
    let base = arranged_of(args);
    let cards = gtk::Box::builder().spacing(8).build();
    for &arrangement in Arrangement::ALL {
        let how = Arranged { arrangement, ..base };
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
        let picture = sketch::arranged_picture(how, 0.7);
        picture.set_halign(gtk::Align::Center);
        content.append(&picture);
        content.append(&gtk::Label::builder().label(arrangement.label()).css_classes(["caption"]).build());
        let card = gtk::ToggleButton::builder().child(&content).css_classes(["sketch-card"]).build();
        crate::a11y::name(&card, &arrangement.label());
        card.set_active(arrangement == base.arrangement);
        card.connect_clicked(move |_| act(format!("Arrange as {}", arrangement.label())));
        let each = column();
        each.append(&card);
        each.append(&arrange_button(how));
        cards.append(&each);
    }
    cards.upcast()
}

const VARIABLES: &[&str] = &["None", "A few", "Each kind of value", "Some to fix"];

/// A variable as insulrd tells of it.
fn variable(name: &str, source: EnvSource, default: bool, stored: bool) -> EnvStatus {
    EnvStatus { def: EnvVar { name: data(name).into(), source, default }, stored }
}

fn value(value: &str) -> EnvSource {
    EnvSource::Value { value: data(value).into() }
}

fn command(command: &str) -> EnvSource {
    EnvSource::Command { command: data(command).into() }
}

/// The variables `which` names.
fn variables(which: &str) -> Vec<EnvStatus> {
    match which {
        "A few" => vec![
            variable("EDITOR", value("nvim"), true, false),
            variable("GH_TOKEN", EnvSource::Secret, true, true),
            variable("AWS_PROFILE", value("staging"), false, false),
        ],
        "Each kind of value" => vec![
            variable("API_KEY", EnvSource::Secret, true, true),
            variable("DATABASE_URL", value("postgres://localhost/app"), true, false),
            variable("GH_TOKEN", command("gh auth token"), true, false),
            variable("RUST_LOG", value(""), false, false),
        ],
        "Some to fix" => vec![
            variable("OPENAI_API_KEY", EnvSource::Secret, true, false),
            variable("GH_TOKEN", command(""), true, false),
            variable("EDITOR", value("nvim"), true, false),
            variable("EDITOR", value("hx"), false, false),
        ],
        _ => Vec::new(),
    }
}

/// The rows under `widget` that open, in their order.
fn expanders(widget: &gtk::Widget, out: &mut Vec<adw::ExpanderRow>) {
    let mut child = widget.first_child();
    while let Some(each) = child {
        match each.downcast_ref::<adw::ExpanderRow>() {
            Some(row) => out.push(row.clone()),
            None => expanders(&each, out),
        }
        child = each.next_sibling();
    }
}

fn environment_editor(args: &Args) -> gtk::Widget {
    let editor = crate::environment::Editor::new(&variables(args.get("variables")));
    let mut rows = Vec::new();
    expanders(editor.group.upcast_ref(), &mut rows);
    if let Some(row) = args.count("open").checked_sub(1).and_then(|i| rows.get(i)) {
        row.set_expanded(true);
    }
    let save =
        gtk::Button::builder().label(gettext("Save")).halign(gtk::Align::End).css_classes(["suggested-action"]).build();
    let checked = Rc::downgrade(&editor);
    save.connect_clicked(move |_| {
        let Some(editor) = checked.upgrade() else { return };
        act(match editor.defs() {
            Ok(defs) => format!("Saved {} variables", defs.len()),
            Err(e) => format!("Not saved: {e}"),
        });
    });
    let both = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    both.append(&editor.group);
    both.append(&save);
    // As wide as the workspace's settings dialog has it.
    let shown =
        adw::Clamp::builder().child(&both).maximum_size(600).tightening_threshold(600).width_request(600).build();
    // It's kept as long as it's shown, for its buttons.
    keep(&shown, "insulr-storybook-environment", editor);
    shown.upcast()
}

const GRIDS: &[&str] = &["A workspace's color", "A profile's color", "A profile's accent"];

/// What a grid's swatch is set to by its label: none, an accent color,
/// the grid's own choices, or another.
fn colors() -> &'static [&'static str] {
    let mut labels = vec!["None"];
    labels.extend(profiles::COLORS.iter().map(|(_, label, _)| label.english()));
    labels.extend(["The grid's second", "Another color"]);
    Box::leak(labels.into_boxed_slice())
}

/// The window the storybook shows its stories in, which a grid's color
/// chooser opens over.
fn window() -> gtk::Window {
    gio::Application::default()
        .and_downcast::<gtk::Application>()
        .and_then(|app| app.windows().into_iter().find(|window| window.has_css_class("insulr-main")))
        .expect("the storybook's window")
}

/// One of a grid's own choices: its value, its tooltip, and the icon its
/// swatch shows until it's picked.
type Swatch = (&'static str, Text, Option<&'static str>);

fn color_grid(args: &Args) -> gtk::Widget {
    let (key, title, choices): (&'static str, &str, Vec<Swatch>) = match args.get("grid") {
        "A profile's color" => (
            "color",
            &gettext("Profile Color"),
            vec![("", gettext_noop("None: the desktop's own colors"), Some("computer-symbolic"))],
        ),
        "A profile's accent" => (
            "accent",
            &gettext("Accent Color"),
            vec![
                (
                    "",
                    gettext_noop("The profile's color, or the desktop's accent without one"),
                    Some("insert-link-symbolic"),
                ),
                (profiles::DESKTOP_ACCENT, gettext_noop("The desktop's accent"), Some("computer-symbolic")),
            ],
        ),
        _ => ("color", &gettext("Workspace Color"), vec![("", pgettext_noop("a color", "None"), None)]),
    };
    let color = match args.get("color") {
        "None" => String::new(),
        "The grid's second" => choices.get(1).or(choices.first()).map_or("", |(name, ..)| *name).to_string(),
        "Another color" => args.get("other").to_string(),
        label => {
            profiles::COLORS.iter().find(|(_, l, _)| l.english() == label).map_or("", |(name, ..)| *name).to_string()
        }
    };
    let grid = dialogs::ColorGrid::new(&window(), key, &color, &choices, title);
    let chosen = grid.chosen.clone();
    *grid.picked.borrow_mut() = Some(Rc::new(move || act(format!("Picked {:?}", chosen.borrow()))));
    let css = grid.css.clone();
    grid.grid.connect_destroy(move |grid| gtk::style_context_remove_provider_for_display(&grid.display(), &css));
    grid.grid.set_width_request(420);
    grid.grid.upcast()
}

/// Its workspaces' names, and its panes' titles.
const WORKSPACES: [&str; 8] = ["insulr", "api", "site", "infra", "notes", "dotfiles", "blog", "scratch"];
const PANES: [&str; 12] = [
    "zsh",
    "claude",
    "cargo watch",
    "nvim",
    "npm run dev",
    "htop",
    "tail -f",
    "codex",
    "docker compose",
    "psql",
    "python",
    "ssh devbox",
];
const TABS: [&str; 3] = ["review", "build", "logs"];

/// A tooltip's figures, as Resource Usage's map has them.
fn figures_said(cpu: f64, mem: u64, processes: usize) -> String {
    format!("{} CPU\n{}\n{}", usage::percent(cpu), glib::format_size(mem), usage::processes(processes))
}

fn treemap(args: &Args) -> gtk::Widget {
    const MB: u64 = 1_000_000;
    let busiest = args.number("cpu");
    // A pane of each to go to, kept as long as the map is shown.
    let mut leaves: Vec<gtk::Widget> = Vec::new();
    let mut items = Vec::new();
    for (w, workspace) in WORKSPACES.iter().enumerate().take(args.count("workspaces")) {
        let color = crate::treemap::color_for(workspace);
        let mut panes = Vec::new();
        for (p, title) in PANES.iter().enumerate().take(args.count("panes").max(1)) {
            let huge = args.on("huge") && w == 0 && p == 0;
            let mem = if huge { 6_000 * MB } else { 40 * MB + ((w * 7 + p * 13) % 17) as u64 * 30 * MB };
            let cpu = busiest * ((w + p) % 5) as f64 / 4.0;
            let processes = 1 + (w + p) % 4;
            let tab = TABS[p % TABS.len()];
            let leaf: gtk::Widget =
                gtk::Label::builder().name(format!("{workspace} › {tab} › {title}")).build().upcast();
            panes.push(crate::treemap::Item {
                label: title.to_string(),
                tooltip: format!("{workspace} › {tab} › {title}\n{}", figures_said(cpu, mem, processes)),
                size: mem as f64,
                heat: cpu / 100.0,
                color,
                leaf: Some(leaf.downgrade()),
                children: Vec::new(),
            });
            leaves.push(leaf);
        }
        let mem: f64 = panes.iter().map(|pane| pane.size).sum();
        let cpu: f64 = panes.iter().map(|pane| pane.heat * 100.0).sum();
        let processes = panes.len() * 2;
        items.push(crate::treemap::Item {
            label: workspace.to_string(),
            tooltip: format!("{workspace}\n{}", figures_said(cpu, mem as u64, processes)),
            size: mem,
            heat: cpu / 100.0,
            color,
            leaf: None,
            children: panes,
        });
    }
    if args.on("insulr") {
        let (name, mem, cpu) = ("Insulr, with WebKit's shared processes", 640 * MB, 3.5);
        items.push(crate::treemap::Item {
            label: name.into(),
            tooltip: format!("{name}\n{}", figures_said(cpu, mem, 9)),
            size: mem as f64,
            heat: cpu / 100.0,
            color: (0.5, 0.5, 0.5),
            leaf: None,
            children: Vec::new(),
        });
    }
    let map = crate::treemap::Map::new(|leaf| act(format!("Go to {}", leaf.widget_name())));
    map.area.set_width_request(720);
    map.set_items(items);
    let frame = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    frame.append(&map.area);
    // They're kept as long as it's shown.
    keep(&frame, "insulr-storybook-map", (map, leaves));
    frame.upcast()
}

const CASES: &[&str] = &["A build", "A server listening", "No processes of its own", "Inside a connection"];

/// Ids no process can have, being above the most Linux gives, so nothing
/// a story does can reach a real one.
const IMPOSSIBLE_PID: i32 = 9_000_000;

/// A process using `cpu` percent and `mem_mb` MB itself, with nothing
/// under it.
fn process(pid: i32, command: &str, cpu: f64, mem_mb: u64) -> Proc {
    let name = command.split(' ').next().unwrap_or_default().rsplit('/').next().unwrap_or_default().to_string();
    let mem = mem_mb * 1_000_000;
    for shown in command.split_once(' ').map_or([command, ""], |(program, args)| [program, args]) {
        data(shown);
    }
    Proc {
        pid: IMPOSSIBLE_PID + pid,
        name: data(&name).to_string(),
        command: data(command).into(),
        cpu,
        mem,
        total_cpu: cpu,
        total_mem: mem,
        processes: 1,
        ports: Vec::new(),
        children: Vec::new(),
    }
}

/// `proc` with `children` under it, adding up what they use.
fn under(mut proc: Proc, children: Vec<Proc>) -> Proc {
    proc.total_cpu += children.iter().map(|c| c.total_cpu).sum::<f64>();
    proc.total_mem += children.iter().map(|c| c.total_mem).sum::<u64>();
    proc.processes += children.iter().map(|c| c.processes).sum::<usize>();
    proc.children = children;
    proc
}

/// `proc` listening on `ports`, each a TCP one, or a UDP one with `true`.
fn listening(mut proc: Proc, ports: &[(&str, bool)]) -> Proc {
    proc.ports = ports
        .iter()
        .map(|(address, udp)| Port {
            address: address.parse::<SocketAddr>().expect("an address"),
            udp: *udp,
            pid: proc.pid,
            name: proc.name.clone(),
        })
        .collect();
    proc
}

/// What a pane's processes use, as `case` says.
fn details_case(case: &str) -> Figures {
    let shell = process(1, "/usr/bin/zsh", 0.0, 9);
    let tree = match case {
        "A server listening" => {
            let vite = process(3, "node /home/user/src/site/node_modules/.bin/vite --host 127.0.0.1", 3.1, 184);
            let vite = listening(vite, &[("127.0.0.1:5173", false), ("127.0.0.1:24678", false)]);
            let announce = listening(process(4, "node ./scripts/announce.js", 0.1, 48), &[("0.0.0.0:5353", true)]);
            vec![under(shell, vec![under(process(2, "npm run dev", 0.4, 62), vec![vite, announce])])]
        }
        "No processes of its own" | "Inside a connection" => Vec::new(),
        _ => {
            let long = "rustc --crate-name insulr_gtk --edition=2024 crates/insulr-gtk/src/main.rs \
                        --error-format=json --json=diagnostic-rendered-ansi,artifacts,future-incompat \
                        --crate-type bin --emit=dep-info,link -C embed-bitcode=no -C debuginfo=2";
            let core = "rustc --crate-name insulr_core --edition=2024 crates/insulr-core/src/lib.rs";
            let rustc = vec![process(3, long, 96.0, 1_840), process(4, core, 88.5, 620)];
            vec![under(shell, vec![under(process(2, "cargo build", 1.2, 96), rustc)])]
        }
    };
    let host = (case == "Inside a connection").then(|| {
        let usage = HostUsage {
            memory_total_mib: 16_384,
            memory_used_mib: 6_100,
            cpus: 8,
            cpu_cores: 1.4,
            disk_total_mib: 480_000,
            disk_used_mib: 212_000,
        };
        (data("devbox").to_string(), usage)
    });
    let ports: Vec<Port> = tree.iter().flat_map(every_port).collect();
    Figures {
        cpu: tree.iter().map(|p| p.total_cpu).sum::<f64>() + if host.is_some() { 12.0 } else { 0.0 },
        mem: tree.iter().map(|p| p.total_mem).sum::<u64>() + if host.is_some() { 480_000_000 } else { 0 },
        processes: tree.iter().map(|p| p.processes).sum::<usize>() + if host.is_some() { 5 } else { 0 },
        ports,
        tree,
        host,
    }
}

/// The ports `proc` and those under it listen on.
fn every_port(proc: &Proc) -> Vec<Port> {
    proc.ports.iter().cloned().chain(proc.children.iter().flat_map(every_port)).collect()
}

fn process_details(args: &Args) -> gtk::Widget {
    let panel = crate::details::panel(&details_case(args.get("case")), |pid, signal| {
        act(format!(
            "Stop {pid} with {}",
            if signal == insulr_core::signals::Signal::KILL { "SIGKILL" } else { "SIGTERM" }
        ))
    });
    let shown = gtk::Box::builder().css_classes(["card"]).halign(gtk::Align::Start).build();
    shown.append(&panel);
    // What its buttons do, as a pane has them.
    let group = gio::SimpleActionGroup::new();
    let usage = gio::SimpleAction::new("show-usage", None);
    usage.connect_activate(|_, _| act("pane.show-usage"));
    group.add_action(&usage);
    let port = gio::SimpleAction::new("open-port", Some(glib::VariantTy::INT32));
    port.connect_activate(|_, value| {
        act(format!("pane.open-port({})", value.and_then(|v| v.get::<i32>()).unwrap_or(0)))
    });
    group.add_action(&port);
    shown.insert_action_group("pane", Some(&group));
    shown.upcast()
}
