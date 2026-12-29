//! The storybook: Insulr's widgets one at a time, outside its windows, as
//! Storybook shows a web app's components. `insulr-app --storybook` opens it.
//! Nothing in Insulr leads to it, and it never starts insulrd.
//!
//! A component is a widget Insulr builds, such as a pane's header or a
//! tab's row, and its args are what it's built from: an agent's state, a
//! title, how many panes wait. Its stories are the states worth seeing
//! again, each a few of those args set. A story builds the widget with the
//! code the windows use, styled by style.css, from canned args, so it can't
//! drift from what Insulr shows, and a state that takes an agent, a failing
//! command or a minute's wait to reach in Insulr is a click away.
//!
//! The list down the left has the components by section. Each opens on a
//! page of all its stories at once, and lists them under it. The stage
//! shows the one picked, and the panel on the right sets its args, lists
//! what the widget did (Actions) and what GTK said while it showed (Log).
//! The toolbar sets what every story is shown with, the globals: light or
//! dark, animations, the backdrop, the width and zoom, outlines round each
//! widget, and the preferences that change how the widgets look. A change
//! to style.css in the checkout shows at once.
//!
//! The stories are tests too (see `check`): `--check` builds each in turn
//! and fails one that panics or makes GTK warn, `--shots DIR` saves each as
//! a PNG, `--compare DIR` fails those that no longer match the PNGs
//! there, and `--translated` those that show a text no one could translate.
//!
//! `--storybook ID` opens a component's page by its id, as `tab-row`, or one
//! of its stories, as `tab-row/needs-you`; `--list` prints the ids. `--dark`
//! shows it dark, `--set KEY=VALUE` sets an arg or a global, again for
//! more, and `--shot FILE` writes the stage to FILE as a PNG once it's
//! drawn, then quits, or with `--whole` too the whole window.
//!
//! To add a component, give one of the files below a `Component`: a
//! function from `Args` to the widget, the args with what they start at,
//! and a story for each state worth keeping. A story can also render
//! itself, to show several together, as a list of every kind of row.
//!
//! A widget that Insulr changes where it is, as a mark that animates from
//! one state to the next, shows its args with `updating`: a change to one
//! of them then changes it the same way here, where any other change
//! builds it again, and `--check` checks that a widget so changed looks as
//! one built afresh.

use std::collections::HashMap;
use std::path::PathBuf;

use super::*;

use crate::data::Key;
use translated::data;

mod check;
mod cues;
mod drawings;
mod headers;
mod lists;
mod named;
mod overlays;
mod rows;
mod terms;
mod translated;
mod ui;
mod zoom;

/// What puts what a story did in the Actions panel.
type Teller = Rc<dyn Fn(String)>;

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    /// What's told what a story did: the Actions panel, once it's open.
    static TOLD: RefCell<Option<Teller>> = const { RefCell::new(None) };
    /// What the storybook exits with, which `--check` sets.
    static EXIT: Cell<u8> = const { Cell::new(0) };
}

/// Whether this is the storybook, not Insulr: nothing in it is for insulrd
/// to hear of.
pub fn running() -> bool {
    RUNNING.get()
}

/// Has this thread be the storybook's, for a test that makes panes.
#[cfg(test)]
pub fn pretend() {
    RUNNING.set(true);
}

/// Tells the Actions panel that the story shown did `what`, as a button
/// does when it's clicked: what Storybook calls an action.
fn act(what: impl Into<String>) {
    let what = what.into();
    match TOLD.with_borrow(|told| told.clone()) {
        Some(tell) => tell(what),
        None => println!("storybook: {what}"),
    }
}

/// Gives `widget` the actions `names` under `prefix`, as the windows give
/// their panes and rows, each telling the Actions panel when it's used. A
/// name with `(s)` after it takes a string.
fn acting(widget: &impl IsA<gtk::Widget>, prefix: &'static str, names: &[&'static str]) {
    let group = gio::SimpleActionGroup::new();
    for name in names {
        let (name, takes) = match name.strip_suffix("(s)") {
            Some(name) => (name, Some(glib::VariantTy::STRING)),
            None => (*name, None),
        };
        let action = gio::SimpleAction::new(name, takes);
        action.connect_activate(move |_, value| match value.and_then(|v| v.str()) {
            Some(value) => act(format!("{prefix}.{name}('{value}')")),
            None => act(format!("{prefix}.{name}")),
        });
        group.add_action(&action);
    }
    widget.insert_action_group(prefix, Some(&group));
}

