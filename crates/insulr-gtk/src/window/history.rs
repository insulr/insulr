//! The record of what Insulr said (`crate::history`) in the windows: an
//! entry for each notification a pane sends, the toast that can say it in
//! the window in use rather than on the desktop, the list of it that
//! shares a dialog with the queue's, the line under a workspace's name for
//! its latest notification not read yet, and the entries for what insulrd
//! says happened while Insulr was closed.

use insulr_core::agents::{self as states, AgentState};
use insulr_core::crash;
use insulr_core::events::{self as told, Event};
use insulr_core::printed::{Stdout, Table};
use insulr_core::terminals::Info;
use insulr_core::windows::Windows as Session;
use serde_json::Value;

use super::*;
use crate::agents;
use crate::cue::{Cue, Need};
use crate::data::Key;
use crate::history::{self, Entry, Heard, Kind};
use crate::i18n::{self, Text, gettext, gettext_noop, ngettext, pgettext, pgettext_noop};
use crate::palette::Mark;
use crate::settings::{InUse, NotificationSettings, ProgramNotifications};

/// The headings of the history's entries while some came as Insulr
/// started, of what happened while it was closed.
const SINCE_STARTED: Text = gettext_noop("Since Insulr started");
const WHILE_CLOSED: Text = gettext_noop("While Insulr was closed");
const EARLIER: Text = pgettext_noop("notifications", "Earlier");
pub(super) const SECTIONS: [Text; 3] = [SINCE_STARTED, WHILE_CLOSED, EARLIER];

/// On a pane: the toast saying what it last said, while that's up.
const TOAST: Key<Toasted> = Key::new("insulr-history-toast");
/// How many lines of what a program that failed printed last its entry
/// keeps.
const LAST_LINES: usize = 2;

/// Puts in the record that `title` and `body` were said for the pane
/// `leaf`, as `kind`: read already if the pane is in front of you.
pub fn record_said(leaf: &gtk::Widget, kind: Kind, title: &str, body: &str) {
    let Some(view) = panes::view_of(leaf) else { return };
    let profile = Shared::get().app_of(leaf).and_then(|app| app.view_profile(&view));
    history::add(Entry {
        id: 0,
        time: crate::queue::now(),
        kind,
        profile: profile.unwrap_or_else(|| profile_of_view(&view)),
        tab: tab_of(leaf),
        view,
        pane_title: agents::clean_title(&panes::title(leaf).shown).to_string(),
        terminal: crate::events::terminal_of(leaf),
        title: title.to_string(),
        body: body.to_string(),
        read: !notify::out_of_sight(leaf),
        while_closed: false,
        report: None,
        pane: panes::id(leaf),
    });
}

/// Puts in the record that the program in the pane `leaf` failed, as
/// `ended` says, `printed` being the last of what it printed. When that's
/// a program insulrd said failed while Insulr was closed, which a pane
/// shown again says too, that one takes what it printed if it had nothing.
pub fn program_failed(leaf: &gtk::Widget, ended: &str, printed: &str) {
    let terminal = crate::events::terminal_of(leaf);
    let told = |e: &Entry| {
        e.kind == Kind::Ended && history::arrived_at_start(e.id) && terminal.is_some() && e.terminal == terminal
    };
    if !history::any(told) {
        record_said(leaf, Kind::Ended, ended, printed);
        return;
    }
    let pane = panes::id(leaf);
    history::update(told, |e| {
        if e.body.is_empty() {
            e.body = printed.to_string();
        }
        e.pane = pane;
    });
}

/// Says `title` for the pane `leaf` while one of Insulr's windows is the
/// one in use, as its profile's preferences say: in a toast there, with Go
/// To and Preview while the pane is out of sight, or not at all, the history
/// keeping it. False when none is in use, or they say the desktop says it.
/// A screen reader says it and `body` whenever the desktop doesn't, as the
/// marks that show it are nowhere near what's being read.
pub fn say_in_window(leaf: &gtk::Widget, title: &str, body: &str) -> bool {
    let Some(app) = Shared::get().windows().into_iter().find(|app| app.in_use()) else { return false };
    match notifications_of(leaf).in_use {
        InUse::Toast => app.toast_pane(leaf, title),
        InUse::Desktop => return false,
        InUse::History => {}
    }
    crate::a11y::say(&app.window, format!("{title}\n{body}").trim_end());
    true
}

/// Has a screen reader say `title` and `body` in the window in use, if one
/// of Insulr's is.
pub fn say_aloud(title: &str, body: &str) {
    if let Some(app) = Shared::get().windows().into_iter().find(|app| app.in_use()) {
        crate::a11y::say(&app.window, format!("{title}\n{body}").trim_end());
    }
}

/// What the preferences of the profile the pane `leaf` is in say of
/// notifications.
fn notifications_of(leaf: &gtk::Widget) -> NotificationSettings {
    settings_of(leaf).map(|settings| settings.borrow().notifications.clone()).unwrap_or_default()
}

/// Takes away the toast saying what the pane `leaf` last said, which has
/// been gone to.
pub fn withdraw_toast(leaf: &gtk::Widget) {
    if let Some(shown) = toast_of(leaf).and_then(|shown| shown.toast.upgrade()) {
        shown.dismiss();
    }
}

/// A pane's toast, while it's up, and what says what in it.
struct Toasted {
    toast: glib::WeakRef<adw::Toast>,
    label: glib::WeakRef<gtk::Label>,
    window: glib::WeakRef<adw::ApplicationWindow>,
    /// It has Go To and Preview.
    buttons: bool,
}

