//! What an application pane's launcher offers to run: the programs run
//! lately where the pane is, those pinned, and the applications installed,
//! found by typing as connections are, or a command typed out. `Picker` is
//! the list, with what's typed above it. A program is pinned, a pinned one
//! edited and unpinned, from the list itself, as a connection is saved in a
//! connection pane (see `picker`).
//!
//! A pane whose programs run on the machine a connection reaches (see
//! `Far`) lists what's installed there instead, which that machine is
//! asked for once and again with Ctrl+R.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_core::{limited, paths, remote, whole};
use serde::{Deserialize, Serialize};

use crate::i18n::{gettext, pgettext, pgettext_noop, said};
use crate::picker::{self, Answer, Ask, Elsewhere, Line, List, Pick};
use crate::settings::{Launcher, Settings};
use crate::{app, editor, palette};

/// How many programs `Recents` keeps, across every workspace.
const MOST_RECENT: usize = 80;
/// How many of those run lately the picker shows while nothing's typed.
const RECENT_SHOWN: usize = 6;
/// The most rows a search shows.
const SHOWN: usize = 200;
/// How long the machine a connection reaches has to say what's installed
/// there.
const READ_WITHIN: Duration = Duration::from_secs(30);
/// Programs that start others, so say nothing of which application a
/// command runs.
const STARTERS: &[&str] = &["env", "sh", "bash", "flatpak", "snap", "gapplication", "gtk-launch", "python", "python3"];

/// A program to pick.
#[derive(Debug, Clone)]
pub struct Program {
    pub name: String,
    /// The command line it runs, as typed in a launcher.
    pub command: String,
    pub icon: Option<gio::Icon>,
}

/// Where a program the picker lists comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Recent,
    Pinned,
    Installed,
}

impl Origin {
    fn heading(self) -> String {
        match self {
            Origin::Recent => pgettext("programs", "Recent"),
            Origin::Pinned => pgettext("programs", "Pinned"),
            Origin::Installed => gettext("Applications"),
        }
    }
}

/// A program a picker lists, and where it's from.
#[derive(Debug, Clone)]
struct Listed {
    program: Program,
    origin: Origin,
}

impl Pick for Listed {
    fn command(&self) -> &str {
        &self.program.command
    }
}

/// A row of a picker's list.
type Row = picker::Row<Listed>;

/// A program run lately, where it was run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Recent {
    /// `None` for this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
    /// The command of the connection it was run through, on the machine
    /// that reaches, whichever workspace the pane was in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connection: Option<String>,
    command: String,
}

impl Recent {
    fn was_run(&self, workspace: Option<&str>, connection: Option<&str>) -> bool {
        match connection {
            Some(_) => self.connection.as_deref() == connection,
            None => self.connection.is_none() && self.workspace.as_deref() == workspace,
        }
    }
}

/// The commands a profile's application panes ran last from their
/// launchers, newest first, in
/// `~/.local/state/insulr/profiles/<id>/recent-programs.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Recents(Vec<Recent>);

impl Recents {
    fn path(profile: &str) -> PathBuf {
        paths::profile_state_dir(profile).join("recent-programs.json")
    }

    /// Missing or unreadable, there are none.
    pub fn load(profile: &str) -> Recents {
        fs::read_to_string(Recents::path(profile)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, profile: &str) -> Result<(), String> {
        let path = Recents::path(profile);
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        whole::write_private(&path, &text).map_err(|e| format!("writing {}: {e}", path.display()))
    }

    /// Puts `command` first for `workspace`, or for the machine the
    /// connection with the command `connection` reaches.
    pub fn used(&mut self, workspace: Option<&str>, connection: Option<&str>, command: &str) {
        self.forget(workspace, connection, command);
        let workspace = workspace.filter(|_| connection.is_none()).map(String::from);
        let connection = connection.map(String::from);
        self.0.insert(0, Recent { workspace, connection, command: command.to_string() });
        self.0.truncate(MOST_RECENT);
    }

    pub fn forget(&mut self, workspace: Option<&str>, connection: Option<&str>, command: &str) {
        self.0.retain(|r| !r.was_run(workspace, connection) || r.command != command);
    }

    /// Those run in workspace `from` count as run in `to`, which it was
    /// renamed to.
    pub fn rename_workspace(&mut self, from: &str, to: &str) {
        for recent in &mut self.0 {
            if recent.workspace.as_deref() == Some(from) {
                recent.workspace = Some(to.to_string());
            }
        }
    }

    /// Those run in `workspace`, or on the machine the connection with
    /// the command `connection` reaches, newest first.
    pub fn of<'a>(
        &'a self,
        workspace: Option<&'a str>,
        connection: Option<&'a str>,
    ) -> impl Iterator<Item = &'a str> + 'a {
        self.0.iter().filter(move |r| r.was_run(workspace, connection)).map(|r| r.command.as_str())
    }
}

/// The machine a connection reaches, for a picker whose programs run
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Far {
    /// What the connection is called.
    pub name: String,
    /// Its command, which tells it from the others.
    pub key: String,
    /// What runs sh there (see `insulr_core::connections::Source::remote_sh`),
    /// when something does: without it nothing can be run there.
    pub remote_sh: Option<String>,
}

/// Whether a command's program is installed where a launcher's run.
type Has = Box<dyn Fn(&str) -> bool>;

