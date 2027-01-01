//! Stories of what the window's sidebar lists: a tab's row in the tab
//! sidebar or the tab bar, a workspace's row in the full or compact
//! sidebar, and the meters of the machines at its foot.

use super::cues::{COUNTS, agent, count_args, summary, summary_of, with};
use super::*;
use crate::cue::{Cue, Need, Summary, Tone};
use crate::data::keep;
use crate::i18n::gettext;

pub(super) fn components() -> Vec<Component> {
    vec![
        Component::new("Sidebar", "Tab row", tab_row)
            .about(
                "A tab in the tab sidebar, or in the tab bar: its name, the tally of its panes' states at the end \
                 of the name line, and the new output mark after the name while a pane has output out of sight. With Message on \
                 tabs, what the agent that most needs you said goes under the name. A neighbor shows how the \
                 marks line up down the list.",
            )
            .args(with(
                count_args([1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0]),
                [
                    text("title", "Name", "review").under("Tab"),
                    text("message", "What the agent said", "Allow git push origin main?"),
                    choice("said_state", "Said while it", &["Needs you", "Failed", "Done"]),
                    switch("selected", "Selected", false),
                    choice("shown_in", "Shown in", &["The tab sidebar", "The tab bar"]),
                ],
            ))
            .backdrop(Backdrop::Sidebar)
            .story("Needs you", &[("new", "0"), ("working", "0")])
            .story("Needs you, and what it said", &[("new", "0"), ("working", "0"), ("said_in_tab", "true")])
            .story(
                "Failed",
                &[
                    ("blocked", "0"),
                    ("error", "1"),
                    ("new", "0"),
                    ("working", "0"),
                    ("title", "deploy"),
                    ("message", "Rate limit reached"),
                    ("said_state", "Failed"),
                ],
            )
            .story(
                "Done and selected",
                &[
                    ("blocked", "0"),
                    ("done", "1"),
                    ("new", "0"),
                    ("working", "0"),
                    ("title", "docs"),
                    ("message", "Pushed 3 commits"),
                    ("said_state", "Done"),
                    ("selected", "true"),
                ],
            )
            .story("At work", &[("blocked", "0"), ("new", "0"), ("working", "2"), ("title", "tests"), ("message", "")])
            .story(
                "Progress",
                &[
                    ("blocked", "0"),
                    ("new", "0"),
                    ("working", "0"),
                    ("progress", "1"),
                    ("title", "cargo build"),
                    ("message", ""),
                ],
            )
            .story(
                "New output",
                &[("blocked", "0"), ("new", "2"), ("working", "0"), ("title", "tail -f"), ("message", "")],
            )
            .story(
                "Every state",
                &[("error", "1"), ("done", "2"), ("kind", "Question"), ("title", "everything"), ("message", "")],
            )
            .story(
                "A long name",
                &[("blocked", "0"), ("done", "1"), ("title", "a tab with a long name of its own"), ("message", "")],
            )
            .story("In the tab bar", &[("shown_in", "The tab bar")])
            .story_by("A list of every kind", every_tab),
        Component::new("Sidebar", "Workspace row", workspace_row)
            .about(
                "A workspace in the sidebar: its icon in its color, its name and source directory, the tally of \
                 its panes' states, and under the name what the agent that most needs you said, or its latest \
                 notification not read yet. The compact sidebar shows its initials or icon, with a mark or a count \
                 in the corner.",
            )
            .args(with(
                count_args([1.0, 1.0, 0.0, 2.0, 0.0, 0.0, 0.0]),
                [
                    text("name", "Name", "insulr").under("Workspace"),
                    text("line", "Line under the name", "Allow git push origin main?"),
                    choice(
                        "line_kind",
                        "That line is",
                        &["Said, needs you", "Said, failed", "Said, done", "Unread", "None"],
                    ),
                    choice("icon", "Icon", ICONS),
                    choice("color", "Color", COLORS),
                    switch("selected", "Selected", false),
                    number("number", "Number, while its keys are held", (0.0, 9.0), 0.0),
                    switch("usage", "Usage", false).under("Usage"),
                    number("cpu", "CPU, in percent", (0.0, 800.0), 2.5).when("usage", &["true"]),
                    number("memory", "Memory, in MB", (0.0, 64000.0), 840.0).when("usage", &["true"]),
                    choice("sidebar", "Sidebar", &["Full", "Compact"]).under("Sidebar"),
                ],
            ))
            .backdrop(Backdrop::Sidebar)
            .story("Needs you", &[])
            .story(
                "Failed",
                &[
                    ("blocked", "0"),
                    ("new", "0"),
                    ("line", "Rate limit reached"),
                    ("line_kind", "Said, failed"),
                    ("name", "api"),
                ],
            )
            .story(
                "Done",
                &[
                    ("blocked", "0"),
                    ("error", "0"),
                    ("new", "0"),
                    ("done", "2"),
                    ("line", "Pushed 3 commits"),
                    ("line_kind", "Said, done"),
                    ("name", "site"),
                ],
            )
            .story(
                "New output",
                &[("blocked", "0"), ("error", "0"), ("new", "3"), ("line_kind", "None"), ("name", "infra")],
            )
            .story(
                "Unread notification",
                &[
                    ("blocked", "0"),
                    ("error", "0"),
                    ("new", "0"),
                    ("progress", "1"),
                    ("line", "Build finished"),
                    ("line_kind", "Unread"),
                    ("name", "notes"),
                ],
            )
            .story(
                "Every state",
                &[
                    ("kind", "Sign-in or password"),
                    ("done", "1"),
                    ("working", "1"),
                    ("line_kind", "None"),
                    ("name", "busy"),
                ],
            )
            .story("Selected", &[("selected", "true")])
            .story("With an icon and a color", &[("icon", "Web"), ("color", "Purple")])
            .story("Usage shown", &[("usage", "true")])
            .story("Number held", &[("number", "3")])
            .story("Compact", &[("sidebar", "Compact")])
            .story("Compact with an icon", &[("sidebar", "Compact"), ("icon", "Server"), ("color", "Orange")])
            .story_by("A list of every kind", every_workspace)
            .story_by("A compact list of every kind", every_workspace_compact),
        Component::new("Sidebar", "Host meter", host_meter)
            .about(
                "A machine's CPU, memory, and disk at the foot of the sidebar: this computer's, and any other a \
                 profile lists. Each bar's tooltip says what its share is of. The compact sidebar has three thin \
                 bars, and the button's tooltip has the figures.",
            )
            .args(vec![
                text("name", "Name", "Host").under("Machine"),
                choice("reports", "It", &["Reports", "Hasn't reported yet", "Doesn't report"]),
                number("cpu", "CPU, in percent", (0.0, 100.0), 16.0).when("reports", &["Reports"]),
                number("memory", "Memory, in percent", (0.0, 100.0), 68.0).when("reports", &["Reports"]),
                number("disk", "Disk, in percent", (0.0, 100.0), 76.0).when("reports", &["Reports"]),
                switch("hide", "With a button to hide it", false),
                choice("sidebar", "Sidebar", &["Full", "Compact"]).under("Sidebar"),
            ])
            .backdrop(Backdrop::Sidebar)
            .story("Quiet", &[("cpu", "3"), ("memory", "22"), ("disk", "18")])
            .story("Busy", &[])
            .story("Nearly full", &[("cpu", "97"), ("memory", "94"), ("disk", "99")])
            .story(
                "Waiting for it to report",
                &[("name", "devbox"), ("reports", "Hasn't reported yet"), ("hide", "true")],
            )
            .story("Not reporting", &[("name", "devbox"), ("reports", "Doesn't report"), ("hide", "true")])
            .story("Compact", &[("sidebar", "Compact")])
            .story_by("Three machines", three_meters),
    ]
}