fn toast_of(leaf: &gtk::Widget) -> Option<Rc<Toasted>> {
    TOAST.shared(leaf)
}

/// A toast saying `text` for a pane, for `seconds`, and the label that
/// says it. With `buttons` it has Go To, and a Preview button, returned for
/// what they do to be connected.
pub(super) fn pane_toast(text: &str, seconds: u32, buttons: bool) -> (adw::Toast, gtk::Label, Option<gtk::Button>) {
    let said = gtk::Label::builder().label(text).ellipsize(gtk::pango::EllipsizeMode::End).build();
    let content = gtk::Box::builder().spacing(12).build();
    content.append(&said);
    let toast = adw::Toast::builder().custom_title(&content).timeout(seconds).build();
    let preview = buttons.then(|| {
        toast.set_button_label(Some(&pgettext("an action", "Go To")));
        let preview = gtk::Button::builder().label(pgettext("an action", "Preview")).valign(gtk::Align::Center).build();
        content.append(&preview);
        preview
    });
    (toast, said, preview)
}

/// The profile whose view `view` is: a Host view names it, and a
/// workspace's key has it.
fn profile_of_view(view: &str) -> String {
    match view.strip_prefix(HOST).and_then(|rest| rest.strip_prefix(':')) {
        Some(profile) => profile.to_string(),
        None => Workspace::parse_key(view).0.to_string(),
    }
}

/// What a list calls the tab of the pane `leaf`, if it has one.
fn tab_of(leaf: &gtk::Widget) -> String {
    super::tab_of(leaf).map(|tab| tab.shown).unwrap_or_default()
}

/// The icon an entry of `kind` has in the history, and the classes that
/// color it, with agents' drawn as `look` draws their marks.
fn kind_mark(kind: Kind) -> (&'static str, Vec<String>) {
    match kind {
        Kind::Blocked | Kind::Done | Kind::AgentFailed => ("", Vec::new()),
        Kind::Finished => ("object-select-symbolic", Vec::new()),
        Kind::Failed => ("dialog-error-symbolic", vec!["error".into()]),
        Kind::Ended => ("process-stop-symbolic", vec!["error".into()]),
        Kind::Bell => (super::queue::BELL_ICON, Vec::new()),
        Kind::Quiet => ("audio-volume-muted-symbolic", Vec::new()),
        Kind::Trigger => ("edit-find-symbolic", Vec::new()),
        Kind::Program => ("dialog-information-symbolic", Vec::new()),
        Kind::Crashed => ("computer-fail-symbolic", vec!["error".into()]),
    }
}

/// The mark before an entry of `kind` in the history, which says what it
/// is and `when` under the pointer: an agent's its state's mark.
pub(super) fn history_mark(kind: Kind, when: &str) -> Mark {
    let (icon, classes) = kind_mark(kind);
    let cue = match kind {
        Kind::Blocked => Some(Cue::Blocked(Need::Other)),
        Kind::Done => Some(Cue::Done),
        Kind::AgentFailed => Some(Cue::Error),
        _ => None,
    };
    Mark { icon, classes, tooltip: i18n::list(&[kind.words().as_str(), when]), cue }
}

/// The panes of every window, by number and by the terminal each shows.
#[derive(Default)]
struct Shown {
    by_pane: HashMap<u64, gtk::Widget>,
    by_terminal: HashMap<String, gtk::Widget>,
}

impl Shown {
    /// The pane the entry `entry` is about, while there is one.
    fn leaf(&self, entry: &Entry) -> Option<&gtk::Widget> {
        let by_pane = entry.pane.and_then(|pane| self.by_pane.get(&pane));
        by_pane.or_else(|| entry.terminal.as_ref().and_then(|terminal| self.by_terminal.get(terminal)))
    }
}

/// Where a terminal insulrd tells of is, for its entries.
struct About {
    profile: String,
    view: String,
    tab: String,
    pane_title: String,
    pane: Option<u64>,
    /// Its pane is in front of you.
    in_front: bool,
}

/// What `event`'s field `name` says, if it's text.
fn field<'a>(event: &'a Event, name: &str) -> Option<&'a str> {
    event.fields.get(name).and_then(Value::as_str).filter(|text| !text.is_empty())
}

/// What a program's notification, as `event` tells it, says as a title and
/// a body: its own title and what it said, or without a title what it said
/// and `pane`, what its pane is called, as a bell's says.
fn program_words(event: &Event, pane: String) -> (String, String) {
    let said = field(event, "body").unwrap_or_default().to_string();
    match field(event, "title") {
        Some(title) => (title.to_string(), said),
        None if said.is_empty() => (pane, String::new()),
        None => (said, pane),
    }
}

/// Where in `session` terminal `id` was shown: its view, and what a list
/// called its tab.
fn in_session(session: &Session, id: &str) -> Option<(String, String)> {
    let shows = |pane: &&panes::Shape| matches!(pane, panes::Shape::Terminal(t) if t == id);
    for view in session.windows.iter().flat_map(|window| &window.views) {
        for (at, tab) in view.tabs.iter().enumerate() {
            if tab.shape.panes().iter().any(shows) {
                return Some((view.name.clone(), tab.title.clone().unwrap_or_else(|| gettext!("tab {n}", n = at + 1))));
            }
        }
        // One in a peek is in no tab.
        if view.peeks.iter().any(|peek| peek.shape.panes().iter().any(shows)) {
            return Some((view.name.clone(), String::new()));
        }
    }
    None
}