/// What's installed on the machine a connection reaches.
#[derive(Debug, Clone, Default)]
struct There {
    applications: Rc<Vec<Program>>,
    /// The programs it has, of those pinned and the applications' own.
    programs: HashSet<String>,
    waypipe: bool,
}

/// What a machine said is installed there, or why it couldn't; `None`
/// while it's being asked.
type Read = Option<Result<There, String>>;

thread_local! {
    /// What each machine reached has installed, by the command that runs
    /// sh there, for every launcher that lists it.
    static THERE: RefCell<HashMap<String, Read>> = RefCell::new(HashMap::new());
    /// The launchers that list what a machine has installed, to fill again
    /// once it has said.
    static WAITING: RefCell<Vec<std::rc::Weak<Picker>>> = const { RefCell::new(Vec::new()) };
}

/// Asks the machine `remote_sh` runs sh on what it has installed, and which
/// of `pinned`, unless it has been asked: every launcher listing it fills
/// again when it answers. With `again`, it's asked anew.
fn read_there(remote_sh: &str, pinned: Vec<String>, again: bool) {
    let asked = THERE.with(|there| {
        let mut there = there.borrow_mut();
        // one still being asked isn't asked twice
        let known =
            matches!(there.get(remote_sh), Some(Some(_)) if !again) || matches!(there.get(remote_sh), Some(None));
        if !known {
            there.insert(remote_sh.to_string(), None);
        }
        known
    });
    if asked {
        return;
    }
    let remote_sh = remote_sh.to_string();
    glib::spawn_future_local(async move {
        let read = ask_there(&remote_sh, &pinned).await.map(|output| {
            let applications: Vec<Program> = remote::apps(&output)
                .into_iter()
                .map(|app| Program { name: app.name, command: app.command, icon: icon_here(&app.icon) })
                .collect();
            let installed = remote::installed(&output);
            let waypipe = installed.iter().any(|program| program == "waypipe");
            let programs = installed
                .into_iter()
                .chain(applications.iter().map(|app| program_name(&app.command).to_string()))
                .collect();
            There { applications: Rc::new(applications), programs, waypipe }
        });
        THERE.with(|there| there.borrow_mut().insert(remote_sh.clone(), Some(read)));
        let waiting: Vec<Rc<Picker>> = WAITING.with(|waiting| {
            let mut waiting = waiting.borrow_mut();
            waiting.retain(|picker| picker.strong_count() > 0);
            waiting.iter().filter_map(std::rc::Weak::upgrade).collect()
        });
        for picker in waiting {
            if picker.far.borrow().as_ref().and_then(|far| far.remote_sh.as_deref()) == Some(remote_sh.as_str()) {
                picker.fill(None);
            }
        }
    });
}

/// What the machine `remote_sh` runs sh on prints for
/// `insulr_core::remote::apps_script`.
async fn ask_there(remote_sh: &str, pinned: &[String]) -> Result<String, String> {
    let ran = crate::piped::run(remote_sh, remote::apps_script(pinned), READ_WITHIN, limited::MOST).await?;
    match ran.status.success() {
        true => Ok(ran.out),
        // Translators: Comes in brackets, in lower case if your language has it
        // so there. Its is the connection's to another machine.
        false => Err(ran.why().map_or_else(|| gettext("its command failed"), String::from)),
    }
}

/// The icon called `name` among this computer's, for an application on
/// another machine, when it has one.
fn icon_here(name: &str) -> Option<gio::Icon> {
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let theme = gtk::IconTheme::for_display(&gdk::Display::default()?);
    theme.has_icon(name).then(|| gio::ThemedIcon::new(name).upcast())
}

thread_local! {
    /// The applications installed, until some are installed or removed.
    static INSTALLED: RefCell<Option<Rc<Vec<Program>>>> = const { RefCell::new(None) };
    /// Says when that happens, once they've been asked for.
    static MONITOR: RefCell<Option<gio::AppInfoMonitor>> = const { RefCell::new(None) };
}

/// The applications installed that show in the desktop's own launcher, by
/// name. Those that need a terminal are left out, as an application pane
/// has none to give them.
pub fn installed() -> Rc<Vec<Program>> {
    MONITOR.with(|monitor| {
        monitor.borrow_mut().get_or_insert_with(|| {
            let monitor = gio::AppInfoMonitor::get();
            monitor.connect_changed(|_| {
                INSTALLED.with(|installed| installed.borrow_mut().take());
            });
            monitor
        });
    });
    INSTALLED.with(|installed| installed.borrow_mut().get_or_insert_with(|| Rc::new(read_installed())).clone())
}

fn read_installed() -> Vec<Program> {
    let mut programs: Vec<Program> = gio::AppInfo::all()
        .into_iter()
        .filter(|app| app.should_show())
        .filter_map(|app| {
            if app.downcast_ref::<gio_unix::DesktopAppInfo>().is_some_and(|desktop| desktop.boolean("Terminal")) {
                return None;
            }
            let command = exec_command(&app.commandline()?.to_string_lossy())?;
            Some(Program { name: app.name().to_string(), command, icon: app.icon() })
        })
        .collect();
    programs.sort_by_key(|p| p.name.to_lowercase());
    programs.dedup_by(|a, b| a.name == b.name && a.command == b.command);
    programs
}