/// What an arg can be, and so the control that sets it.
#[derive(Clone, Copy)]
enum Kind {
    Choice(&'static [&'static str]),
    Switch,
    Number(f64, f64),
    Text,
    /// A color as `#rrggbb`, or nothing for the one the theme has.
    Color,
}

/// One of a component's inputs, or one of the storybook's: a key, what it's
/// called, what it can be and what it starts at. Its control shows under
/// its group's heading, and only while `when` holds, as a choice that
/// matters only in one state.
#[derive(Clone)]
struct Arg {
    key: &'static str,
    title: &'static str,
    kind: Kind,
    start: String,
    group: &'static str,
    when: Option<(&'static str, &'static [&'static str])>,
}

fn arg(key: &'static str, title: &'static str, kind: Kind, start: String) -> Arg {
    Arg { key, title, kind, start, group: "", when: None }
}

/// An arg that's one of `choices`, starting at the first.
fn choice(key: &'static str, title: &'static str, choices: &'static [&'static str]) -> Arg {
    arg(key, title, Kind::Choice(choices), choices[0].to_string())
}

fn switch(key: &'static str, title: &'static str, on: bool) -> Arg {
    arg(key, title, Kind::Switch, on.to_string())
}

fn number(key: &'static str, title: &'static str, (min, max): (f64, f64), start: f64) -> Arg {
    arg(key, title, Kind::Number(min, max), start.to_string())
}

fn text(key: &'static str, title: &'static str, start: &str) -> Arg {
    arg(key, title, Kind::Text, start.to_string())
}

fn color(key: &'static str, title: &'static str) -> Arg {
    arg(key, title, Kind::Color, String::new())
}

impl Arg {
    /// It under the heading `group`, with those after it until one says
    /// otherwise (see `grouped`).
    fn under(mut self, group: &'static str) -> Arg {
        self.group = group;
        self
    }

    /// It shown only while the arg `key` is one of `values`.
    fn when(mut self, key: &'static str, values: &'static [&'static str]) -> Arg {
        self.when = Some((key, values));
        self
    }

    /// Whether it matters while the args are `args`.
    fn shown(&self, args: &Args) -> bool {
        self.when.is_none_or(|(key, values)| values.contains(&args.get(key)))
    }
}

/// `args` with each under the heading of the last one before it that
/// named one.
fn grouped(args: Vec<Arg>) -> Vec<Arg> {
    let mut group = "";
    args.into_iter()
        .map(|mut arg| {
            if arg.group.is_empty() {
                arg.group = group;
            }
            group = arg.group;
            arg
        })
        .collect()
}

/// What the args are set to, by key.
#[derive(Clone, Default, PartialEq)]
struct Args(HashMap<String, String>);

impl Args {
    fn of(args: &[Arg]) -> Args {
        Args(args.iter().map(|a| (a.key.to_string(), a.start.clone())).collect())
    }

    fn get(&self, key: &str) -> &str {
        self.0.get(key).map(String::as_str).unwrap_or_default()
    }

    fn on(&self, key: &str) -> bool {
        self.get(key) == "true"
    }

    fn number(&self, key: &str) -> f64 {
        self.get(key).parse().unwrap_or(0.0)
    }

    fn count(&self, key: &str) -> usize {
        self.number(key).max(0.0) as usize
    }

    fn set(&mut self, key: &str, value: &str) {
        self.0.insert(key.to_string(), value.to_string());
    }

    /// These, and those of `under` they don't set.
    fn over(mut self, under: &Args) -> Args {
        for (key, value) in &under.0 {
            self.0.entry(key.clone()).or_insert_with(|| value.clone());
        }
        self
    }

    /// The keys these and `other` set otherwise.
    fn differing(&self, other: &Args) -> Vec<String> {
        let mut keys: Vec<String> =
            self.0.keys().chain(other.0.keys()).filter(|key| self.get(key) != other.get(key)).cloned().collect();
        keys.sort();
        keys.dedup();
        keys
    }