const ICONS: &[&str] = &["Its own", "Terminal", "Text", "Web", "Server", "Computer", "Disk", "Package"];
const COLORS: &[&str] = &["Blue", "Teal", "Green", "Yellow", "Orange", "Red", "Pink", "Purple", "Slate", "None"];

fn state_name(said_state: &str) -> &'static str {
    match said_state {
        "Failed" => "error",
        "Done" => "done",
        _ => "blocked",
    }
}

/// A tab's case: its title, its panes' states, what its agent said and in
/// which state, and whether it's selected.
struct TabCase {
    title: String,
    summary: Summary,
    said: Option<(String, String)>,
    selected: bool,
}

/// What a tab row's args change in place, as Insulr changes its tabs.
const TAB_CHANGES: &[&str] = &["title", "message", "said_state", "selected", "tab_mark", "said_in_tab"];

fn tab_row(args: &Args) -> gtk::Widget {
    let (shown, tabs) = tabs(2, args);
    updating(&shown, args, &[COUNTS, TAB_CHANGES].concat(), move |_, args| {
        let message = args.get("message");
        let case = TabCase {
            title: args.get("title").to_string(),
            summary: summary_of(args),
            said: (!message.is_empty()).then(|| (state_name(args.get("said_state")).to_string(), message.to_string())),
            selected: args.on("selected"),
        };
        let neighbor =
            TabCase { title: "zsh".into(), summary: Summary::default(), said: None, selected: !case.selected };
        tabs.show(&[neighbor, case], args);
    });
    shown
}

