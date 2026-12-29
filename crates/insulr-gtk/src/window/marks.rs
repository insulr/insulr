//! Marks for what agents in terminals say they're doing (see
//! `crate::agents`), for progress programs report and for output out of
//! sight, drawn with `crate::cue`: on the panes that show them, and on
//! their tabs and workspaces as tallies of their panes' states, with a
//! desktop notification when an agent needs a person. Where they show and
//! where what an agent said shows are its profile's preferences
//! (`settings::AgentSettings`). A pane whose agent says what it's doing
//! gets these in place of the marks for new output, which an agent's
//! spinner would set off all the time. A program out of sight that reads a
//! line without showing it, as a password prompt does, marks its pane as
//! a blocked agent does, and clicking the mark in its header types a
//! secret.
//!
//! The frame of a pane says only where the focus is. A pane whose agent
//! needs you or failed has a band across its header in the state's color
//! instead, which sweeps across once as it starts to wait.

use insulr_core::agents::{self as states, AgentState};

use super::*;
use crate::agents;
use crate::cue::{self, Cue, Kind, Summary};
use crate::data::Key;
use crate::history::Kind as History;
use crate::i18n::gettext;
use crate::settings::AgentSettings;

/// The states a pane's class says, for its header's band.
const BANDED: [&str; 3] = [states::BLOCKED, states::ERROR, states::DONE];