/// Has the windows follow the record as it changes, and take in what
/// insulrd tells of for it.
pub(super) fn follow(shared: &Rc<Shared>) {
    let weak = Rc::downgrade(shared);
    history::keep_profiles(move |profile| {
        let said = weak.upgrade().map(|shared| shared.notifications(profile)).unwrap_or_default();
        history::Keeping { written: said.keep, for_secs: u64::from(said.days.max(1)) * 86_400 }
    });
    let weak = Rc::downgrade(shared);
    history::on_change(move || {
        if let Some(shared) = weak.upgrade() {
            shared.history_changed();
        }
    });
    let (this, heard) = (shared.clone(), history::follow());
    glib::spawn_future_local(async move {
        while let Ok(heard) = heard.recv().await {
            this.heard(heard);
        }
    });
}

impl Shared {
    /// What profile `id`'s preferences say of notifications. One no window
    /// has loaded is asked of its file, as loading it would style the app
    /// for it.
    fn notifications(&self, id: &str) -> NotificationSettings {
        let loaded = self.profiles.borrow().get(id).map(|profile| profile.settings.borrow().notifications.clone());
        loaded.unwrap_or_else(|| crate::settings::Settings::load(id).notifications)
    }

    /// Puts in the record each panic `insulr_core::crash` reported that no
    /// Insulr of this build has told of: Insulr's, which it closed at
    /// unless it was this one's, which it carried on after, and insulrd's
    /// and insulr's. They're in the profile of the window used last,
    /// else the one Insulr starts on.
    pub(super) fn tell_of_panics(&self) {
        let reports: Vec<crash::Written> =
            crash::written().into_iter().filter(|report| report.debug == cfg!(debug_assertions)).collect();
        let name = |report: &crash::Written| report.path.file_name().map(|n| n.to_string_lossy().into_owned());
        let told_path = crash::dir().join(if cfg!(debug_assertions) { "told.devel" } else { "told" });
        let told: HashSet<String> =
            std::fs::read_to_string(&told_path).unwrap_or_default().lines().map(String::from).collect();
        let untold: Vec<&crash::Written> =
            reports.iter().filter(|report| name(report).is_some_and(|name| !told.contains(&name))).collect();
        if untold.is_empty() {
            return;
        }
        // Written down first, or not told of at all: each would otherwise
        // be told of again by every Insulr after.
        let names: String = reports.iter().filter_map(name).map(|name| name + "\n").collect();
        if let Err(e) = std::fs::write(&told_path, names) {
            eprintln!("insulr: couldn't write {}: {e}", told_path.display());
            return;
        }
        let profile = self.last().map(|app| app.profile_id()).unwrap_or_else(|| self.settings.borrow().profile.clone());
        for report in untold {
            let title = match report.program.as_str() {
                "insulr-app" if report.pid == std::process::id() => gettext("Insulr had an error and carried on"),
                "insulr-app" => gettext("Insulr closed after an error"),
                program => gettext!("{program} had an error", program),
            };
            let said = report.message.lines().next().unwrap_or_default();
            history::add(Entry {
                id: 0,
                time: report.time,
                kind: Kind::Crashed,
                profile: profile.clone(),
                view: String::new(),
                tab: String::new(),
                pane_title: String::new(),
                terminal: None,
                title,
                body: format!("{said}\n{}", report.location),
                read: false,
                while_closed: false,
                report: Some(report.path.clone()),
                pane: None,
            });
        }
    }

    /// Shows what's in the record now: each window's list of it where one
    /// is open, the lines under its workspaces' names, and what the bell
    /// says of it.
    fn history_changed(&self) {
        for app in self.windows() {
            app.refill_history();
            let views: Vec<String> = app.workspace_rows.borrow().iter().map(|row| row.name.clone()).collect();
            for view in views {
                app.mark_workspace(&view);
            }
        }
        crate::queue::changed();
    }

    /// The panes of every window.
    fn shown_panes(&self) -> Shown {
        let mut shown = Shown::default();
        for app in self.windows() {
            for leaf in access::every_pane(&app) {
                if let Some(id) = panes::id(&leaf) {
                    shown.by_pane.entry(id).or_insert_with(|| leaf.clone());
                }
                if let Some(terminal) = crate::events::terminal_of(&leaf) {
                    shown.by_terminal.entry(terminal).or_insert(leaf);
                }
            }
        }
        shown
    }

    /// Where terminal `id` is: the pane showing it, else what insulrd
    /// says of it in `info`, else where `session` had it, else the
    /// workspace its event names, else the default profile's Host. `title`
    /// is what its events last called it.
    fn about_terminal(
        &self,
        id: &str,
        info: Option<&Info>,
        session: Option<&Session>,
        workspace: Option<&str>,
        title: Option<&str>,
    ) -> About {
        if let Some(leaf) = self.shown_panes().by_terminal.get(id)
            && let Some(view) = panes::view_of(leaf)
        {
            let profile = self.app_of(leaf).and_then(|app| app.view_profile(&view));
            return About {
                profile: profile.unwrap_or_else(|| profile_of_view(&view)),
                tab: tab_of(leaf),
                view,
                pane_title: agents::clean_title(&panes::title(leaf).shown).to_string(),
                pane: panes::id(leaf),
                in_front: !notify::out_of_sight(leaf),
            };
        }
        let saved = info.and_then(crate::terminal::Saved::of).map(|saved| (saved.view, String::new()));
        let (view, tab) = saved
            .or_else(|| in_session(session?, id))
            .or_else(|| workspace.map(|workspace| (workspace.to_string(), String::new())))
            .unwrap_or_else(|| (host_key(DEFAULT_PROFILE), String::new()));
        let named = title.or(info.map(|info| info.title.as_str())).filter(|title| !title.is_empty());
        let program = info.and_then(|info| insulr_core::reconnect::runs(&info.argv).first()).map(|program| {
            Path::new(program).file_name().map_or(program.clone(), |name| name.to_string_lossy().into_owned())
        });
        let pane_title = named.map(|title| agents::clean_title(title).to_string()).or(program);
        About {
            profile: profile_of_view(&view),
            view,
            tab,
            pane_title: pane_title.unwrap_or_else(|| gettext("A terminal")),
            pane: None,
            in_front: false,
        }
    }