/// A desktop entry's `Exec` line as a command to type: without the field
/// codes that stand for files to open (`%U`, `%f` and the rest), and
/// without Flatpak's marks around them.
fn exec_command(exec: &str) -> Option<String> {
    let words = glib::shell_parse_argv(exec).ok()?;
    let field_code = |w: &str| w.len() == 2 && w.starts_with('%') && w != "%%";
    let words: Vec<String> = words
        .iter()
        .map(|w| w.to_string_lossy().into_owned())
        .filter(|w| !field_code(w) && w != "@@" && w != "@@u")
        .map(|w| w.replace("%%", "%"))
        .collect();
    (!words.is_empty()).then(|| editor::command_line(&words))
}

/// The program `command` starts, without its folder.
fn program_name(command: &str) -> &str {
    let program = command.split_whitespace().next().unwrap_or_default();
    program.rsplit('/').next().unwrap_or(program)
}

/// `command` with its program's folder left out, to tell that two commands
/// run the same thing.
fn normal(command: &str) -> String {
    let command = command.trim();
    let rest = command.split_once(char::is_whitespace).map_or("", |(_, rest)| rest.trim());
    format!("{} {rest}", program_name(command)).trim().to_string()
}

/// `command` as a program to pick: called what the installed application
/// it runs is called, with its icon, else what a launcher's button for it
/// would say.
fn describe(command: &str, installed: &[Program]) -> Program {
    let program = program_name(command);
    let same = installed.iter().find(|p| normal(&p.command) == normal(command));
    let known = same.or_else(|| {
        installed.iter().filter(|_| !STARTERS.contains(&program)).find(|p| program_name(&p.command) == program)
    });
    Program {
        name: known.map_or_else(|| app::launcher_label(command), |p| p.name.clone()),
        command: command.to_string(),
        icon: known.and_then(|p| p.icon.clone()),
    }
}

/// What a picker lists while nothing's typed: those run lately, those
/// pinned and the applications installed, under their headings.
fn grouped(recent: &[Program], pinned: &[Program], installed: &[Program]) -> Vec<Row> {
    let mut rows = Vec::new();
    let groups = [
        (Origin::Recent, &recent[..recent.len().min(RECENT_SHOWN)]),
        (Origin::Pinned, pinned),
        (Origin::Installed, installed),
    ];
    for (origin, programs) in groups {
        if !programs.is_empty() {
            rows.push(picker::Row::Heading(origin.heading().to_string()));
            rows.extend(programs.iter().map(|p| picker::Row::Item(Listed { program: p.clone(), origin })));
        }
    }
    rows
}