    /// The layout the storybook's preferences give the window.
    fn layout(&self) -> Layout {
        let count = |key: &str| self.count(key) as u32;
        Layout {
            border: count("border"),
            border_gradient: self.get("border_gradient").to_string(),
            glow: count("glow"),
            gaps: count("gaps"),
            corners: count("corners"),
            border_motion: match self.get("border_motion") {
                "Fades" => crate::settings::BorderMotion::Fades,
                "Moves at once" => crate::settings::BorderMotion::Jumps,
                _ => crate::settings::BorderMotion::Glides,
            },
            fade: count("fade"),
            desaturate: count("desaturate"),
            dim: count("dim"),
            terminal_padding: count("terminal_padding"),
            edge_marks: self.on("edge_marks"),
            ..Layout::default()
        }
    }

    /// What the storybook's preferences say to show of agents.
    fn look(&self) -> crate::settings::AgentSettings {
        crate::settings::AgentSettings {
            pane_header: self.on("header_mark"),
            tab: self.on("tab_mark"),
            workspace_mark: self.on("workspace_mark"),
            header_tint: self.on("header_tint"),
            said_in_pane: self.on("said_in_pane"),
            said_in_tab: self.on("said_in_tab"),
            said_under_workspace: self.on("said_under_workspace"),
            blocked_color: self.get("blocked_color").to_string(),
            error_color: self.get("error_color").to_string(),
            done_color: self.get("done_color").to_string(),
            ..crate::settings::AgentSettings::default()
        }
    }
}

/// Where a story sits on the stage, as Storybook's `layout` has it: in the
/// middle, as a mark is best seen, in the corner with room round it, as a
/// row is, or filling the stage, as a whole sidebar does.
#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Centered,
    Padded,
    Fill,
}

/// What a story is shown on: the part of a window Insulr shows it in.
#[derive(Clone, Copy, PartialEq)]
enum Backdrop {
    Window,
    Sidebar,
    Terminal,
}

/// How a component's page lays out its stories: side by side as far as
/// they fit, for small ones, or one under another.
#[derive(Clone, Copy, PartialEq)]
enum Docs {
    Grid,
    Column,
}

type Render = fn(&Args) -> gtk::Widget;
/// What's done to a story once it's drawn, to bring it to a state its
/// args can't, as typing in it or opening its menu: Storybook's `play`.
type Play = fn(&gtk::Widget);

/// What changes a story's widget to other args where it is, as Insulr's
/// windows change theirs as what they show changes, in place of building
/// it again: the args it does that for, and how.
struct Update {
    keys: Vec<&'static str>,
    to: Changer,
}

/// What changes a story's widget, given it, to args.
type Changer = Box<dyn Fn(&gtk::Widget, &Args)>;

impl Update {
    /// Whether it changes a widget to args that differ in `changed` from
    /// those it shows, leaving aside those the stage shows by itself.
    fn covers(&self, changed: &[&str]) -> bool {
        changed.iter().all(|key| self.keys.contains(key) || ui::SHOWING.contains(key))
    }
}

/// On a story's widget: its `Update`.
const UPDATE: Key<Rc<Update>> = Key::new("insulr-storybook-update");

/// Shows `args` on `widget` with `to`, and has `to` change it again where
/// it is while only the args `keys` change: any other change builds it
/// again. `to` is given the widget, so that it needn't hold it, which
/// would keep it.
fn updating<W: IsA<gtk::Widget>>(widget: &W, args: &Args, keys: &[&'static str], to: impl Fn(&W, &Args) + 'static) {
    to(widget, args);
    let to = move |widget: &gtk::Widget, args: &Args| {
        if let Some(widget) = widget.downcast_ref::<W>() {
            to(widget, args);
        }
    };
    let update = Rc::new(Update { keys: keys.to_vec(), to: Box::new(to) });
    UPDATE.set(widget, update);
}

/// The `Update` of a story's widget, if it has one.
fn update_of(widget: &gtk::Widget) -> Option<Rc<Update>> {
    UPDATE.get(widget)
}

/// A state of a component worth keeping: its name, and the args it sets.
struct Story {
    name: &'static str,
    args: &'static [(&'static str, &'static str)],
    /// What it's built by, when that isn't its component's own `render`.
    render: Option<Render>,
    play: Option<Play>,
}

/// A widget Insulr builds, and its stories (see the module's comment).
struct Component {
    section: &'static str,
    title: &'static str,
    /// What it is, and where Insulr shows it.
    about: &'static str,
    args: Vec<Arg>,
    frame: Frame,
    backdrop: Backdrop,
    docs: Docs,
    render: Render,
    stories: Vec<Story>,
}

impl Component {
    fn new(section: &'static str, title: &'static str, render: Render) -> Component {
        Component {
            section,
            title,
            about: "",
            args: Vec::new(),
            frame: Frame::Padded,
            backdrop: Backdrop::Window,
            docs: Docs::Column,
            render,
            stories: Vec::new(),
        }
    }

    fn about(mut self, about: &'static str) -> Component {
        self.about = about;
        self
    }

    fn args(mut self, args: Vec<Arg>) -> Component {
        self.args = grouped(args);
        self
    }

    fn frame(mut self, frame: Frame) -> Component {
        self.frame = frame;
        self
    }

    fn backdrop(mut self, backdrop: Backdrop) -> Component {
        self.backdrop = backdrop;
        self
    }

    fn docs(mut self, docs: Docs) -> Component {
        self.docs = docs;
        self
    }

    /// With a story `name` that sets `args`.
    fn story(mut self, name: &'static str, args: &'static [(&'static str, &'static str)]) -> Component {
        self.stories.push(Story { name, args, render: None, play: None });
        self
    }

    /// With a story `name` that `render` builds.
    fn story_by(mut self, name: &'static str, render: Render) -> Component {
        self.stories.push(Story { name, args: &[], render: Some(render), play: None });
        self
    }

    /// With `play` done to the last story once it's drawn.
    fn played(mut self, play: Play) -> Component {
        if let Some(story) = self.stories.last_mut() {
            story.play = Some(play);
        }
        self
    }

    fn id(&self) -> String {
        slug(self.title)
    }

    fn story_id(&self, i: usize) -> String {
        format!("{}/{}", self.id(), slug(self.stories[i].name))
    }

    /// The args of story `i`, as it starts.
    fn story_args(&self, i: usize) -> Args {
        let mut args = Args::of(&self.args);
        for (key, value) in self.stories[i].args {
            args.set(key, value);
        }
        args
    }

    /// Story `i` built with `args` over the storybook's `globals`.
    fn build(&self, i: usize, args: &Args, globals: &Args) -> gtk::Widget {
        let render = self.stories[i].render.unwrap_or(self.render);
        render(&args.clone().over(globals))
    }
}

/// A title as an id: in lower case, words joined by hyphens, and nothing
/// but letters, digits and those.
fn slug(title: &str) -> String {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Every component, by section, in the order the list shows them.
fn components() -> Vec<Component> {
    [
        cues::components(),
        rows::components(),
        headers::components(),
        lists::components(),
        overlays::components(),
        terms::components(),
        drawings::components(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// What every story is shown with: the toolbar's, then the preferences
/// the widgets read, which its Preferences menu sets.
fn globals() -> Vec<Arg> {
    let start = Layout::default();
    grouped(vec![
        switch("dark", "Dark", false).under(TOOLBAR),
        switch("animations", "Animations", true),
        choice("backdrop", "Backdrop", &["The story's", "Window", "Sidebar", "Terminal"]),
        number("width", "Width, 0 for its own", (0.0, 4000.0), 0.0),
        number("zoom", "Zoom, in percent", (100.0, 800.0), 100.0),
        switch("outline", "Outlines", false),
        switch("measure", "Measure", false),
        number("border", "Focus border, in pixels", (0.0, 8.0), f64::from(start.border)).under("Panes"),
        text("border_gradient", "Border runs to, a color", &start.border_gradient),
        number("glow", "Glow, in pixels", (0.0, 32.0), f64::from(start.glow)),
        number("gaps", "Gaps, in pixels", (0.0, 48.0), f64::from(start.gaps)),
        number("corners", "Corners, in pixels", (0.0, 32.0), f64::from(start.corners)),
        choice("border_motion", "The border", &["Glides", "Fades", "Moves at once"]),
        number("fade", "Fade those without the focus, in percent", (0.0, 80.0), f64::from(start.fade)),
        number("desaturate", "Gray those without the focus, in percent", (0.0, 100.0), f64::from(start.desaturate)),
        number("dim", "Dim terminals without the focus, in percent", (0.0, 90.0), f64::from(start.dim)),
        number("terminal_padding", "Terminals' padding, in pixels", (0.0, 32.0), f64::from(start.terminal_padding)),
        switch("edge_marks", "Marks at a scrolling tab's edges", start.edge_marks),
        switch("header_mark", "Mark in a pane's header", true).under("Agents"),
        switch("header_tint", "Band across a pane's header", true),
        switch("said_in_pane", "Message in a pane's header", false),
        switch("tab_mark", "Marks on tabs", true),
        switch("said_in_tab", "Message on tabs", false),
        switch("workspace_mark", "Marks in the workspace list", true),
        switch("said_under_workspace", "Message under a workspace's name", true),
        color("blocked_color", "Needs you").under("State colors"),
        color("error_color", "Failed"),
        color("done_color", "Done"),
        choice("bell", "Beside the bell", &["Marks", "Count", "Hidden"]).under("Header bar"),
    ])
}

/// The group of the globals the toolbar sets itself.
const TOOLBAR: &str = "Toolbar";

/// Opens the storybook, as `args` say (see the module's comment).
pub fn run(args: &[String]) -> glib::ExitCode {
    RUNNING.set(true);
    let asked = match Asked::read(args) {
        Ok(asked) => asked,
        Err(e) => {
            eprintln!("storybook: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    if asked.list {
        for line in check::list(&components()) {
            println!("{line}");
        }
        return glib::ExitCode::SUCCESS;
    }
    ui::follow_warnings();
    // A story that panics says so on the stage (see `ui::Book::build`),
    // and leaves no crash report for Insulr's history.
    std::panic::set_hook(Box::new(|info| eprintln!("storybook: {info}")));
    let app = adw::Application::builder()
        .application_id("dev.insulr.Insulr.Storybook")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(|_| {
        ui::load_style();
        install_icons();
    });
    app.connect_activate(move |app| ui::open(app, &asked));
    app.run_with_args::<&str>(&[]);
    glib::ExitCode::from(EXIT.get())
}

/// What the command line asked for.
#[derive(Default, Clone)]
struct Asked {
    id: Option<String>,
    sets: Vec<(String, String)>,
    shot: Option<String>,
    whole: bool,
    list: bool,
    check: bool,
    shots: Option<PathBuf>,
    compare: Option<PathBuf>,
    translated: bool,
}

impl Asked {
    fn read(args: &[String]) -> Result<Asked, String> {
        let mut asked = Asked::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let mut value = |name: &str| args.next().cloned().ok_or(format!("{name} needs a value"));
            match arg.as_str() {
                "--dark" => asked.sets.push(("dark".into(), "true".into())),
                "--whole" => asked.whole = true,
                "--list" => asked.list = true,
                "--check" => asked.check = true,
                "--translated" => asked.translated = true,
                "--shot" => asked.shot = Some(value("--shot")?),
                "--shots" => asked.shots = Some(value("--shots")?.into()),
                "--compare" => asked.compare = Some(value("--compare")?.into()),
                "--set" => {
                    let set = value("--set")?;
                    let (key, value) = set.split_once('=').ok_or(format!("--set {set}: give it as KEY=VALUE"))?;
                    asked.sets.push((key.into(), value.into()));
                }
                flag if flag.starts_with("--") => return Err(format!("{flag}: no such option")),
                id => asked.id = Some(id.to_string()),
            }
        }
        if (asked.shots.is_some() || asked.compare.is_some() || asked.translated) && !asked.check {
            asked.check = true;
        }
        Ok(asked)
    }
}

/// Gives `widget` the class `class`, or with `on` false takes it away.
fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    match on {
        true => widget.add_css_class(class),
        false => widget.remove_css_class(class),
    }
}

/// A caption for a widget in a story that shows several.
fn caption(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(data(text))
        .css_classes(["caption", "dim-label"])
        .wrap(true)
        .max_width_chars(14)
        .justify(gtk::Justification::Center)
        .build()
}

fn column() -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build()
}

/// `widget` with `name` before it, as a story showing several names them.
fn named(name: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let line = gtk::Box::builder().spacing(12).build();
    line.append(
        &gtk::Label::builder()
            .label(data(name))
            .width_chars(22)
            .max_width_chars(22)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption"])
            .build(),
    );
    line.append(widget);
    line
}