    /// Takes in what insulrd tells the record of.
    fn heard(&self, heard: Heard) {
        match heard {
            Heard::Since { terminals, events } => {
                for event in events.iter().filter(|e| e.kind == told::WORKSPACE_CHANGED) {
                    self.workspace_changed(event);
                }
                self.since_closed(terminals, events);
            }
            Heard::Event(event) => {
                history::set_cursor(event.cursor());
                if event.kind == told::TERMINAL_NOTIFICATION
                    && let Some(id) = event.terminal.as_deref()
                {
                    self.program_notified(id, &event);
                }
                if event.kind == told::WORKSPACE_CHANGED {
                    self.workspace_changed(&event);
                }
                if event.kind == told::COMMAND_FINISHED
                    && let Some(id) = event.terminal.as_deref()
                {
                    self.command_finished(id, &event);
                }
            }
        }
    }

    /// A command finished at the prompt of terminal `id`, as `event` tells:
    /// said as when the app sees one end, when the pane showing it is out
    /// of sight and the command ran as long as its profile asks.
    fn command_finished(&self, id: &str, event: &Event) {
        let Some(leaf) = self.shown_panes().by_terminal.get(id).cloned() else { return };
        let (Some(app), Some(view)) = (self.app_of(&leaf), panes::view_of(&leaf)) else { return };
        let (tell, after) = {
            let profile = app.view_profile_of(&view);
            let settings = profile.settings.borrow();
            (settings.notify_command_done, u64::from(settings.notify_command_seconds))
        };
        let took = event.fields.get("duration").and_then(Value::as_f64).unwrap_or_default();
        if !tell || took < after as f64 || !notify::out_of_sight(&leaf) {
            return;
        }
        let command = event.fields.get("command").and_then(Value::as_str);
        let line = event.fields.get("line").and_then(Value::as_str);
        let status = event.fields.get("status").and_then(Value::as_i64);
        let (kind, title) = crate::terminal::finished_words(command, line, status);
        let took = crate::terminal::duration(std::time::Duration::try_from_secs_f64(took).unwrap_or_default());
        // Translators: Where a command finished. {pane} is a pane's number and
        // title, such as "2: zsh", and {took} how long it took, such as "3
        // min".
        notify::send(&leaf, kind, &title, &gettext!("In {pane}, after {took}", pane = notify::pane_label(&leaf), took));
    }

    /// A workspace renamed or moved to another profile, which `event`
    /// tells of with the key it had: what the app keeps for it goes with
    /// it, as when it's renamed or moved here, which does nothing more when
    /// it was.
    fn workspace_changed(&self, event: &Event) {
        let (Some(to), Some(from)) =
            (event.workspace.as_deref(), event.fields.get("renamed_from").and_then(Value::as_str))
        else {
            return;
        };
        let Some(app) = self.last() else { return };
        let (was, profile) = (Workspace::parse_key(from).0, Workspace::parse_key(to).0);
        app.workspace_moved(from, to, was, profile);
        // Its row can be there by now, as insulrd's status comes first.
        self.show_workspaces();
    }

    /// What the program in terminal `id` asked to have said, as `event`
    /// tells, as its profile's preferences say: said as Insulr's own
    /// notifications are while its pane is out of sight, and kept, or only
    /// kept, or neither.
    fn program_notified(&self, id: &str, event: &Event) {
        let about = self.about_terminal(id, None, None, event.workspace.as_deref(), None);
        let programs = self.notifications(&about.profile).programs;
        if programs == ProgramNotifications::Ignored {
            return;
        }
        let shown = self.shown_panes().by_terminal.get(id).cloned();
        if let Some(leaf) = shown.filter(|leaf| programs == ProgramNotifications::Said && notify::out_of_sight(leaf)) {
            let (title, body) = program_words(event, notify::pane_label(&leaf));
            notify::send(&leaf, Kind::Program, &title, &body);
            return;
        }
        let time = told::seconds(&event.time).unwrap_or_else(crate::queue::now);
        self.program_said(event, &about, time, false);
    }

    /// Puts what a program asked to have said in the record, as `event`
    /// tells, at `time`, with `while_closed` if Insulr was closed then.
    fn program_said(&self, event: &Event, about: &About, time: u64, while_closed: bool) {
        let (title, body) = program_words(event, about.pane_title.clone());
        let terminal = event.terminal.clone();
        // Told again by insulrd, as it keeps what came just before Insulr
        // closed.
        let again = |e: &Entry| {
            e.kind == Kind::Program && e.terminal == terminal && e.time == time && e.title == title && e.body == body
        };
        if history::any(again) {
            return;
        }
        history::add(self.told_entry(about, Kind::Program, title, body, time, terminal.clone(), while_closed));
    }