/// What a picker lists for `query`: the programs that match it, each
/// command once and the best first (see `palette::rank`), and a row that
/// runs what's typed as a command of its own. With `runnable`, when what's
/// typed starts with a program that's installed, that row comes first,
/// unless what's typed is one word that starts a program's name, when it's
/// more likely the start of that name. Typed out in full, a listed
/// program's command picks that program, and there's no such row.
fn found(query: &str, candidates: Vec<Listed>, runnable: bool) -> Vec<Row> {
    let typed = query.trim();
    let mut seen = HashSet::new();
    let candidates: Vec<Listed> = candidates.into_iter().filter(|l| seen.insert(normal(&l.program.command))).collect();
    let mut scored: Vec<((u32, i32), usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(i, l)| palette::rank(typed, &l.program.name, &l.program.command).map(|rank| (rank, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let exact = candidates.iter().position(|l| normal(&l.program.command) == normal(typed));
    let row = |i: usize| picker::Row::Item(candidates[i].clone());
    let mut rows: Vec<Row> = exact.map(row).into_iter().collect();
    rows.extend(scored.iter().map(|(_, i)| *i).filter(|i| Some(*i) != exact).take(SHOWN).map(row));
    if exact.is_some() {
        return rows;
    }
    let word = typed.to_lowercase();
    let starts_a_name = !typed.contains(char::is_whitespace)
        && candidates.iter().any(|l| palette::name_tier(&l.program.name.to_lowercase(), &word) >= 2);
    if runnable && !starts_a_name {
        rows.insert(0, picker::Row::Typed(typed.to_string()));
    } else {
        rows.push(picker::Row::Typed(typed.to_string()));
    }
    rows
}

/// An application pane's list of programs to run, under what's typed to
/// find one.
pub struct Picker {
    /// What's typed with the button beside it, over the list.
    pub widget: gtk::Box,
    pub bar: gtk::Box,
    pub entry: gtk::SearchEntry,
    list: Rc<List<Listed>>,
    /// The Insulr profile whose programs run lately it lists.
    profile: String,
    /// `None` for this computer.
    workspace: Option<String>,
    /// The machine its programs run on instead, when a connection's.
    far: RefCell<Option<Far>>,
    /// Where what's typed would run, under it in its row.
    runs: Rc<RefCell<String>>,
    /// What its list says first of the machine its programs run on.
    said: RefCell<Option<String>>,
    settings: Rc<RefCell<Settings>>,
    toast: Rc<dyn Fn(&str)>,
    recents: RefCell<Recents>,
    /// Runs a command picked, in the pane or somewhere beside it.
    on_run: RefCell<Option<Rc<Run>>>,
    on_open: RefCell<Option<Rc<Open>>>,
}

/// Runs a command line, here or elsewhere.
type Run = dyn Fn(&str);
type Open = dyn Fn(&str, Elsewhere);

impl Picker {
    pub fn new(
        profile: &str,
        workspace: Option<&str>,
        settings: &Rc<RefCell<Settings>>,
        toast: &Rc<dyn Fn(&str)>,
        placeholder: &str,
    ) -> Rc<Picker> {
        let runs = Rc::new(RefCell::new(String::new()));
        let shown = runs.clone();
        let list = List::new(placeholder, move |row, searching| line(row, searching, &shown.borrow()), row_menu);
        list.set_empty_note(&gettext(
            // Translators: firefox is a command, and Enter and Ctrl+E are
            // keys.
            "Nothing to run here yet. Type a command, such as firefox, and press Enter, or Ctrl+E to pin it.",
        ));
        let pin = gtk::Button::builder()
            .icon_name("view-pin-symbolic")
            .tooltip_text(gettext("Pin a program, to list it first (Ctrl+E pins the one picked)"))
            .action_name("pick.pin-new")
            .css_classes(["flat"])
            .build();
        list.bar.append(&pin);
        let picker = Rc::new(Picker {
            widget: list.widget.clone(),
            bar: list.bar.clone(),
            entry: list.entry.clone(),
            list,
            profile: profile.to_string(),
            workspace: workspace.map(String::from),
            far: RefCell::default(),
            runs,
            said: RefCell::default(),
            settings: settings.clone(),
            toast: toast.clone(),
            recents: RefCell::default(),
            on_run: RefCell::default(),
            on_open: RefCell::default(),
        });
        picker.set_far(None);
        picker.connect();
        WAITING.with_borrow_mut(|waiting| {
            waiting.retain(|picker| picker.strong_count() > 0);
            waiting.push(Rc::downgrade(&picker));
        });
        picker
    }

    /// Lists what runs on the machine `far` is, or with `None`, where the
    /// pane is.
    pub fn set_far(&self, far: Option<Far>) {
        *self.runs.borrow_mut() = match (&far, crate::app::workspace_here(self.workspace.as_deref())) {
            // Translators: It is the program picked, or the command typed.
            (Some(far), _) => gettext!("Runs it on {machine}", machine = far.name),
            // Translators: It is the program picked, or the command typed.
            (None, Some(workspace)) => gettext!("Runs it in {workspace}", workspace),
            // Translators: It is the program picked, or the command typed.
            (None, None) => gettext("Runs it on this computer"),
        };
        let changed = *self.far.borrow() != far;
        *self.far.borrow_mut() = far;
        if changed && self.widget.is_mapped() {
            self.refill();
        }
    }

    /// Whether its list says `text` already, of the machine its programs
    /// run on.
    pub fn says(&self, text: &str) -> bool {
        self.said.borrow().as_deref() == Some(text)
    }

    /// Asks the machine its programs run on what's installed there once
    /// more.
    fn read_again(&self) {
        if let Some(remote_sh) = self.far.borrow().as_ref().and_then(|far| far.remote_sh.clone()) {
            read_there(&remote_sh, self.pinned_programs(), true);
            self.fill(None);
        }
    }

    fn pinned_programs(&self) -> Vec<String> {
        self.pinned().iter().map(|pinned| program_name(&pinned.command).to_string()).collect()
    }

    /// What's installed where its programs run, when that's another
    /// machine: `None` for this computer.
    fn there(&self) -> Option<Read> {
        let far = self.far.borrow();
        let far = far.as_ref()?;
        let Some(remote_sh) = &far.remote_sh else {
            // Translators: sh is a command.
            return Some(Some(Err(gettext!("{machine} has no command that runs sh there.", machine = far.name))));
        };
        read_there(remote_sh, self.pinned_programs(), false);
        Some(THERE.with(|there| there.borrow().get(remote_sh).cloned().flatten()))
    }

    /// Calls `f` with the command to run, when one is picked to run here.
    pub fn on_run(&self, f: impl Fn(&str) + 'static) {
        *self.on_run.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` with the command to run and where, when one is picked to
    /// run in a new tab or beside the pane.
    pub fn on_open(&self, f: impl Fn(&str, Elsewhere) + 'static) {
        *self.on_open.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` whenever another row is picked.
    pub fn on_picked(&self, f: impl Fn() + 'static) {
        self.list.on_picked(f);
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let with = |f: fn(&Rc<Picker>)| {
            let weak = weak.clone();
            move || {
                if let Some(picker) = weak.upgrade() {
                    f(&picker);
                }
            }
        };
        self.list.on_changed(with(|p| p.fill(None)));
        // The list as it is now, each time the launcher shows.
        let refill = with(|p| p.refill());
        self.widget.connect_map(move |_| refill());
        self.list.action("pin-new", with(|p| p.ask(None, Launcher { label: String::new(), command: String::new() })));
        let row_action = |name: &str, f: fn(&Rc<Picker>, Option<usize>)| {
            let weak = weak.clone();
            self.list.row_action(name, move |index| {
                if let Some(picker) = weak.upgrade() {
                    f(&picker, index);
                }
            });
        };
        row_action("go", |p, i| p.run(i));
        row_action("new-tab", |p, i| p.open(i, Elsewhere::Tab));
        row_action("split-right", |p, i| p.open(i, Elsewhere::Right));
        row_action("split-down", |p, i| p.open(i, Elsewhere::Down));
        row_action("keep", |p, i| p.keep(i));
        row_action("remove", |p, i| p.remove(i));
        row_action("copy", |p, i| p.list.copy(i));
        self.list.on_chosen(glib::clone!(
            #[strong]
            weak,
            move |index| {
                if let Some(picker) = weak.upgrade() {
                    picker.run(index);
                }
            }
        ));
        self.list.on_pressed(move |key, state| {
            let Some(picker) = weak.upgrade() else { return false };
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
            match key {
                gdk::Key::e if ctrl => picker.keep(picker.list.selected()),
                gdk::Key::r if ctrl && picker.far.borrow().is_some() => picker.read_again(),
                gdk::Key::Delete | gdk::Key::KP_Delete if shift => picker.remove(picker.list.selected()),
                _ => return false,
            }
            true
        });
    }

    /// Reads the programs run lately again, and fills the list.
    pub fn refill(&self) {
        *self.recents.borrow_mut() = Recents::load(&self.profile);
        self.fill(None);
    }

    /// The programs pinned, those that aren't installed too.
    fn pinned(&self) -> Vec<Launcher> {
        app::launchers(&self.settings.borrow())
    }

    /// Fills the list for what's typed, picking the program that runs
    /// `pick`, else the one picked by hand, else the first.
    fn fill(&self, pick: Option<&str>) {
        let query = self.list.query();
        let wanted = pick.map(String::from).or_else(|| self.list.kept());
        let far = self.far.borrow().clone();
        let there = self.there();
        let mut note = None;
        // What's installed where the programs run, and whether a program is.
        let (installed, has): (Rc<Vec<Program>>, Has) = match (&far, there) {
            (Some(far), Some(read)) => {
                let there = match read {
                    None => {
                        note = Some(gettext!("Reading what's installed on {machine}…", machine = far.name));
                        There::default()
                    }
                    Some(Err(why)) => {
                        note = Some(gettext!(
                            "What's installed on {machine} couldn't be read ({error}). Ctrl+R reads it again.",
                            machine = far.name,
                            error = why.trim_end_matches(['.', '。'])
                        ));
                        There::default()
                    }
                    Some(Ok(there)) => {
                        if !there.waypipe {
                            note = Some(gettext!(
                                // Translators: waypipe is a program's name.
                                "waypipe isn't installed on {machine}, and programs there need it to show here.",
                                machine = far.name
                            ));
                        }
                        there
                    }
                };
                let programs = there.programs;
                (there.applications, Box::new(move |command| programs.contains(program_name(command))))
            }
            _ => (installed(), Box::new(|command| app::installed_words(command).is_some())),
        };
        let connection = far.as_ref().map(|far| far.key.as_str());
        let recent: Vec<Program> =
            self.recents.borrow().of(self.workspace.as_deref(), connection).map(|c| describe(c, &installed)).collect();
        let pinned: Vec<Program> = self
            .pinned()
            .into_iter()
            .filter(|l| has(&l.command))
            .map(|l| Program { name: l.label, ..describe(&l.command, &installed) })
            .collect();
        let mut rows = if query.is_empty() {
            grouped(&recent, &pinned, &installed)
        } else {
            let from = |programs: Vec<Program>, origin: Origin| {
                programs.into_iter().map(move |program| Listed { program, origin })
            };
            let candidates = from(recent, Origin::Recent)
                .chain(from(pinned, Origin::Pinned))
                .chain(from(installed.to_vec(), Origin::Installed))
                .collect();
            found(&query, candidates, has(&query))
        };
        if let Some(note) = &note {
            rows.insert(0, picker::Row::Note(note.clone()));
        }
        *self.said.borrow_mut() = note;
        self.list.show(rows, wanted.as_deref());
    }

    /// The command Enter would run: the program picked's, or what's typed.
    pub fn command(&self) -> Option<String> {
        let picked = self.list.picked().and_then(|row| row.command().map(String::from));
        picked.or_else(|| Some(self.list.query()).filter(|typed| !typed.is_empty()))
    }

    fn command_at(&self, index: Option<usize>) -> Option<String> {
        index.and_then(|i| self.list.row(i)).and_then(|row| row.command().map(String::from))
    }

    /// Runs the program at `index`, or what's typed there, in the pane.
    fn run(&self, index: Option<usize>) {
        let run = self.on_run.borrow().clone();
        if let (Some(command), Some(run)) = (self.command_at(index), run) {
            run(&command);
        }
    }

    /// Runs it in a pane of its own instead: in a new tab, or beside this
    /// one.
    fn open(&self, index: Option<usize>, elsewhere: Elsewhere) {
        let open = self.on_open.borrow().clone();
        if let (Some(command), Some(open)) = (self.command_at(index), open) {
            open(&command, elsewhere);
        }
    }

    /// Puts `command` first among those run lately where the pane is.
    pub fn used(&self, command: &str) {
        // Read again, as other panes run programs too.
        let mut recents = Recents::load(&self.profile);
        let far = self.far.borrow();
        recents.used(self.workspace.as_deref(), far.as_ref().map(|far| far.key.as_str()), command);
        drop(far);
        if let Err(e) = recents.save(&self.profile) {
            (self.toast)(&gettext!("Couldn't keep the programs run lately: {error}", error = e));
        }
        *self.recents.borrow_mut() = recents;
    }

    /// Ctrl+E: edits the pinned program at `index`, or pins the one there,
    /// or what's typed.
    fn keep(self: &Rc<Self>, index: Option<usize>) {
        let (command, name) = match index.and_then(|i| self.list.row(i)) {
            Some(picker::Row::Item(listed)) => (listed.program.command, listed.program.name),
            Some(picker::Row::Typed(command)) => (command.clone(), app::launcher_label(&command)),
            _ => {
                let typed = self.list.query();
                let name = if typed.is_empty() { String::new() } else { app::launcher_label(&typed) };
                (typed, name)
            }
        };
        // The same program under its folder is the one pinned.
        let pinned = self.pinned().into_iter().find(|l| !command.is_empty() && normal(&l.command) == normal(&command));
        match pinned {
            Some(pinned) => self.ask(Some(pinned.clone()), pinned),
            None => self.ask(None, Launcher { label: name, command }),
        }
    }

    /// Asks for a pinned program's name and command, starting from
    /// `start`, to pin in place of `original`, or as one more.
    fn ask(self: &Rc<Self>, original: Option<Launcher>, start: Launcher) {
        let ask = Ask {
            heading: if original.is_some() { gettext("Edit Pinned Program") } else { gettext("Pin a Program") },
            body: gettext("Pinned programs are listed first in every application pane of this profile."),
            fields: vec![(gettext("Name"), start.label), (gettext("Command"), start.command)],
            folded: None,
            switches: Vec::new(),
            choices: Vec::new(),
            color: None,
            remove: original.is_some().then_some(pgettext("an action", "Unpin")),
            keep: if original.is_some() { gettext("Save") } else { pgettext("an action", "Pin") },
        };
        let weak = Rc::downgrade(self);
        picker::ask(&self.widget, ask, move |answer| {
            let Some(picker) = weak.upgrade() else { return };
            let edited = match answer {
                Answer::Keep(fields, ..) => {
                    let mut fields = fields.into_iter();
                    let mut field = || fields.next().unwrap_or_default();
                    Some(Launcher { label: field(), command: field() })
                }
                Answer::Remove => None,
            };
            picker.save_pin(original.as_ref(), edited);
        });
    }

    /// Pins `edited` in place of `original`, or as one more without one;
    /// `None` unpins `original`. Every launcher open lists them again.
    fn save_pin(&self, original: Option<&Launcher>, edited: Option<Launcher>) {
        let mut pinned = self.pinned();
        let Some(change) = pin_change(&mut pinned, original, edited) else { return };
        let saved = {
            let mut settings = self.settings.borrow_mut();
            settings.launchers = Some(pinned);
            settings.save()
        };
        if let Err(e) = saved {
            return (self.toast)(&gettext!("Couldn't save the pinned programs: {error}", error = e));
        }
        if let Some(kept) = &change {
            self.entry.set_text("");
            if self.far.borrow().is_some() {
                // Whether the other machine has it is its to say.
                self.read_again();
            } else if app::installed_words(&kept.command).is_none() {
                (self.toast)(&gettext!(
                    "{name} is pinned, and shows once {program} is installed",
                    name = kept.label,
                    program = program_name(&kept.command)
                ));
            }
        }
        app::refresh_launchers();
        self.fill(change.as_ref().map(|kept| kept.command.as_str()));
        self.entry.grab_focus();
    }

    /// Shift+Delete: asks to unpin the pinned program at `index`, or
    /// forgets that the one there was run lately.
    fn remove(self: &Rc<Self>, index: Option<usize>) {
        let Some(picker::Row::Item(listed)) = index.and_then(|i| self.list.row(i)) else { return };
        match listed.origin {
            Origin::Recent => {
                let mut recents = Recents::load(&self.profile);
                let far = self.far.borrow();
                let connection = far.as_ref().map(|far| far.key.as_str());
                recents.forget(self.workspace.as_deref(), connection, &listed.program.command);
                drop(far);
                if let Err(e) = recents.save(&self.profile) {
                    (self.toast)(&gettext!("Couldn't forget it: {error}", error = e));
                }
                *self.recents.borrow_mut() = recents;
                self.fill(None);
            }
            Origin::Pinned => {
                let pinned = self.pinned().into_iter().find(|l| l.command == listed.program.command);
                let Some(pinned) = pinned else { return };
                let weak = Rc::downgrade(self);
                let heading = said!("Unpin {name}?", name = pinned.label);
                // Translators: It is the program, which is taken out of the
                // panes' lists.
                let body = said!("It goes from the pinned programs of every application pane of this profile.");
                picker::confirm(&self.widget, heading, body, pgettext_noop("an action", "Unpin").said(), move || {
                    if let Some(picker) = weak.upgrade() {
                        picker.save_pin(Some(&pinned), None);
                    }
                });
            }
            Origin::Installed => {}
        }
    }
}

/// Changes `pinned`: `edited` goes in place of `original`, or at the end
/// without one, called after its program when it has no name, and `None`
/// takes `original` out. `None` when there's nothing to change; else the
/// one now pinned, if one is.
fn pin_change(
    pinned: &mut Vec<Launcher>,
    original: Option<&Launcher>,
    edited: Option<Launcher>,
) -> Option<Option<Launcher>> {
    let at = original.and_then(|o| pinned.iter().position(|l| l == o));
    let edited = edited.map(|mut edited| {
        if edited.label.is_empty() {
            edited.label = app::launcher_label(&edited.command);
        }
        edited
    });
    match (at, &edited) {
        (Some(at), Some(edited)) => pinned[at] = edited.clone(),
        (None, Some(edited)) => pinned.push(edited.clone()),
        (Some(at), None) => {
            pinned.remove(at);
        }
        (None, None) => return None,
    }
    Some(edited)
}

/// How a row to pick shows: a program with its icon, name and command, and
/// while something's typed, whether it's one run lately or pinned; what's
/// typed as a command to run, with `runs`, where it would, under it.
fn line(row: &Row, searching: bool, runs: &str) -> Line {
    match row {
        picker::Row::Item(listed) => Line {
            icon: listed
                .program
                .icon
                .clone()
                .unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable-symbolic").upcast()),
            large: true,
            name: listed.program.name.clone(),
            detail: listed.program.command.clone(),
            status: String::new(),
            group: match listed.origin {
                Origin::Recent | Origin::Pinned if searching => listed.origin.heading().to_string(),
                _ => String::new(),
            },
            mark: None,
        },
        picker::Row::Typed(command) => {
            Line { large: true, ..Line::new("system-run-symbolic", &gettext!("Run “{command}”", command), runs) }
        }
        picker::Row::Heading(text) | picker::Row::Note(text) => Line::new("", text, ""),
    }
}

/// The menu of the row at `index`, which is `row`: a pinned program's
/// edits and unpins it, and any other's pins it.
fn row_menu(row: &Row, index: usize) -> Option<gio::Menu> {
    let origin = match row {
        picker::Row::Item(listed) => Some(listed.origin),
        picker::Row::Typed(_) => None,
        _ => return None,
    };
    let keep = if origin == Some(Origin::Pinned) { gettext("Edit…") } else { pgettext("an action", "Pin…") };
    let mut kept = vec![picker::menu_item(&keep, "keep", index, Some("<Control>e"))];
    match origin {
        Some(Origin::Pinned) => {
            kept.push(picker::menu_item(&pgettext("an action", "Unpin…"), "remove", index, Some("<Shift>Delete")))
        }
        Some(Origin::Recent) => {
            kept.push(picker::menu_item(&gettext("Remove from Recent"), "remove", index, Some("<Shift>Delete")));
        }
        _ => {}
    }
    let runs = picker::Runs {
        here: pgettext("an action", "Run"),
        new_tab: gettext("Run in a New Tab"),
        right: gettext("Run to the Right"),
        below: gettext("Run Below"),
    };
    Some(picker::row_menu(&runs, index, &kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str, command: &str) -> Program {
        Program { name: name.into(), command: command.into(), icon: None }
    }

    fn from(name: &str, command: &str, origin: Origin) -> Listed {
        Listed { program: program(name, command), origin }
    }

    /// What `found` lists, each as its command, a typed row as `> command`.
    fn listed(query: &str, programs: &[(&str, &str)], runnable: bool) -> Vec<String> {
        let candidates = programs.iter().map(|(name, command)| from(name, command, Origin::Installed)).collect();
        found(query, candidates, runnable)
            .iter()
            .map(|row| match row {
                picker::Row::Typed(command) => format!("> {command}"),
                other => other.command().unwrap_or_default().to_string(),
            })
            .collect()
    }

    const PROGRAMS: &[(&str, &str)] = &[
        ("Files", "nautilus --new-window"),
        ("Firefox", "/usr/lib/firefox/firefox"),
        ("GitKraken", "gitkraken"),
        ("Visual Studio Code", "/usr/bin/code"),
        ("Web Events Viewer", "wevtool"),
    ];

    #[test]
    fn typing_a_name_finds_the_program() {
        assert_eq!(listed("fire", PROGRAMS, false), ["/usr/lib/firefox/firefox", "> fire"]);
        assert_eq!(listed("files", PROGRAMS, false), ["nautilus --new-window", "> files"]);
        // by its command too
        assert_eq!(listed("nauti", PROGRAMS, false), ["nautilus --new-window", "> nauti"]);
        // the start of a name, though git is a program too
        assert_eq!(listed("git", PROGRAMS, true), ["gitkraken", "> git"]);
    }

    #[test]
    fn typing_a_command_runs_it() {
        // a listed program's own command is that program
        assert_eq!(listed("firefox", PROGRAMS, true), ["/usr/lib/firefox/firefox"]);
        assert_eq!(listed("code", PROGRAMS, true), ["/usr/bin/code"]);
        // with arguments of its own, it's what's typed
        assert_eq!(listed("firefox -P work", PROGRAMS, true), ["> firefox -P work"]);
        assert_eq!(listed("nautilus", PROGRAMS, true), ["> nautilus", "nautilus --new-window"]);
        // an installed program no name starts with, before what only has
        // its letters
        assert_eq!(listed("wev", PROGRAMS, true), ["> wev", "wevtool"]);
        assert_eq!(listed("wev", PROGRAMS, false), ["wevtool", "> wev"]);
        assert_eq!(listed("nothing-like-it", PROGRAMS, false), ["> nothing-like-it"]);
    }

    #[test]
    fn a_word_whole_comes_before_its_letters_here_and_there() {
        let programs = [("File Roller", "file-roller"), ("LibreOffice", "libreoffice"), ("Firefox", "firefox")];
        // File Roller and LibreOffice have f, i, r and e in order too
        assert_eq!(listed("fire", &programs, false), ["firefox", "file-roller", "libreoffice", "> fire"]);
        // a few letters of a name still find it
        assert_eq!(listed("flr", &programs, false)[0], "file-roller");
        assert!(listed("ff", &programs, false).contains(&"firefox".to_string()));
    }

    #[test]
    fn each_command_is_listed_once() {
        let candidates = vec![
            from("Firefox", "firefox", Origin::Recent),
            from("Firefox", "firefox", Origin::Pinned),
            from("Firefox", "/usr/lib/firefox/firefox", Origin::Installed),
            from("Firefox", "firefox -P work", Origin::Recent),
        ];
        let rows = found("fire", candidates, false);
        let origins: Vec<(Option<&str>, Option<Origin>)> = rows
            .iter()
            .map(|row| match row {
                picker::Row::Item(listed) => (Some(listed.program.command.as_str()), Some(listed.origin)),
                _ => (row.command(), None),
            })
            .collect();
        assert_eq!(
            origins,
            [
                (Some("firefox"), Some(Origin::Recent)),
                (Some("firefox -P work"), Some(Origin::Recent)),
                (Some("fire"), None)
            ]
        );
    }

    #[test]
    fn pins_change() {
        let pin = |label: &str, command: &str| Launcher { label: label.into(), command: command.into() };
        let mut pinned = vec![pin("Firefox", "firefox"), pin("Chromium", "chromium")];
        // one more, called after its program when it's given no name
        let kept = pin_change(&mut pinned, None, Some(pin("", "/usr/bin/nautilus --new-window")));
        assert_eq!(kept, Some(Some(pin("nautilus", "/usr/bin/nautilus --new-window"))));
        assert_eq!(pinned.len(), 3);
        // edited where it is
        let firefox = pinned[0].clone();
        pin_change(&mut pinned, Some(&firefox), Some(pin("Firefox (work)", "firefox -P work")));
        assert_eq!(pinned[0], pin("Firefox (work)", "firefox -P work"));
        assert_eq!(pinned[1].label, "Chromium");
        // unpinned
        let chromium = pinned[1].clone();
        assert_eq!(pin_change(&mut pinned, Some(&chromium), None), Some(None));
        assert_eq!(pinned.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(), ["Firefox (work)", "nautilus"]);
        // one that's gone meanwhile is pinned again when edited, and isn't there to unpin
        assert_eq!(pin_change(&mut pinned, Some(&chromium), None), None);
        assert_eq!(pinned.len(), 2);
    }

    #[test]
    fn groups_while_nothing_is_typed() {
        let recent: Vec<Program> = (0..9).map(|i| program("Recent", &format!("recent-{i}"))).collect();
        let installed = [program("Files", "nautilus")];
        let rows = grouped(&recent, &[], &installed);
        let headings: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                picker::Row::Heading(h) => Some(h.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(headings, ["Recent", "Applications"]);
        assert_eq!(rows.len(), 1 + RECENT_SHOWN + 1 + 1);
        assert!(grouped(&[], &[], &[]).is_empty());
    }

    #[test]
    fn exec_lines_become_commands() {
        assert_eq!(exec_command("nautilus --new-window %U").as_deref(), Some("nautilus --new-window"));
        assert_eq!(exec_command("/usr/lib/firefox/firefox %u").as_deref(), Some("/usr/lib/firefox/firefox"));
        assert_eq!(
            exec_command("env GDK_BACKEND=wayland app --name \"My App\" %F").as_deref(),
            Some("env GDK_BACKEND=wayland app --name 'My App'")
        );
        assert_eq!(
            exec_command("/usr/bin/flatpak run --command=app org.example.App @@u %U @@").as_deref(),
            Some("/usr/bin/flatpak run --command=app org.example.App")
        );
        assert_eq!(exec_command("app --zoom 50%%").as_deref(), Some("app --zoom 50%"));
        assert_eq!(exec_command("%U"), None);
        assert_eq!(exec_command("app \"unclosed"), None);
    }

    #[test]
    fn commands_are_called_what_they_run() {
        let installed = [
            program("Firefox", "/usr/lib/firefox/firefox"),
            program("Files", "nautilus --new-window"),
            program("Some Flatpak", "flatpak run org.example.App"),
        ];
        assert_eq!(describe("firefox -P work", &installed).name, "Firefox");
        assert_eq!(describe("nautilus", &installed).name, "Files");
        assert_eq!(describe("flatpak run org.example.App", &installed).name, "Some Flatpak");
        // a program that starts others says nothing of which
        assert_eq!(describe("flatpak run org.other.App", &installed).name, "flatpak");
        assert_eq!(describe("/opt/tool/bin/tool --flag", &installed).name, "tool");
        assert_eq!(normal(" /usr/bin/code   --new-window "), "code --new-window");
        assert_eq!(normal("code"), "code");
    }

    #[test]
    fn recents_per_workspace() {
        let mut recents = Recents::default();
        recents.used(None, None, "firefox");
        recents.used(Some("app1"), None, "nautilus");
        recents.used(None, None, "code");
        recents.used(None, None, "firefox");
        // on the machine a connection reaches, whichever workspace asked
        recents.used(Some("app1"), Some("ssh devbox"), "gitg");
        recents.used(None, Some("ssh devbox"), "meld");
        let of = |recents: &Recents, w, c| recents.of(w, c).map(String::from).collect::<Vec<_>>();
        assert_eq!(of(&recents, None, None), ["firefox", "code"]);
        assert_eq!(of(&recents, Some("app1"), None), ["nautilus"]);
        assert_eq!(of(&recents, Some("app1"), Some("ssh devbox")), ["meld", "gitg"]);
        assert_eq!(of(&recents, None, Some("ssh other")), [""; 0]);
        recents.forget(None, None, "firefox");
        assert_eq!(of(&recents, None, None), ["code"]);
        recents.forget(None, Some("ssh devbox"), "gitg");
        assert_eq!(of(&recents, None, Some("ssh devbox")), ["meld"]);
        let text = serde_json::to_string(&recents).unwrap();
        assert_eq!(serde_json::from_str::<Recents>(&text).unwrap(), recents);
    }
}