/// The class of `widget` that says what its agent is doing, as `state`
/// says now.
fn set_agent_class(widget: &gtk::Widget, state: Option<&str>) {
    let wanted = state.filter(|state| BANDED.contains(state)).map(agents::class);
    for state in BANDED {
        let class = agents::class(state);
        if Some(&class) != wanted.as_ref() {
            widget.remove_css_class(&class);
        }
    }
    if let Some(class) = wanted {
        widget.add_css_class(&class);
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// The state among `leaves`' agents that most needs a person, with the
/// pane it's in: one that needs you, failed or is done.
fn most_urgent_pane(leaves: &[gtk::Widget]) -> Option<(gtk::Widget, AgentState)> {
    leaves
        .iter()
        .filter_map(|leaf| Some((leaf.clone(), agents::shown_of(leaf)?)))
        .filter(|(_, state)| BANDED.contains(&state.state.as_str()) || state.state == states::WORKING)
        .min_by_key(|(_, state)| states::rank(&state.state))
}

/// What hovering over what the agent in the pane `leaf` said shows, away
/// from the pane: which pane it's in, as a program in another pane could
/// say anything, then all it said.
pub(super) fn from_pane(leaf: &gtk::Widget, state: &AgentState) -> String {
    // Translators: Before what an agent said. {pane} is a pane's number and
    // title, such as "2: zsh".
    format!("{}\n{}", gettext!("From pane {pane}", pane = notify::pane_label(leaf)), agents::describe(state))
}

/// A pane's class while its header has a band in its state's color.
const BAND: &str = "agent-band";
/// A header's class while its band sweeps across, as its pane starts to
/// wait.
const SWEEP: &str = "band-sweep";
const SWEEP_FOR: std::time::Duration = std::time::Duration::from_millis(900);
/// On a pane: its header's mark takes clicks, for a password prompt.
const CLICKS: Key<bool> = Key::new("insulr-mark-clicks");
/// The class that colors what an agent said by its state.
const SAID_CLASSES: [&str; 2] = ["said-blocked", "said-error"];

/// Shows on the pane `leaf` itself what its agent is doing, `state` as
/// `look` shows it: the mark in its header, its band, what it said in
/// place of where it runs, and how long it has waited. The storybook calls
/// it with canned states.
pub(crate) fn show_in_pane(leaf: &gtk::Widget, state: Option<&AgentState>, look: &AgentSettings) {
    let was_waiting = leaf.has_css_class(&agents::class(states::BLOCKED));
    set_agent_class(leaf, state.map(|state| state.state.as_str()));
    set_class(leaf, BAND, look.header_tint);
    let waiting = state.is_some_and(|state| state.state == states::BLOCKED);
    if waiting && !was_waiting && look.header_tint && crate::look::animates(leaf) && leaf.is_mapped() {
        sweep(leaf);
    }
    show_pane_mark(leaf, look);
    let described = state.map(agents::describe).unwrap_or_default();
    let said = state.filter(|_| look.said_in_pane).and_then(|state| agents::said(state, look));
    if let Some(label) = panes::header_widget::<gtk::Label>(leaf, "pane-said") {
        label.set_visible(said.is_some());
        label.set_label(said.as_deref().unwrap_or_default());
        label.set_tooltip_text(Some(&described));
        let class = match state.map(|state| state.state.as_str()) {
            Some(states::BLOCKED) => Some(SAID_CLASSES[0]),
            Some(states::ERROR) => Some(SAID_CLASSES[1]),
            _ => None,
        };
        for old in SAID_CLASSES {
            set_class(&label, old, Some(old) == class);
        }
    }
    panes::set_saying(leaf, said.is_some());
}

/// Has the header of `leaf` sweep its band across once.
fn sweep(leaf: &gtk::Widget) {
    let Some(header) = panes::header_widget::<gtk::Widget>(leaf, "pane-header") else { return };
    header.remove_css_class(SWEEP);
    header.add_css_class(SWEEP);
    let header = header.downgrade();
    glib::timeout_add_local_once(SWEEP_FOR, move || {
        if let Some(header) = header.upgrade() {
            header.remove_css_class(SWEEP);
        }
    });
}

/// Shows in the header of the pane `leaf` the mark for what its agent is
/// doing, or else for the progress its program reports, as `look` says.
fn show_pane_mark(leaf: &gtk::Widget, look: &AgentSettings) {
    let Some(mark) = panes::header_widget::<cue::StateMark>(leaf, "pane-mark") else { return };
    // While its header lists its stack's panes as tabs, those show each
    // one's state, and how long it has waited.
    let tabbed = panes::tabs_in_header(leaf);
    let shown = cue::of_pane(leaf, false)
        .filter(|cue| look.pane_header || matches!(cue, Cue::Progress(..)))
        .filter(|_| !tabbed);
    mark.set_cue(shown);
    if let Some(age) = panes::header_widget::<gtk::Label>(leaf, "pane-age") {
        cue::show_age(&age, cue::waiting_since(leaf).filter(|_| !tabbed));
    }
    let state = agents::shown_of(leaf);
    let hidden_input = state.as_ref().is_some_and(agents::is_hidden_input);
    let tooltip = match (&state, shown) {
        (Some(state), _) if hidden_input => {
            // Translators: {state} is such as "Asks for a password".
            gettext!("{state}. Click to type a secret", state = agents::describe(state))
        }
        (Some(state), Some(Cue::Idle | Cue::Working | Cue::Blocked(_) | Cue::Error | Cue::Done)) => {
            agents::describe(state)
        }
        (_, Some(Cue::Progress(Some(fraction), _))) => {
            gettext!("The program is {percent}% done", percent = (fraction * 100.0).round())
        }
        (_, Some(Cue::Progress(None, _))) => gettext("The program reports progress"),
        (_, Some(cue)) => cue.words(),
        (_, None) => String::new(),
    };
    mark.set_tooltip_text(Some(&tooltip));
    panes::name_aloud(leaf);
    mark.set_cursor_from_name(hidden_input.then_some("pointer"));
    // On a password prompt's mark, a click picks a secret to type there.
    if !CLICKS.is_set(leaf) {
        CLICKS.set(leaf, true);
        let click = gtk::GestureClick::new();
        click.connect_released(glib::clone!(
            #[weak]
            leaf,
            move |click, _, _, _| {
                if agents::shown_of(&leaf).is_some_and(|state| agents::is_hidden_input(&state)) {
                    click.set_state(gtk::EventSequenceState::Claimed);
                    terminal::activate(&leaf, "type-secret");
                }
            }
        ));
        mark.add_controller(click);
    }
}

/// On a tab: the tally of its panes' states, what its rows show of what
/// the agent among them that most needs a person said, and the rows.
const SUMMARY: Key<Summary> = Key::new("insulr-tab-summary");
const SAID: Key<TabSaid> = Key::new("insulr-tab-said");
const ROWS: Key<Vec<RowParts>> = Key::new("insulr-tab-rows");

/// What a tab's rows say an agent in it said: the words, what hovering
/// shows, and its state.
#[derive(Clone, Default)]
pub(crate) struct TabSaid {
    pub said: String,
    pub described: String,
    pub state: String,
}

/// A tab's row's parts that show its panes' states (see `attach_tab_row`).
type RowParts =
    (glib::WeakRef<gtk::Label>, glib::WeakRef<gtk::Box>, glib::WeakRef<gtk::Box>, glib::WeakRef<gtk::Label>);

/// `summary` without what agents say, as where the preferences show no
/// agents' marks.
pub(super) fn without_agents(summary: &Summary) -> Summary {
    let mut kept = Summary::default();
    for kind in [Kind::New, Kind::Progress] {
        for _ in 0..summary.count(kind) {
            kept.add(summary.cue(kind), None);
        }
    }
    kept
}

/// Marks the tab whose root is `root` with what its panes are doing: the
/// tally its rows in the tab sidebar show, its indicator and spinner in
/// the tab bar, what the agent that most needs a person said, and the
/// marks on its panes' headers, stacks' tabs and maximize pill.
pub(super) fn mark_tab(root: &gtk::Widget) {
    // The storybook's tabs show what it gives them.
    if super::storybook::running() {
        return;
    }
    let leaves = panes::every(root);
    let look = agents::look_of(root);
    for leaf in &leaves {
        show_pane_mark(leaf, &look);
    }
    panes::show_hidden_cues(root);
    crate::strip::redraw_marks(root);
    let page = page_of_root(root).map(|(_, page)| page);
    let Some(page) = page else { return };
    let all = Summary::of(&leaves, true);
    let summary = if look.tab { all.clone() } else { without_agents(&all) };
    let said = most_urgent_pane(&leaves)
        .filter(|_| look.said_in_tab)
        .and_then(|(_, state)| {
            let said = agents::said(&state, &look)?;
            Some(TabSaid { said, described: agents::describe(&state), state: state.state.clone() })
        })
        .unwrap_or_default();
    show_tab_summary(&page, &summary, said);
    let indeterminate =
        matches!(summary.cue(Kind::Progress), Cue::Progress(None, _)) && summary.count(Kind::Progress) > 0;
    page.set_loading(summary.count(Kind::Working) > 0 || indeterminate);
    if let Some(root) = root.downcast_ref::<gtk::Box>() {
        show_tab_indicator(root);
    }
    if let Some(active) = active_of(root) {
        let title = tab_title(&page, &active);
        if tabtitle::of(&page) != title {
            tabtitle::set(&page, title);
        }
    }
}

/// Shows `summary` and `said` on the rows of the tab `page`, as a tab's
/// panes have them, and keeps them for rows made later. The storybook calls
/// it with canned ones.
pub(crate) fn show_tab_summary(page: &adw::TabPage, summary: &Summary, said: TabSaid) {
    SUMMARY.set(page, summary.clone());
    SAID.set(page, said);
    show_on_rows(page);
    show_tab_tooltip(page);
}

/// On a tab: its tooltip in the tab bar follows its title.
const TOOLTIP_FOLLOWS: Key<bool> = Key::new("insulr-tab-tooltip-follows");

/// Has the tab bar show, while the pointer is on the tab `page`, its whole
/// name, its workspace and its panes' states, as they are now, and again
/// as its name changes.
fn show_tab_tooltip(page: &adw::TabPage) {
    let shown = |page: &adw::TabPage| page.set_tooltip(&hover::tab_markup(page, &tab_summary(page), &tab_said(page)));
    shown(page);
    if !TOOLTIP_FOLLOWS.is_set(page) {
        TOOLTIP_FOLLOWS.set(page, true);
        page.connect_title_notify(shown);
    }
}

fn tab_summary(page: &adw::TabPage) -> Summary {
    SUMMARY.get(page).unwrap_or_default()
}

fn tab_said(page: &adw::TabPage) -> TabSaid {
    SAID.get(page).unwrap_or_default()
}

/// Has a row of the tab `page` show its panes' states from now on: in
/// bold `name`, followed by `new`, while one has new output, the tally in
/// `tally`, and in `said` what its agent said.
pub fn attach_tab_row(page: &adw::TabPage, name: &gtk::Label, new: &gtk::Box, tally: &gtk::Box, said: &gtk::Label) {
    let mut rows: Vec<RowParts> = ROWS.take(page).unwrap_or_default();
    rows.retain(|(name, ..)| name.upgrade().is_some());
    rows.push((name.downgrade(), new.downgrade(), tally.downgrade(), said.downgrade()));
    ROWS.set(page, rows);
    show_on_rows(page);
}

/// Shows on the rows of the tab `page` what it has of its panes' states.
pub fn show_on_rows(page: &adw::TabPage) {
    let summary = tab_summary(page);
    // In bold as its tally has NEW, or for a browser's tab, which has none,
    // while it needs attention.
    let tallied = SUMMARY.is_set(page);
    let unseen = if tallied { summary.count(Kind::New) > 0 } else { page.needs_attention() };
    let said = tab_said(page);
    let rows: Vec<RowParts> = ROWS.get(page).unwrap_or_default();
    for (name, new, tally, said_label) in rows {
        let (Some(name), Some(new), Some(tally), Some(said_label)) =
            (name.upgrade(), new.upgrade(), tally.upgrade(), said_label.upgrade())
        else {
            continue;
        };
        set_class(&name, "cue-unseen", unseen);
        cue::show_new_tag(&new, if unseen { summary.count(Kind::New).max(1) } else { 0 });
        cue::show_tally(&tally, &summary, cue::Style::Row);
        said_label.set_label(&said.said);
        said_label.set_visible(!said.said.is_empty());
        set_class(&said_label, SAID_CLASSES[0], said.state == states::BLOCKED);
        set_class(&said_label, SAID_CLASSES[1], said.state == states::ERROR);
    }
}

/// What the agent among the tab `page`'s panes that most needs a person
/// said, for its title, when the preferences of `active`, its active
/// pane, put it in its tab and the tab is in the tab bar. In the tab
/// sidebar it has a line of its own.
pub(super) fn said_in_tab_title(page: &adw::TabPage, active: &gtk::Widget) -> Option<String> {
    let look = agents::look_of(active);
    let in_bar = Shared::get().app_of(active).is_some_and(|app| !app.window_layout.borrow().tab_sidebar());
    if !look.said_in_tab || !in_bar {
        return None;
    }
    let (_, state) = most_urgent_pane(&panes::every(&page.child()))?;
    agents::said(&state, &look)
}

/// On a tab: the mark its indicator in the tab bar shows, as a key, while
/// it shows one of the tally's.
const INDICATOR: Key<String> = Key::new("insulr-tab-indicator");

/// Whether the indicator of the tab `page` is the mark of its panes'
/// state, which its row in the tab sidebar shows in its tally.
pub fn indicator_is_cue(page: &adw::TabPage) -> bool {
    INDICATOR.is_set(page)
}

/// Shows the tab whose root is `root` in the tab bar: while one of its
/// panes is maximized, with the indicator that restores the others, else
/// with the mark of its panes' state that most needs a person, of those
/// the tab bar has no other way to show: the spinner shows working and the
/// line under the tab new output. Hovering over it lists every state.
pub(super) fn show_tab_indicator(root: &gtk::Box) {
    let Some((_, page)) = page_of_root(root.upcast_ref()) else { return };
    let maximized = root.has_css_class(panes::MAXIMIZED);
    show_indicator(&page, &tab_summary(&page), &tab_said(&page), maximized, root.upcast_ref());
}

/// Shows `summary` and `said` in the indicator of the tab `page` in the tab
/// bar, drawn in the colors of the window `within` is in, or with
/// `maximized` the indicator that restores the panes a maximized one
/// hides. The storybook calls it with canned ones.
pub(super) fn show_indicator(
    page: &adw::TabPage,
    summary: &Summary,
    said: &TabSaid,
    maximized: bool,
    within: &gtk::Widget,
) {
    let shown = [Kind::Blocked, Kind::Error, Kind::Done, Kind::Progress]
        .into_iter()
        .find(|kind| summary.count(*kind) > 0)
        .map(|kind| summary.cue(kind));
    // A picture, drawn in the colors the window has now, and again once
    // those change.
    let colors = format!("{:?} {}", cue::Palette::of(within), within.color());
    let key = shown.map(|cue| format!("{cue:?} {colors}"));
    let mut tooltip = summary.describe(true);
    if !said.described.is_empty() {
        tooltip = if tooltip.is_empty() { said.described.clone() } else { format!("{tooltip}\n{}", said.described) };
    }
    page.set_indicator_activatable(maximized);
    if maximized {
        INDICATOR.remove(page);
        page.set_indicator_icon(Some(&gio::ThemedIcon::new("view-restore-symbolic")));
        page.set_indicator_tooltip(&gettext("A pane is maximized. Show the others"));
        return;
    }
    let now = INDICATOR.get(page);
    if now != key || (now.is_none() && page.indicator_icon().is_some()) {
        let scale = within.scale_factor().max(1);
        let icon = shown.and_then(|cue| cue::texture(within, cue, 16, scale));
        match (&key, icon) {
            (Some(key), Some(icon)) => {
                INDICATOR.set(page, key.clone());
                page.set_indicator_icon(Some(&icon));
            }
            _ => {
                INDICATOR.remove(page);
                page.set_indicator_icon(gio::Icon::NONE);
            }
        }
    }
    if page.indicator_tooltip() != tooltip {
        page.set_indicator_tooltip(&tooltip);
    }
}

impl Shared {
    /// Takes in what insulrd says agents are doing, marks it in every
    /// window, and says so on the desktop when one needs a person.
    pub(super) fn on_agents(&self, change: agents::Change) {
        // What every agent is doing, on connecting, isn't news.
        let news = !matches!(change, agents::Change::All(..));
        for (terminal, was) in agents::take(change) {
            let shown: Vec<(Rc<App>, gtk::Widget)> = self
                .windows()
                .into_iter()
                .flat_map(|app| app.showing(&terminal).into_iter().map(move |leaf| (app.clone(), leaf)))
                .collect();
            let seen = shown.iter().any(|(_, leaf)| agents::in_sight(leaf));
            // A password prompt that comes up in front of you is yours to
            // answer, and marks nothing.
            if seen && !was.reading {
                agents::hidden_seen(&terminal);
            }
            let mut told = !news;
            for (app, leaf) in &shown {
                app.mark_agent(leaf);
                if !told {
                    let look = agents::look_of(leaf);
                    let before = agents::marked(was.agent.clone(), was.hidden.clone(), &look);
                    told = alert(leaf, before.as_ref(), agents::marked_now(&terminal, &look).as_ref());
                }
            }
            let now = agents::state_of(&terminal);
            let attended: Vec<&gtk::Widget> =
                shown.iter().map(|(_, leaf)| leaf).filter(|leaf| agents::attended(leaf)).collect();
            match now.as_ref().filter(|_| !attended.is_empty()) {
                Some(now) if now.state == states::DONE => agents::seen(terminal),
                // In the pane you're in, it never joins the queue.
                Some(now) if now.state == states::ERROR => agents::seen_failed(&terminal, now),
                _ => continue,
            }
            // What was said of it has been read too.
            for leaf in attended {
                notify::withdraw(leaf);
            }
        }
        crate::queue::changed();
    }
}

/// What `App::agent_in_header` says of the agent there that needs a person.
#[derive(Default)]
pub(super) struct AgentInHeader {
    /// What it said, under the workspace's name.
    pub said: Option<String>,
    /// What hovering over that shows.
    pub from: Option<String>,
    /// A word or two for its state, after the window's name.
    pub words: Option<String>,
}

/// The shortest time between two of a pane's alerts that show or sound:
/// an agent can change its state as fast as it writes.
const ALERT_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

thread_local! {
    /// When each pane, by its number, last alerted.
    static ALERTED: RefCell<HashMap<u64, std::time::Instant>> = RefCell::default();
}

/// Whether the pane `leaf` alerted less than `ALERT_EVERY` ago. If not,
/// it's alerting now.
fn alerted_lately(leaf: &gtk::Widget) -> bool {
    let Some(id) = panes::id(leaf) else { return false };
    let now = std::time::Instant::now();
    ALERTED.with_borrow_mut(|alerted| {
        alerted.retain(|_, at| now.duration_since(*at) < ALERT_EVERY);
        let lately = alerted.contains_key(&id);
        if !lately {
            alerted.insert(id, now);
        }
        lately
    })
}

/// Says on the desktop that the agent in the pane `leaf` needs a person, as
/// its state going from `was` to `now` says and its profile's preferences
/// allow: once it's blocked, whether or not its pane is in sight, and once
/// it's done or has failed while out of sight, with the alert sound if they
/// say so. Done or failed in sight, only a screen reader says it, unless a
/// person is at the pane. A state they don't show says nothing. A pane that
/// alerted a moment ago only has it kept in the history. Says whether that
/// was for this pane to say, whatever was said.
fn alert(leaf: &gtk::Widget, was: Option<&AgentState>, now: Option<&AgentState>) -> bool {
    let Some(now) = now else { return false };
    let before = was.map(|was| (was.state.as_str(), was.waiting_for.as_deref()));
    if before == Some((now.state.as_str(), now.waiting_for.as_deref())) {
        return false;
    }
    let look = agents::look_of(leaf);
    if !look.enabled || !look.marks(&now.state) {
        return true;
    }
    let pane = notify::pane_label(leaf);
    let out_of_sight = notify::out_of_sight(leaf);
    let (kind, title, notified, sound) = match now.state.as_str() {
        states::BLOCKED => {
            (History::Blocked, gettext!("{pane} needs you", pane), look.notify_blocked, look.sound_blocked)
        }
        states::ERROR => (History::AgentFailed, gettext!("{pane} failed", pane), look.notify_done, look.sound_done),
        states::DONE => (History::Done, gettext!("{pane} is done", pane), look.notify_done, look.sound_done),
        _ => return false,
    };
    if !notified {
        return true;
    }
    if now.state != states::BLOCKED && !out_of_sight {
        // Its mark says so to whoever sees it.
        if !agents::attended(leaf) {
            crate::a11y::say(leaf, &format!("{title}\n{}", agents::describe(now)));
        }
        return true;
    }
    if alerted_lately(leaf) {
        notify::keep(leaf, kind, &title, &agents::describe(now));
        return true;
    }
    notify::send(leaf, kind, &title, &agents::describe(now));
    if sound && let Some(display) = gdk::Display::default() {
        display.beep();
    }
    true
}

/// Marks the pane `leaf` with what its agent is doing.
pub(super) fn mark_pane(leaf: &gtk::Widget) {
    let look = agents::look_of(leaf);
    let state = agents::shown_of(leaf);
    show_in_pane(leaf, state.as_ref(), &look);
    // For names with `${agent_state}` or `${agent_said}` in them.
    terminal::retitle(leaf);
    // What it shows now is no longer new.
    if state.is_some() && panes::is_unseen(leaf) {
        panes::mark_seen(leaf);
    }
}

impl App {
    /// This window's panes that show terminal `id`.
    fn showing(&self, id: &str) -> Vec<gtk::Widget> {
        let views = self.views.borrow();
        views
            .values()
            .flat_map(|v| (0..v.tabs.n_pages()).flat_map(|i| panes::every(&v.tabs.nth_page(i).child())))
            .filter(|leaf| crate::events::terminal_of(leaf).as_deref() == Some(id))
            .collect()
    }

    /// Marks the pane `leaf` with what its agent is doing, and its tab and
    /// workspace with the tally of theirs.
    pub(super) fn mark_agent(&self, leaf: &gtk::Widget) {
        mark_pane(leaf);
        if let Some(root) = panes::root_of(leaf) {
            mark_tab(&root);
        }
        if let Some(view) = panes::view_of(leaf) {
            self.mark_workspace(&view);
        }
    }

    /// The panes of view `view`.
    pub(super) fn view_leaves(&self, view: &str) -> Vec<gtk::Widget> {
        match self.views.borrow().get(view) {
            Some(v) => (0..v.tabs.n_pages()).flat_map(|i| panes::every(&v.tabs.nth_page(i).child())).collect(),
            None => Vec::new(),
        }
    }

    /// What among view `view`'s agents most needs a person, and its pane.
    pub(super) fn view_agent(&self, view: &str) -> Option<(gtk::Widget, AgentState)> {
        most_urgent_pane(&self.view_leaves(view))
    }

    /// The tally of view `view`'s panes for its rows in the sidebars, as
    /// `look` shows it: their output out of sight while the view hasn't
    /// been shown since.
    pub(super) fn view_summary(&self, view: &str, look: &AgentSettings) -> Summary {
        let leaves = self.view_leaves(view);
        let mut summary = Summary::of(&leaves, false);
        if !look.workspace_mark {
            summary = without_agents(&summary);
        }
        if self.activity.borrow().contains(view) {
            let unseen = leaves.iter().filter(|leaf| panes::is_unseen(leaf)).count();
            summary.add_many(Kind::New, unseen.max(1));
        }
        summary
    }

    /// Marks view `view`'s rows in the sidebars with the tally of its
    /// panes' states, and shows what the agent that most needs a person
    /// said under the workspace's name, as the preferences say, else the
    /// latest notification there not read yet, when they say that.
    pub(super) fn mark_workspace(&self, view: &str) {
        let look = self.view_profile_of(view).settings.borrow().agents.clone();
        let summary = self.view_summary(view, &look);
        if self.current.borrow().as_deref() == Some(view) {
            self.update_header();
        }
        if is_host(view) {
            if *view == host_key(&self.profile_id()) {
                show_row_cues(&self.host_cues, &summary, None);
            }
            return;
        }
        let (leaf, most) = self.view_agent(view).unzip();
        let described = leaf.as_ref().zip(most.as_ref()).map(|(leaf, most)| from_pane(leaf, most)).unwrap_or_default();
        let said = most.as_ref().filter(|_| look.said_under_workspace).and_then(|most| agents::said(most, &look));
        let under = self.view_profile_of(view).settings.borrow().notifications.under_workspace;
        let unread = if said.is_some() || !under { None } else { super::history::unread_in(view) };
        let line = match (&said, &unread) {
            (Some(said), _) => Some(RowLine {
                text: said.clone(),
                full: described.clone(),
                class: most.as_ref().and_then(|most| match most.state.as_str() {
                    states::BLOCKED => Some(SAID_CLASSES[0]),
                    states::ERROR => Some(SAID_CLASSES[1]),
                    _ => None,
                }),
            }),
            (None, Some((title, full))) => {
                Some(RowLine { text: title.clone(), full: full.clone(), class: Some("workspace-unread") })
            }
            (None, None) => None,
        };
        let marked = summary.most_urgent().is_some() || line.is_some();
        let mut changed = false;
        for row in self.workspace_rows.borrow().iter().filter(|row| row.name == view) {
            show_row_cues(&row.cues, &summary, Some(line.clone()));
            changed |= row.marked.replace(marked) != marked;
        }
        // With something to say, it's no longer folded away.
        if changed {
            self.show_folds();
        }
    }

    /// While view `view` is shown and an agent there needs a person, what
    /// the header bar says under the workspace's name, what hovering over
    /// that shows, and what the window is called after it, as the
    /// preferences say.
    pub(super) fn agent_in_header(&self, view: &str) -> AgentInHeader {
        let look = self.view_profile_of(view).settings.borrow().agents.clone();
        let Some((leaf, most)) = self.view_agent(view) else { return AgentInHeader::default() };
        let said = agents::said(&most, &look).filter(|_| look.said_in_header_bar);
        AgentInHeader {
            from: said.as_ref().map(|_| from_pane(&leaf, &most)),
            said,
            words: look.window_title.then(|| agents::words(&most.state).get()),
        }
    }

    /// Marks every pane, tab and workspace of this window again, in the
    /// marks' colors, as when the preferences for them change.
    pub(super) fn mark_agents(&self) {
        self.restyle();
        let roots: Vec<(String, gtk::Widget)> = self
            .views
            .borrow()
            .iter()
            .flat_map(|(view, v)| (0..v.tabs.n_pages()).map(|i| (view.clone(), v.tabs.nth_page(i).child())))
            .collect();
        for (_, root) in &roots {
            for leaf in panes::every(root) {
                let look = agents::look_of(&leaf);
                show_in_pane(&leaf, agents::shown_of(&leaf).as_ref(), &look);
                terminal::retitle(&leaf);
            }
            mark_tab(root);
        }
        let views: HashSet<&String> = roots.iter().map(|(view, _)| view).collect();
        for view in views {
            self.mark_workspace(view);
        }
        self.update_header();
    }

    /// Draws again the marks of this window's tabs in the tab bar, in the
    /// colors the style has now.
    pub(super) fn show_tab_indicators(&self) {
        let roots: Vec<gtk::Box> = self
            .views
            .borrow()
            .values()
            .flat_map(|v| (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i).child()))
            .filter_map(|root| root.downcast().ok())
            .collect();
        for root in &roots {
            show_tab_indicator(root);
        }
    }

    /// Tells insulrd of the agents that were done in this window's pane in
    /// use, as the window comes into use: someone has seen it.
    pub(super) fn seen_in_sight(&self) {
        for leaf in self
            .views
            .borrow()
            .values()
            .flat_map(|v| v.tabs.selected_page().map(|page| panes::every(&page.child())).unwrap_or_default())
        {
            agents::seen_if_done(&leaf);
        }
    }
}

/// The line under a workspace's name: what its agent said, or its latest
/// notification not read yet, with what hovering over it shows and the
/// class that colors it.
#[derive(Clone)]
pub(super) struct RowLine {
    pub text: String,
    pub full: String,
    pub class: Option<&'static str>,
}

/// The parts of a sidebar row that show its view's panes' states: its
/// name, bold while one has new output, the tally at the end of its line,
/// the line under it, and on the corner of its face in the compact
/// sidebar the mark that most needs a person.
#[derive(Clone)]
pub(super) struct RowCues {
    pub name: gtk::Label,
    pub new: gtk::Box,
    pub tally: gtk::Box,
    pub said: Option<gtk::Label>,
    pub corner: cue::StateMark,
}

impl RowCues {
    pub fn new(name: &gtk::Label, said: Option<&gtk::Label>) -> RowCues {
        RowCues {
            name: name.clone(),
            new: cue::new_tag(),
            tally: cue::new_tally(),
            said: said.cloned(),
            corner: cue::StateMark::small(),
        }
    }

    /// `face` with the corner mark over its top corner, out of the way of
    /// its size.
    pub fn cornered(&self, face: &impl IsA<gtk::Widget>) -> gtk::Overlay {
        let overlay = gtk::Overlay::builder().child(face).valign(gtk::Align::Center).build();
        let corner = gtk::Box::builder().can_target(false).css_classes(["cue-corner"]).build();
        corner.append(&self.corner);
        overlay.add_overlay(&corner);
        overlay.connect_get_child_position(|overlay, corner| {
            let (_, size) = corner.preferred_size();
            let (width, height) = (size.width(), size.height());
            if width == 0 {
                return Some(gtk::gdk::Rectangle::new(0, 0, 0, 0));
            }
            Some(gtk::gdk::Rectangle::new(overlay.width() - 5, -height / 2 - 1, width, height))
        });
        overlay
    }
}

/// On the line under a sidebar row's name: all of what it cuts short, which
/// hovering over the row shows (see `hover`).
const LINE_FULL: Key<String> = Key::new("insulr-row-line-full");

/// What the line under a workspace's name in `cues` says in full, while it
/// says something.
pub(super) fn row_line(cues: &RowCues) -> Option<String> {
    let label = cues.said.as_ref().filter(|label| label.is_visible())?;
    LINE_FULL.get(label)
}

/// Shows `summary` in a sidebar row's `cues`, and `line` under its name
/// where it has a line for it. The storybook calls it with canned ones.
pub(super) fn show_row_cues(cues: &RowCues, summary: &Summary, line: Option<Option<RowLine>>) {
    set_class(&cues.name, "cue-unseen", summary.count(Kind::New) > 0);
    cue::show_new_tag(&cues.new, summary.count(Kind::New));
    cue::show_tally(&cues.tally, summary, cue::Style::Row);
    let most = summary.most_urgent();
    cues.corner.set_cue(most);
    if let Some(corner) = cues.corner.parent() {
        corner.set_visible(most.is_some());
    }
    let (Some(label), Some(line)) = (&cues.said, line) else { return };
    label.set_visible(line.is_some());
    for class in SAID_CLASSES.into_iter().chain(["workspace-unread"]) {
        set_class(label, class, line.as_ref().and_then(|l| l.class) == Some(class));
    }
    if let Some(line) = line {
        label.set_label(&line.text);
        LINE_FULL.set(label, line.full);
    }
}