    #[allow(clippy::too_many_arguments)]
    fn told_entry(
        &self,
        about: &About,
        kind: Kind,
        title: String,
        body: String,
        time: u64,
        terminal: Option<String>,
        while_closed: bool,
    ) -> Entry {
        Entry {
            id: 0,
            time,
            kind,
            profile: about.profile.clone(),
            view: about.view.clone(),
            tab: about.tab.clone(),
            pane_title: about.pane_title.clone(),
            terminal,
            // Either can be what a terminal showed.
            title: states::disarmed(&title),
            body: states::disarmed(&body),
            read: about.in_front,
            while_closed,
            report: None,
            pane: about.pane,
        }
    }

    /// Puts in the record what insulrd says happened while Insulr was
    /// closed: the `events` it kept from after the last one the last
    /// Insulr had, and of `terminals`, the programs that failed with
    /// nobody to see it, and when it doesn't keep those events, the agents
    /// that need you.
    fn since_closed(&self, terminals: Vec<Info>, events: Vec<Event>) {
        let started = history::started();
        let closed = history::closed_at();
        let session = self.windows_at_start();
        let infos: HashMap<String, Info> = terminals.into_iter().map(|info| (info.id.clone(), info)).collect();
        let mut titles: HashMap<String, String> = HashMap::new();
        let mut agents_were: HashMap<String, (String, Option<String>)> = HashMap::new();
        let mut ended_at: HashMap<String, u64> = HashMap::new();
        let mut missed = false;
        for event in &events {
            let time = told::seconds(&event.time).unwrap_or(started);
            let during = closed.is_some_and(|closed| time >= closed) && time < started;
            let Some(id) = event.terminal.clone() else {
                missed |= event.kind == told::MISSED;
                continue;
            };
            let about = || {
                let title = titles.get(&id).map(String::as_str);
                self.about_terminal(&id, infos.get(&id), Some(&session), event.workspace.as_deref(), title)
            };
            match event.kind.as_str() {
                told::TERMINAL_TITLE => {
                    if let Some(title) = field(event, "title") {
                        titles.insert(id, title.to_string());
                    }
                }
                told::TERMINAL_EXITED if during => {
                    ended_at.insert(id, time);
                }
                told::TERMINAL_NOTIFICATION if during => {
                    let about = about();
                    if self.notifications(&about.profile).programs != ProgramNotifications::Ignored {
                        self.program_said(event, &about, time, true);
                    }
                }
                told::TERMINAL_STATE => {
                    let state = serde_json::from_value::<AgentState>(Value::Object(event.fields.clone())).ok();
                    let now = state.as_ref().map(|state| (state.state.clone(), state.waiting_for.clone()));
                    let was = match &now {
                        Some(now) => agents_were.insert(id.clone(), now.clone()),
                        None => agents_were.remove(&id),
                    };
                    if let Some(state) = state.filter(|_| during && was != now) {
                        self.agent_while_closed(&state, &about(), time, Some(id));
                    }
                }
                _ => {}
            }
        }
        for info in infos.values().filter(|info| info.ended.is_some_and(|status| status != 0)) {
            let told_before =
                |e: &Entry| e.kind == Kind::Ended && e.while_closed && e.terminal.as_ref() == Some(&info.id);
            if history::any(told_before) {
                continue;
            }
            let about = self.about_terminal(
                &info.id,
                Some(info),
                Some(&session),
                None,
                titles.get(&info.id).map(String::as_str),
            );
            let time = ended_at.get(&info.id).copied().unwrap_or(started);
            self.failed_while_closed(info, about, time);
        }
        // What waits for you that began after the last Insulr closed.
        if missed && let Some(closed) = closed {
            for info in infos.values() {
                let Some(state) = info.state.as_ref().filter(|state| (closed..started).contains(&state.since)) else {
                    continue;
                };
                let about = self.about_terminal(&info.id, Some(info), Some(&session), None, None);
                self.agent_while_closed(state, &about, state.since, Some(info.id.clone()));
            }
        }
        if let Some(last) = events.last() {
            history::set_cursor(last.cursor());
        }
    }

    /// Puts in the record that the agent in a terminal came to `state`
    /// while Insulr was closed, at `time`, as its profile's preferences
    /// would have had it said.
    fn agent_while_closed(&self, state: &AgentState, about: &About, time: u64, terminal: Option<String>) {
        let look = self.profile(&about.profile).settings.borrow().agents.clone();
        if !look.enabled || !look.marks(&state.state) {
            return;
        }
        let name = &about.pane_title;
        let (kind, title, notified) = match state.state.as_str() {
            states::BLOCKED => (Kind::Blocked, gettext!("{name} needs you", name), look.notify_blocked),
            states::ERROR => (Kind::AgentFailed, gettext!("{name} failed", name), look.notify_done),
            states::DONE => (Kind::Done, gettext!("{name} is done", name), look.notify_done),
            _ => return,
        };
        if notified {
            history::add(self.told_entry(about, kind, title, agents::describe(state), time, terminal, true));
        }
    }