/// An every-kind tab: its title, how many panes are in each state, what its
/// agent said and while in which state, and whether it's selected.
type TabCanned = (&'static str, &'static [(Cue, usize)], Option<(&'static str, &'static str)>, bool);

fn every_tab(args: &Args) -> gtk::Widget {
    let cases: [TabCanned; 9] = [
        ("review", &[(Cue::Blocked(Need::Permission), 1)], Some(("blocked", "Allow git push origin main?")), false),
        ("deploy", &[(Cue::Error, 1)], Some(("error", "Rate limit reached")), false),
        ("docs", &[(Cue::Done, 1)], Some(("done", "Pushed 3 commits")), true),
        ("tests", &[(Cue::Working, 2)], None, false),
        ("cargo build", &[(Cue::Progress(Some(0.6), Tone::Going), 1)], None, false),
        ("tail -f", &[(Cue::New, 2)], None, false),
        ("zsh", &[(Cue::Idle, 1)], None, false),
        (
            "everything",
            &[(Cue::Blocked(Need::Question), 1), (Cue::Done, 2), (Cue::New, 1), (Cue::Working, 1), (Cue::Error, 1)],
            None,
            false,
        ),
        ("a tab with a long name of its own", &[(Cue::Done, 1), (Cue::New, 1), (Cue::Working, 1)], None, false),
    ];
    let cases: Vec<TabCase> = cases
        .into_iter()
        .map(|(title, counts, said, selected)| TabCase {
            title: title.into(),
            summary: summary(counts),
            said: said.map(|(state, said)| (state.to_string(), said.to_string())),
            selected,
        })
        .collect();
    let (shown, tabs) = tabs(cases.len(), args);
    tabs.show(&cases, args);
    shown
}

/// The tabs `tabs` makes, to show cases on.
struct Tabs {
    view: adw::TabView,
    bar: Option<adw::TabBar>,
    /// What each tab's indicator in the tab bar shows.
    indicators: Rc<RefCell<Vec<(Summary, marks::TabSaid)>>>,
}

impl Tabs {
    /// Shows `cases` on the tabs, one on each, as the args say.
    fn show(&self, cases: &[TabCase], args: &Args) {
        let look = args.look();
        let mut indicators = Vec::new();
        for (i, case) in cases.iter().enumerate() {
            let page = self.view.nth_page(i as i32);
            crate::tabtitle::set(&page, data(&case.title).to_string().into());
            let new = case.summary.count(crate::cue::Kind::New);
            page.set_needs_attention(new > 0);
            let summary = if look.tab { case.summary.clone() } else { marks::without_agents(&case.summary) };
            let said = case
                .said
                .as_ref()
                .filter(|_| look.said_in_tab)
                .map(|(state, said)| marks::TabSaid {
                    said: data(said).to_string(),
                    described: crate::agents::describe(&agent(state, None, Some(said), 0)),
                    state: state.clone(),
                })
                .unwrap_or_default();
            page.set_loading(summary.count(crate::cue::Kind::Working) > 0);
            marks::show_tab_summary(&page, &summary, said.clone());
            indicators.push((summary, said));
        }
        if let Some(i) = cases.iter().position(|case| case.selected) {
            self.view.set_selected_page(&self.view.nth_page(i as i32));
        }
        *self.indicators.borrow_mut() = indicators;
        if let Some(bar) = self.bar.as_ref().filter(|bar| bar.is_realized()) {
            show_indicators(&self.view, &self.indicators.borrow(), bar);
        }
    }
}