    /// Puts in the record that the program in terminal `info` failed while
    /// nobody was attached, at `time`, with the last of what it printed,
    /// which insulrd keeps.
    fn failed_while_closed(&self, info: &Info, about: About, time: u64) {
        let status = info.ended.unwrap_or_default();
        let name = &about.pane_title;
        let title = match status & 0x7f {
            0 => gettext!("{name} failed (exit status {status})", name, status = (status >> 8) & 0xff),
            signal => gettext!("{name} was killed (signal {signal})", name, signal),
        };
        let id = info.id.clone();
        let mut entry = self.told_entry(&about, Kind::Ended, title, String::new(), time, Some(id.clone()), true);
        glib::spawn_future_local(async move {
            let terminal = id.clone();
            let read = Request::Read { id, history: 0, last_command: false, after: None, wait_ms: 0, colored: false };
            if let Ok(insulr_core::api::Reply::Screen { text, .. }) = daemon::call(read).await {
                entry.body = history::last_lines(&text, LAST_LINES);
            }
            // Its pane, shown again meanwhile, said it failed too: this
            // says it for both, with what that read of it.
            let started = history::started();
            let shown = |e: &Entry| {
                e.kind == Kind::Ended && !e.while_closed && e.time >= started && e.terminal.as_ref() == Some(&terminal)
            };
            if let Some(again) = history::entries().into_iter().find(shown) {
                history::remove(|e| e.id == again.id);
                if entry.body.is_empty() {
                    entry.body = again.body;
                }
                entry.read |= again.read;
                entry.pane = entry.pane.or(again.pane);
            }
            history::add(entry);
        });
    }
}

impl App {
    /// Whether one of this window's own is the one in use.
    fn in_use(&self) -> bool {
        self.window.is_active()
            || self.popouts.borrow().iter().any(|p| p.window.upgrade().is_some_and(|w| w.is_active()))
    }

    /// Says `title` for the pane `leaf` in a toast: what it said before,
    /// if that's still up here, says this instead. Out of sight, it has
    /// Go To, and Preview.
    fn toast_pane(self: &Rc<Self>, leaf: &gtk::Widget, title: &str) {
        let label = notify::pane_label(leaf);
        let mut text = title.to_string();
        if !title.contains(&label) {
            // Translators: {what} is such as "make finished".
            text = gettext!("{what} in {pane}", what = text, pane = label);
        }
        if let Some(view) = panes::view_of(leaf).filter(|view| self.current.borrow().as_deref() != Some(view)) {
            text = i18n::list(&[text, self.listed_view(&view)]);
        }
        let buttons = notify::out_of_sight(leaf);
        if let Some(shown) = toast_of(leaf) {
            let here = shown.window.upgrade().is_some_and(|window| window == self.window);
            match (shown.toast.upgrade(), shown.label.upgrade()) {
                (Some(_), Some(said)) if here && shown.buttons == buttons => {
                    said.set_label(&text);
                    return;
                }
                (Some(toast), _) => toast.dismiss(),
                _ => {}
            }
        }
        let seconds = notifications_of(leaf).toast_seconds.max(1);
        let (toast, said, preview) = pane_toast(&text, seconds, buttons);
        if let Some(preview) = preview {
            let (shared, weak) = (self.shared.clone(), leaf.downgrade());
            toast.connect_button_clicked(move |_| {
                if let Some(leaf) = weak.upgrade()
                    && let Some(app) = shared.app_of(&leaf)
                {
                    app.show_pane(&leaf);
                }
            });
            let (this, weak, shown) = (Rc::downgrade(self), leaf.downgrade(), toast.downgrade());
            preview.connect_clicked(move |_| {
                if let Some(toast) = shown.upgrade() {
                    toast.dismiss();
                }
                if let (Some(app), Some(leaf)) = (this.upgrade(), weak.upgrade()) {
                    app.preview_pane(&leaf, Box::new(|_| {}));
                }
            });
        }
        self.toasts.add_toast(toast.clone());
        let toasted =
            Toasted { toast: toast.downgrade(), label: said.downgrade(), window: self.window.downgrade(), buttons };
        TOAST.set(leaf, toasted);
    }

    /// The notification history's list, beside the queue's.
    pub(super) fn history_list(&self) -> palette::List {
        palette::List {
            title: gettext_noop("Notification history"),
            name: gettext_noop("History"),
            placeholder: gettext_noop("Everything Insulr told you lately, newest first"),
            empty: Some(gettext_noop(
                "Nothing was said lately. What Insulr tells you, such as that a command finished out of sight, is \
                 kept here, seen or not, where the queue lists only the panes still waiting on you.",
            )),
            hint: gettext!(
                // Translators: Enter and Delete are keys, as {clear} and
                // {switch} are.
                "Enter goes to its pane, Shift+Enter previews it, Delete clears it, {clear} clears all, {switch} \
                 switches to the queue",
                clear = palette::CLEAR_KEYS.get(),
                switch = palette::SWITCH_KEYS.get()
            ),
            fold: None,
            entries: Rc::new(|app: &Rc<App>| app.history_entries(app.all_profiles())),
            in_order: true,
            clears: Some(gettext_noop("Clear all: forget every notification listed")),
            row_clear: Some(pgettext_noop("an action", "Clear")),
            detail_lines: 2,
            buttons: vec![
                palette::Button {
                    icon: "go-jump-symbolic",
                    tooltip: shortcuts::hinted(gettext("Go to the pane of the latest unread"), LATEST_UNREAD),
                    when: |entries| entries.iter().any(|entry| entry.unread && !entry.gone),
                    run: Rc::new(|app: &Rc<App>| {
                        app.go_to_latest_unread(app.all_profiles());
                    }),
                    closes: true,
                },
                palette::Button {
                    icon: "mail-read-symbolic",
                    tooltip: gettext("Mark all read"),
                    when: |entries| entries.iter().any(|entry| entry.unread),
                    run: Rc::new(|app: &Rc<App>| app.mark_all_read(app.all_profiles())),
                    closes: false,
                },
            ],
        }
    }

    /// Makes the history's list afresh, if it's open.
    pub(super) fn refill_history(&self) {
        let list = self.history_list.borrow_mut().take();
        if let Some(list) = list.filter(|list| list.refill()) {
            *self.history_list.borrow_mut() = Some(list);
        }
    }

    /// The profiles whose history the window lists: its own, or with `all`
    /// every profile's.
    fn history_profiles(&self, all: bool) -> Vec<String> {
        match all {
            true => profile_ids(&self.status.borrow()),
            false => vec![self.profile_id()],
        }
    }

    /// The history's list: the profile's entries, or with `all` every
    /// profile's, newest first. While some came as Insulr started, of what
    /// happened while it was closed, they're under a heading of their own,
    /// between those since and those before.
    fn history_entries(self: &Rc<Self>, all: bool) -> Vec<palette::Entry> {
        let profiles = self.history_profiles(all);
        let mut listed: Vec<Entry> = history::entries().into_iter().filter(|e| profiles.contains(&e.profile)).collect();
        let sectioned = listed.iter().any(|entry| history::arrived_at_start(entry.id));
        let started = history::started();
        let section = |entry: &Entry| match () {
            _ if !sectioned => None,
            _ if history::arrived_at_start(entry.id) => Some(WHILE_CLOSED),
            _ if entry.time >= started => Some(SINCE_STARTED),
            _ => Some(EARLIER),
        };
        // Stable, so each stays newest first.
        listed.sort_by_key(|entry| section(entry).and_then(|s| SECTIONS.iter().position(|one| *one == s)));
        let shown = self.shared.shown_panes();
        let now = crate::queue::now();
        listed.iter().map(|entry| self.history_entry(entry, shown.leaf(entry), section(entry), now)).collect()
    }

    fn history_entry(
        self: &Rc<Self>,
        entry: &Entry,
        leaf: Option<&gtk::Widget>,
        section: Option<Text>,
        now: u64,
    ) -> palette::Entry {
        let id = entry.id;
        let when = glib::DateTime::from_unix_local(entry.time as i64)
            .ok()
            .and_then(|time| time.format("%Y-%m-%d %H:%M").ok())
            .map(|time| time.to_string())
            .unwrap_or_default();
        let mark = history_mark(entry.kind, &when);
        let run: palette::Run = match (leaf.map(|leaf| leaf.downgrade()), entry.report.clone()) {
            (_, Some(report)) => Box::new(move |app: &Rc<App>| {
                history::mark_read(|e| e.id == id);
                app.view_report(&report);
            }),
            (Some(weak), None) => {
                let shared = self.shared.clone();
                Box::new(move |_: &Rc<App>| {
                    history::mark_read(|e| e.id == id);
                    if let Some(leaf) = weak.upgrade()
                        && let Some(app) = shared.app_of(&leaf)
                    {
                        app.show_pane(&leaf);
                    }
                })
            }
            (None, None) => Box::new(move |app: &Rc<App>| {
                history::mark_read(|e| e.id == id);
                app.toast(&gettext("Its pane has closed"));
            }),
        };
        palette::Entry {
            item: palette::Item {
                shortcut: None,
                title: entry.title.clone(),
                group: self.history_place(entry, leaf),
                keys: None,
                run,
                preview: leaf.filter(|leaf| panes::root_of(leaf).is_some()).map(|leaf| leaf.downgrade()),
                pane: leaf.map(|leaf| leaf.downgrade()),
            },
            id: format!("history:{id}"),
            mark: Some(mark),
            detail: Some(entry.body.clone()).filter(|body| !body.is_empty()),
            age: Some(crate::queue::age(entry.time, now)),
            folded: false,
            dismiss: Some(Box::new(move |_: &Rc<App>| history::remove(|e| e.id == id))),
            later: None,
            unread: !entry.read,
            gone: leaf.is_none() && entry.report.is_none(),
            section,
        }
    }

    /// Where `entry` was said: its pane's workspace and tab now, while it
    /// has one, `leaf`, else as they were.
    fn history_place(self: &Rc<Self>, entry: &Entry, leaf: Option<&gtk::Widget>) -> String {
        if entry.view.is_empty() {
            return String::new();
        }
        let (view, tab) = match leaf.and_then(|leaf| Some((panes::view_of(leaf)?, tab_of(leaf)))) {
            Some(now) => now,
            None => (entry.view.clone(), entry.tab.clone()),
        };
        let mut place = self.listed_view(&view);
        if !tab.is_empty() {
            place.push_str(&format!(" › {tab}"));
        }
        if leaf.and_then(|leaf| self.shared.app_of(leaf)).is_some_and(|app| !Rc::ptr_eq(&app, self)) {
            place = gettext!("{place}, in another window", place);
        }
        place
    }

    /// Goes to the pane of the newest notification not read yet whose pane
    /// is still there: of the profile, or with `all` of any profile.
    pub(super) fn go_to_latest_unread(self: &Rc<Self>, all: bool) -> bool {
        let profiles = self.history_profiles(all);
        let shown = self.shared.shown_panes();
        let unread = history::entries().into_iter().filter(|e| !e.read && profiles.contains(&e.profile));
        let found = unread.into_iter().find(|entry| entry.report.is_some() || shown.leaf(entry).is_some());
        let Some(entry) = found else {
            let any = history::any(|e| !e.read && profiles.contains(&e.profile));
            self.toast(&if any {
                gettext("The panes of the unread notifications have closed")
            } else {
                gettext("No unread notifications")
            });
            return true;
        };
        history::mark_read(|e| e.id == entry.id);
        match (&entry.report, shown.leaf(&entry)) {
            (Some(report), _) => self.view_report(report),
            (None, Some(leaf)) => {
                if let Some(app) = self.shared.app_of(leaf) {
                    app.show_pane(leaf);
                }
            }
            (None, None) => {}
        }
        true
    }