/// Shows `indicators` on the tabs of `view` in the tab bar `bar`.
fn show_indicators(view: &adw::TabView, indicators: &[(Summary, marks::TabSaid)], bar: &adw::TabBar) {
    for (i, (summary, said)) in indicators.iter().enumerate() {
        marks::show_indicator(&view.nth_page(i as i32), summary, said, false, bar.upcast_ref());
    }
}

/// `n` tabs, with nothing shown on them yet, in the tab sidebar or the tab
/// bar as the args say.
fn tabs(n: usize, args: &Args) -> (gtk::Widget, Tabs) {
    let view = adw::TabView::new();
    let list = crate::tablist::TabList::new(&view);
    let bar = args.get("shown_in") == "The tab bar";
    if !bar {
        list.bind();
    }
    for _ in 0..n {
        view.append(&panes::new_root(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
    }
    let indicators: Rc<RefCell<Vec<(Summary, marks::TabSaid)>>> = Rc::default();
    let mut tab_bar = None;
    let shown: gtk::Widget = if bar {
        let bar = adw::TabBar::builder().view(&view).autohide(false).width_request(900).build();
        let holder = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        holder.append(&bar);
        holder.append(&view);
        // Its indicators are drawn in the colors of the window, so once
        // it's in one.
        let (view, indicators) = (view.clone(), indicators.clone());
        bar.connect_realize(move |bar| show_indicators(&view, &indicators.borrow(), bar));
        tab_bar = Some(bar);
        holder.upcast()
    } else {
        if let Some(viewport) = list.list.parent().and_downcast::<gtk::Viewport>() {
            viewport.set_child(gtk::Widget::NONE);
        }
        list.list.set_hexpand(true);
        let side = gtk::Box::builder().css_classes(["tab-sidebar"]).width_request(260).build();
        side.append(&list.list);
        side.upcast()
    };
    // They're kept as long as they're shown.
    keep(&shown, "insulr-storybook-tabs", (view.clone(), list));
    (shown, Tabs { view, bar: tab_bar, indicators })
}

/// A workspace's case: its panes' states, the line under its name with
/// its class, and how it looks.
struct RowCase {
    summary: Summary,
    line: Option<(String, Option<&'static str>)>,
    selected: bool,
    look: WorkspaceLook,
    usage: Option<String>,
    number: usize,
}

fn color_of(args: &Args) -> String {
    match args.get("color") {
        "None" => String::new(),
        color => color.to_lowercase(),
    }
}

fn icon_of(args: &Args) -> String {
    let label = args.get("icon");
    crate::profiles::WORKSPACE_ICONS
        .iter()
        .find(|(_, l)| l.english() == label)
        .map(|(icon, _)| icon.to_string())
        .unwrap_or_default()
}

/// What a workspace row's args change in place, as Insulr changes its rows.
const ROW_CHANGES: &[&str] = &[
    "line",
    "line_kind",
    "icon",
    "color",
    "selected",
    "number",
    "usage",
    "cpu",
    "memory",
    "workspace_mark",
    "said_under_workspace",
];

fn workspace_row(args: &Args) -> gtk::Widget {
    let (shown, rows) = workspaces(&[args.get("name"), "notes"], args);
    updating(&shown, args, &[COUNTS, ROW_CHANGES].concat(), move |_, args| {
        let line = match args.get("line_kind") {
            "Said, needs you" => Some(Some("said-blocked")),
            "Said, failed" => Some(Some("said-error")),
            "Said, done" => Some(None),
            "Unread" => Some(Some("workspace-unread")),
            _ => None,
        };
        let layout = Layout::default();
        let case = RowCase {
            summary: summary_of(args),
            line: line.map(|class| (args.get("line").to_string(), class)),
            selected: args.on("selected"),
            look: WorkspaceLook { color: color_of(args), icon: icon_of(args) },
            usage: args
                .on("usage")
                .then(|| crate::usage::short(args.number("cpu"), (args.number("memory") * 1_000_000.0) as u64, &layout))
                .flatten(),
            number: args.count("number"),
        };
        let neighbor = RowCase {
            summary: Summary::default(),
            line: None,
            selected: !case.selected,
            look: WorkspaceLook { color: "green".into(), icon: String::new() },
            usage: None,
            number: if case.number > 0 { case.number + 1 } else { 0 },
        };
        rows.show(&[case, neighbor], args);
    });
    shown
}

/// An every-kind workspace: its name, how many panes are in each state, and
/// the line under its name with its class.
type RowCanned = (&'static str, &'static [(Cue, usize)], Option<(&'static str, Option<&'static str>)>);

/// Every kind of workspace, by name.
fn every_workspace_case() -> Vec<(&'static str, RowCase)> {
    let cases: [RowCanned; 7] = [
        (
            "insulr",
            &[(Cue::Blocked(Need::Permission), 1), (Cue::Working, 1)],
            Some(("Allow git push origin main?", Some("said-blocked"))),
        ),
        ("api", &[(Cue::Error, 1)], Some(("Rate limit reached", Some("said-error")))),
        ("site", &[(Cue::Done, 2)], Some(("Pushed 3 commits", None))),
        ("infra", &[(Cue::New, 3)], None),
        ("notes", &[(Cue::Progress(Some(0.3), Tone::Going), 1)], Some(("Build finished", Some("workspace-unread")))),
        ("quiet", &[(Cue::Idle, 1)], None),
        (
            "busy",
            &[(Cue::Blocked(Need::Auth), 1), (Cue::Error, 1), (Cue::Done, 1), (Cue::New, 2), (Cue::Working, 1)],
            None,
        ),
    ];
    let colors = ["blue", "green", "orange", "purple", "red", "teal", "pink"];
    cases
        .into_iter()
        .enumerate()
        .map(|(i, (name, counts, line))| {
            let case = RowCase {
                summary: summary(counts),
                line: line.map(|(text, class)| (text.to_string(), class)),
                selected: i == 2,
                look: WorkspaceLook { color: colors[i % colors.len()].into(), icon: String::new() },
                usage: None,
                number: 0,
            };
            (name, case)
        })
        .collect()
}

fn every_workspace(args: &Args) -> gtk::Widget {
    let mut args = args.clone();
    args.set("sidebar", "Full");
    every_kind(&args)
}

fn every_workspace_compact(args: &Args) -> gtk::Widget {
    let mut args = args.clone();
    args.set("sidebar", "Compact");
    every_kind(&args)
}

fn every_kind(args: &Args) -> gtk::Widget {
    let (names, cases): (Vec<&str>, Vec<RowCase>) = every_workspace_case().into_iter().unzip();
    let (shown, rows) = workspaces(&names, args);
    rows.show(&cases, args);
    shown
}

/// The rows `workspaces` makes, to show cases on.
struct Rows {
    list: gtk::ListBox,
    rows: Vec<WorkspaceRow>,
    compact: bool,
}

impl Rows {
    /// Shows `cases` on the rows, one on each, as the args say.
    fn show(&self, cases: &[RowCase], args: &Args) {
        let look = args.look();
        for (row, case) in self.rows.iter().zip(cases) {
            App::show_look(row, &case.look);
            row.usage.set_label(case.usage.as_deref().unwrap_or_default());
            row.usage.set_visible(case.usage.is_some());
            for number in [&row.number, &row.compact_number] {
                number.set_label(&case.number.to_string());
                number.set_visible(case.number > 0);
            }
            let summary = if look.workspace_mark { case.summary.clone() } else { marks::without_agents(&case.summary) };
            let line = case
                .line
                .as_ref()
                .filter(|(_, class)| look.said_under_workspace || *class == Some("workspace-unread"))
                .map(|(text, class)| marks::RowLine {
                    text: data(text).to_string(),
                    full: text.clone(),
                    class: *class,
                });
            marks::show_row_cues(&row.cues, &summary, Some(line));
            if case.selected {
                self.list.select_row(Some(if self.compact { &row.compact } else { &row.row }));
            }
        }
    }
}

/// Rows for the workspaces `names`, with nothing shown on them yet, in the
/// full or compact sidebar as the args say.
fn workspaces(names: &[&str], args: &Args) -> (gtk::Widget, Rows) {
    let compact = args.get("sidebar") == "Compact";
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let mut rows = Vec::new();
    for name in names {
        let row = new_workspace_row(data(name));
        row.detail.set_label(data(&format!("~/src/{name}")));
        data(&initials(name));
        list.append(if compact { &row.compact } else { &row.row });
        rows.push(row);
    }
    let side = gtk::Box::builder().width_request(if compact { 72 } else { 280 }).build();
    side.add_css_class("sidebar-pane");
    if compact {
        side.add_css_class("compact-sidebar");
    }
    side.append(&list);
    (side.upcast(), Rows { list, rows, compact })
}

/// What a machine reports, as the args say.
fn host_of(args: &Args) -> hosts::Shown {
    let (total_mib, cpus) = (32_768u64, 16u32);
    let usage = (args.get("reports") == "Reports").then(|| crate::usage::HostUsage {
        memory_total_mib: total_mib,
        memory_used_mib: (total_mib as f64 * args.number("memory") / 100.0) as u64,
        cpus,
        cpu_cores: (cpus as f64 * args.number("cpu") / 100.0) as f32,
        disk_total_mib: 959_000,
        disk_used_mib: (959_000.0 * args.number("disk") / 100.0) as u64,
    });
    let problem = (args.get("reports") == "Doesn't report")
        .then(|| data("ssh: connect to host devbox port 22: No route to host").to_string());
    hosts::Shown { name: data(args.get("name")).to_string(), usage, problem }
}

fn host_meter(args: &Args) -> gtk::Widget {
    let host = host_of(args);
    let compact = args.get("sidebar") == "Compact";
    let shown = match compact {
        true => {
            let meter = CompactMeter::new();
            meter.show(&host);
            let face = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
            face.append(&gtk::Label::builder().label(args.get("name")).css_classes(["caption", "dim-label"]).build());
            face.append(&meter.root);
            face
        }
        false => {
            let hide: Option<Box<dyn Fn()>> =
                args.on("hide").then(|| Box::new(|| act("Hide from the sidebar")) as Box<dyn Fn()>);
            let meter = HostMeter::new(args.get("name"), hide);
            meter.show(&host);
            meter.root
        }
    };
    meters(&shown, &described(&host), compact)
}

/// `shown` in the button the sidebar holds meters in.
fn meters(shown: &impl IsA<gtk::Widget>, tooltip: &str, compact: bool) -> gtk::Widget {
    let button = gtk::Button::builder()
        .child(shown)
        .tooltip_text(if compact { tooltip.into() } else { gettext("Resource usage across all workspaces") })
        .css_classes(["flat", "meters-button"])
        .build();
    button.connect_clicked(|_| act("Open Resource Usage"));
    let side = gtk::Box::builder().width_request(if compact { 72 } else { 280 }).css_classes(["sidebar-pane"]).build();
    if compact {
        side.add_css_class("compact-sidebar");
    }
    button.set_hexpand(true);
    side.append(&button);
    side.upcast()
}

fn three_meters(args: &Args) -> gtk::Widget {
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    let machines = [
        ("Host", "Reports", "16", "68", "76"),
        ("devbox", "Reports", "82", "45", "91"),
        ("pi", "Hasn't reported yet", "0", "0", "0"),
    ];
    for (i, (name, reports, cpu, memory, disk)) in machines.into_iter().enumerate() {
        let mut args = args.clone();
        for (key, value) in [("name", name), ("reports", reports), ("cpu", cpu), ("memory", memory), ("disk", disk)] {
            args.set(key, value);
        }
        let hide: Option<Box<dyn Fn()>> = (i > 0).then(|| Box::new(|| act("Hide from the sidebar")) as Box<dyn Fn()>);
        let meter = HostMeter::new(name, hide);
        meter.show(&host_of(&args));
        all.append(&meter.root);
    }
    meters(&all, "", false)
}