    /// Shows the panic report at `path` in a viewer, in a tab of its own
    /// in the view the window shows.
    fn view_report(self: &Rc<Self>, path: &Path) {
        if !path.exists() {
            // Translators: Its is a crash of Insulr's: the file that says what
            // happened.
            self.toast(&gettext("Its report has been removed"));
            return;
        }
        let view = self.current_view().unwrap_or_else(|| host_key(&self.profile_id()));
        self.ensure_view(&view);
        let viewer = self.new_viewer(&view, None, Some(path));
        self.add_tab(&view, &viewer);
    }

    /// Marks the profile's notifications read, or with `all` every
    /// profile's.
    fn mark_all_read(&self, all: bool) {
        let profiles = self.history_profiles(all);
        history::mark_read(|e| profiles.contains(&e.profile));
    }

    /// How many notifications of the profile, or with `all` of every
    /// profile, haven't been read.
    pub(super) fn unread_count(&self, all: bool) -> usize {
        let profiles = self.history_profiles(all);
        history::entries().iter().filter(|e| !e.read && profiles.contains(&e.profile)).count()
    }

    /// What the bell's tooltip says of the history, if anything is unread.
    pub(super) fn unread_said(&self, all: bool) -> Option<String> {
        let unread = self.unread_count(all);
        (unread > 0).then(|| match shortcuts::label(HISTORY) {
            Some(keys) => ngettext!(
                "{n} notification not read yet: {keys} lists them",
                "{n} notifications not read yet: {keys} lists them",
                unread,
                keys
            ),
            None => ngettext!("{n} notification not read yet", "{n} notifications not read yet", unread),
        })
    }
}

/// The newest notification of view `view` not read yet, for the line under
/// its name: what it said, and in full for under the pointer.
pub(super) fn unread_in(view: &str) -> Option<(String, String)> {
    let entry = history::latest_unread(|entry| entry.view == view)?;
    let full = match entry.body.as_str() {
        "" => entry.title.clone(),
        body => format!("{}\n{body}", entry.title),
    };
    Some((entry.title, full))
}

/// `insulr notification list`: what Insulr said, newest first, a row each with its
/// id, when, whether it's been read, its workspace and what it said; with
/// `json`, all that's kept of each. Printed for where `stdout` goes.
pub fn listed(json: bool, stdout: Stdout) -> String {
    let entries = history::entries();
    if json {
        let all: Vec<Value> = entries
            .iter()
            .map(|e| {
                let mut entry = serde_json::to_value(e).unwrap_or_default();
                entry["workspace"] = (!e.view.is_empty() && !is_host(&e.view)).then(|| e.view.clone()).into();
                entry["pane"] = e.pane.into();
                entry
            })
            .collect();
        return stdout.json(&all);
    }
    let mut table = Table::new(&["ID", "TIME", "STATUS", "WORKSPACE", "MESSAGE"]);
    for e in &entries {
        let when = glib::DateTime::from_unix_local(e.time as i64)
            .ok()
            .and_then(|t| t.format("%F %T").ok())
            .map(|t| t.to_string())
            .unwrap_or_default();
        let workspace = if e.view.is_empty() || is_host(&e.view) { "Host" } else { e.view.as_str() };
        let said = if e.body.is_empty() { e.title.clone() } else { format!("{}: {}", e.title, e.body) };
        let said = said.replace(['\n', '\t'], " ");
        let read = if e.read { "read" } else { "unread" };
        table.row([e.id.to_string(), when, read.to_string(), workspace.to_string(), said]);
    }
    stdout.table(&table)
}

/// `insulr notification mark-read`: marks notification `id` read, or with `None`
/// every one.
pub fn read(id: Option<u64>) -> Result<(), String> {
    if let Some(id) = id
        && !history::any(|e| e.id == id)
    {
        return Err(format!("there's no notification {id}; insulr notification list shows them"));
    }
    history::mark_read(|e| id.is_none_or(|id| e.id == id));
    Ok(())
}

/// `insulr notification delete`: forgets notification `id`.
pub fn remove(id: u64) -> Result<(), String> {
    if !history::any(|e| e.id == id) {
        return Err(format!("there's no notification {id}; insulr notification list shows them"));
    }
    history::remove(|e| e.id == id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(fields: &str) -> Event {
        let line = format!(r#"{{"v":1,"boot":"b","seq":1,"time":"t","kind":"terminal.notification"{fields}}}"#);
        serde_json::from_str(&line).unwrap()
    }

    #[test]
    fn programs_say_what_they_said() {
        let words = |fields: &str| program_words(&notification(fields), "2: claude".into());
        // without a title, what it said is the title, and the pane the body,
        // as a bell's is
        assert_eq!(words(r#","body":"Build is green""#), ("Build is green".into(), "2: claude".into()));
        assert_eq!(
            words(r#","title":"Claude Code","body":"Needs your permission""#),
            ("Claude Code".into(), "Needs your permission".into())
        );
        assert_eq!(words(""), ("2: claude".into(), String::new()));
        assert_eq!(words(r#","title":"","body":"""#), ("2: claude".into(), String::new()));
    }
}
