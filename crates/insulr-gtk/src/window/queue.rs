//! The queue of panes that want a person (`crate::queue`) in the windows:
//! the count in the header bar, the list it opens, which shares its dialog
//! with the notification history's (`history`), each profile's count in
//! the profile menu and switcher, and Ctrl+Alt+N going through it. The
//! queue is a profile's, from the panes of its Host and workspaces in
//! every window.

use insulr_core::agents::{self as states, AgentState};
use insulr_core::printed::{Stdout, Table};

use super::*;
use crate::agents;
use crate::cue::{self, Cue, Kind, Need, Summary};
use crate::i18n::{self, Said, gettext, gettext_noop, ngettext, pgettext};
use crate::palette::{Entry, Mark};
use crate::queue::{self, Place};
use crate::settings::QueueCount;

/// A pane in the queue, or with an agent, as the windows show it.
struct Found {
    key: String,
    /// The terminal it shows, if it shows one.
    terminal: Option<String>,
    /// Its place in the queue, if something puts it there.
    place: Option<Place>,
    /// What its agent is doing, as its profile's preferences show it.
    agent: Option<AgentState>,
    /// The panes that show it: in the window asked about first, then in
    /// the others.
    leaves: Vec<gtk::Widget>,
    /// The first one's window, workspace and tab.
    app: Rc<App>,
    view: String,
    tab: Said,
}

impl Found {
    /// The pane `leaf`, in `app`'s view `view`, if it's in the queue or has
    /// an agent. New output puts it in the queue only while its profile's
    /// preferences say so.
    fn of(leaf: gtk::Widget, app: &Rc<App>, view: &str) -> Option<Found> {
        let terminal = crate::events::terminal_of(&leaf);
        let key = match &terminal {
            Some(id) => queue::terminal_key(id),
            None => queue::pane_key(panes::id(&leaf)?),
        };
        let agent = agents::shown_of(&leaf);
        let new_output = settings_of(&leaf).is_none_or(|settings| settings.borrow().queue.new_output);
        let unseen = panes::unseen_since(&leaf).filter(|_| new_output);
        let place = match (&agent, &terminal) {
            (Some(agent), Some(id)) => queue::agent_place(id, agent),
            (Some(_), None) => None,
            (None, _) => unseen.map(|since| Place { key: key.clone(), state: queue::NEW, since }),
        };
        if agent.is_none() && place.is_none() {
            return None;
        }
        let (app, view, tab) = (app.clone(), view.to_string(), super::tab_of(&leaf).unwrap_or_default());
        Some(Found { key, terminal, place, agent, leaves: vec![leaf], app, view, tab })
    }

    /// Its workspace, or Host, and its tab, as window `list` lists them.
    fn place_said(&self, list: &App) -> String {
        let view = list.listed_view(&self.view);
        if self.tab.shown.is_empty() { view } else { format!("{view} › {}", self.tab.shown) }
    }

    /// Where it is for a list in window `list`: `place_said`, and whether
    /// that's elsewhere or hidden.
    fn listed_place(&self, list: &Rc<App>) -> String {
        let place = self.place_said(list);
        let leaf = &self.leaves[0];
        let hidden = panes::root_of(leaf).is_none() && !self.app.peeks_new(leaf);
        match (hidden, Rc::ptr_eq(&self.app, list)) {
            (false, true) => place,
            (false, false) => gettext!("{place}, in another window", place),
            (true, true) => gettext!("{place}, hidden in a peek", place),
            (true, false) => gettext!("{place}, hidden in a peek in another window", place),
        }
    }

    /// Its state, as the queue or its agent has it.
    fn state(&self) -> &str {
        match (&self.place, &self.agent) {
            (Some(place), _) => place.state,
            (None, Some(agent)) => &agent.state,
            (None, None) => states::IDLE,
        }
    }

    /// The mark it has.
    fn cue(&self) -> Cue {
        match self.state() {
            states::BLOCKED => Cue::Blocked(self.agent.as_ref().map_or(Need::Other, Need::of)),
            states::ERROR => Cue::Error,
            states::DONE => Cue::Done,
            queue::NEW => Cue::New,
            states::WORKING => Cue::Working,
            _ => Cue::Idle,
        }
    }

    fn since(&self) -> u64 {
        match (&self.place, &self.agent) {
            (Some(place), _) => place.since,
            (None, Some(agent)) => agent.since,
            (None, None) => 0,
        }
    }
}

/// What a profile's queue has, and the agents of its panes that aren't
/// in it.
struct Queue {
    queued: Vec<Found>,
    others: Vec<Found>,
}

/// The windows' queue button, and the list it opens while that's open.
pub(super) struct QueueButton {
    pub(super) button: gtk::Button,
    /// Beside the bell, the tally of the panes in the queue and the agents
    /// at work, or with a plain count how many are in the queue; nothing
    /// while none wait and none work.
    tally: gtk::Box,
    count: gtk::Label,
    /// Holds them, sliding open beside the bell while they show anything,
    /// so that it's the bell alone while they don't.
    beside: gtk::Revealer,
    list: RefCell<Option<palette::Refill>>,
}

impl QueueButton {
    pub(super) fn new() -> QueueButton {
        let tally = cue::new_tally();
        // Its own tooltip says it all.
        tally.set_has_tooltip(false);
        let count = gtk::Label::builder()
            .css_classes(["cue-more", "numeric"])
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let shown = gtk::Box::builder().spacing(8).margin_start(8).build();
        shown.append(&tally);
        shown.append(&count);
        let beside = gtk::Revealer::builder()
            .child(&shown)
            .transition_type(gtk::RevealerTransitionType::SlideRight)
            .transition_duration(150)
            .build();
        let bell = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bell.append(&gtk::Image::from_icon_name(BELL_ICON));
        bell.append(&beside);
        let button = gtk::Button::builder().child(&bell).css_classes(["flat", "queue-button"]).build();
        crate::a11y::name(&button, &gettext("Queue"));
        // Hovering over it shows every state with its mark, then what its
        // tooltip says of the queue.
        button.connect_query_tooltip(glib::clone!(
            #[weak]
            tally,
            #[weak]
            beside,
            #[upgrade_or]
            false,
            move |button, _, _, _, tooltip| {
                let said = gtk::Label::builder()
                    .label(button.tooltip_text().unwrap_or_default())
                    .xalign(0.0)
                    .wrap(true)
                    .max_width_chars(60)
                    .build();
                let shown = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
                if let Some(summary) = cue::summary_of(&tally).filter(|_| beside.reveals_child()) {
                    shown.append(&cue::tally_tooltip(&summary, queue::now()));
                }
                shown.append(&said);
                tooltip.set_custom(Some(&shown));
                true
            }
        ));
        QueueButton { button, tally, count, beside, list: RefCell::default() }
    }

    /// Shows `summary`, as `count` says: a tally with a number after each
    /// mark, or a plain count of those waiting. The storybook calls it with
    /// canned ones.
    pub(super) fn show(&self, summary: &Summary, count: QueueCount) {
        let waiting =
            [Kind::Blocked, Kind::Error, Kind::Done, Kind::New].iter().map(|k| summary.count(*k)).sum::<usize>();
        let plain = count == QueueCount::Count;
        let busy = if plain { waiting > 0 } else { summary.busy() > 0 };
        // What slides away keeps showing what it showed as it goes.
        if busy {
            cue::show_tally(&self.tally, summary, cue::Style::Bell);
            self.tally.set_visible(!plain);
            self.count.set_visible(plain);
            self.count.set_label(&waiting.to_string());
        }
        self.beside.set_reveal_child(busy);
        if busy {
            self.button.add_css_class("busy");
        } else {
            self.button.remove_css_class("busy");
        }
        self.button.set_visible(count != QueueCount::Hidden);
    }
}

/// The queue listed in the sidebar, above the host usage, while the
/// window's layout says: the panes in it, then the agents at work in
/// panes that aren't, as the queue's list has them. Its heading opens
/// that list, and each row goes to its pane.
pub(super) struct SidebarQueue {
    pub(super) root: gtk::Box,
    heading: gtk::Button,
    /// The rows, which scroll past a height, and take none while the
    /// queue is empty.
    scrolled: gtk::ScrolledWindow,
    list: gtk::ListBox,
    empty: gtk::Label,
    /// What each row runs, in the rows' order.
    runs: RefCell<Vec<palette::Run>>,
    /// What the rows show but their ages, to make them afresh only when
    /// that changes, and each row's line with its workspace, tab and age.
    shown: RefCell<String>,
    lines: RefCell<Vec<(gtk::Label, String)>>,
}

impl SidebarQueue {
    pub(super) fn new() -> SidebarQueue {
        let heading = gtk::Label::builder()
            .label(gettext("Queue"))
            .xalign(0.0)
            .css_classes(["heading", "sidebar-heading"])
            .build();
        let empty = gtk::Label::builder()
            .label(gettext("No panes need attention"))
            .xalign(0.0)
            .css_classes(["caption", "dim-label", "sidebar-queue-empty"])
            .build();
        let top = gtk::Box::new(gtk::Orientation::Vertical, 0);
        top.append(&heading);
        top.append(&empty);
        let heading = gtk::Button::builder().child(&top).css_classes(["flat", "sidebar-queue-button"]).build();
        let list = gtk::ListBox::builder()
            .css_classes(["navigation-sidebar"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        crate::a11y::name(&list, &gettext("Queue"));
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(SIDEBAR_QUEUE_HEIGHT)
            .build();
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["sidebar-queue"])
            .visible(false)
            .build();
        root.append(&heading);
        root.append(&scrolled);
        SidebarQueue {
            root,
            heading,
            scrolled,
            list,
            empty,
            runs: RefCell::default(),
            shown: RefCell::default(),
            lines: RefCell::default(),
        }
    }
}

/// The most the queue in the sidebar takes of its height, in pixels,
/// before it scrolls.
const SIDEBAR_QUEUE_HEIGHT: i32 = 260;

/// The queue button's icon: a bell, Insulr's own, as icon themes draw
/// `preferences-system-notifications` as other things.
pub const BELL_ICON: &str = "insulr-bell-symbolic";
pub(super) const BELL_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M8 1C5.24 1 3 3.24 3 6v3.17l-1.55 2.07C.96 11.9 1.43 13 2.25 13h11.5c.82 0 1.29-1.1.8-1.76L13 9.17V6c0-2.76-2.24-5-5-5zm0 2c1.66 0 3 1.34 3 3v3.5c0 .22.07.43.2.6l.68.9H4.12l.68-.9c.13-.17.2-.38.2-.6V6c0-1.66 1.34-3 3-3z"/><path d="M6 14h4c0 1.1-.9 2-2 2s-2-.9-2-2z"/></g></svg>"##;

/// A pane's title as the queue lists it: one that's a path in the home
/// directory, as a terminal's is by default, from `~`.
fn from_home(title: &str) -> String {
    let home = glib::home_dir();
    match std::path::Path::new(title).strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => title.to_string(),
    }
}

/// What the panes `queued` wait for, as "1 needs you, 2 done".
fn waiting_for(queued: &[Found]) -> String {
    let said = |state: &str| {
        let n = queued.iter().filter(|f| f.state() == state).count();
        (n > 0).then(|| match state {
            states::BLOCKED => Kind::Blocked.counted(n),
            states::ERROR => Kind::Error.counted(n),
            states::DONE => Kind::Done.counted(n),
            // Translators: How many of the panes that wait for someone.
            _ => ngettext!("{n} with new output", "{n} with new output", n),
        })
    };
    let states = [states::BLOCKED, states::ERROR, states::DONE, queue::NEW];
    i18n::list(&states.into_iter().filter_map(said).collect::<Vec<_>>())
}

/// How many panes the queue has, with what they wait for, as `waiting_for`
/// says it.
pub(super) fn count_waiting(n: usize, states: &str) -> String {
    // Translators: {states} is such as "1 needs you, 2 done".
    ngettext!("{n} pane waiting: {states}", "{n} panes waiting: {states}", n, states)
}

/// A pane in a queue, as Insulr's icon in the tray lists it.
pub(super) struct Waiting {
    pub(super) title: String,
    /// Its workspace and tab, and its profile's name where there are others.
    pub(super) place: String,
    /// What it waits for, as "needs you".
    pub(super) state: String,
    pub(super) go: Rc<dyn Fn()>,
}

impl Shared {
    /// The queue of `profiles`, with `first`'s panes first, and their
    /// other agents: each terminal once, as the first pane found showing
    /// it.
    fn queue_of(&self, profiles: &[String], first: &Rc<App>) -> Queue {
        let others = self.windows().into_iter().filter(|app| !Rc::ptr_eq(app, first));
        let mut found: Vec<Found> = Vec::new();
        for app in std::iter::once(first.clone()).chain(others) {
            let views = profiles
                .iter()
                .flat_map(|profile| std::iter::once(host_key(profile)).chain(app.workspace_order(profile)));
            for view in views {
                let roots: Vec<gtk::Widget> = match app.views.borrow().get(&view) {
                    Some(v) => (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i).child()).collect(),
                    None => continue,
                };
                let mut leaves: Vec<gtk::Widget> =
                    roots.iter().flat_map(|root| numbered(root).into_iter().map(|(_, leaf)| leaf)).collect();
                let peeks = app.peeks().into_iter().filter(|peek| peek.view == view);
                leaves.extend(peeks.flat_map(|peek| panes::every(&peek.holder)));
                for leaf in leaves {
                    let Some(mut one) = Found::of(leaf, &app, &view) else { continue };
                    match found.iter_mut().find(|f| f.key == one.key) {
                        Some(same) => same.leaves.append(&mut one.leaves),
                        None => found.push(one),
                    }
                }
            }
        }
        let (mut queued, mut others): (Vec<Found>, Vec<Found>) =
            found.into_iter().partition(|f| f.place.as_ref().is_some_and(|place| !queue::is_aside(place)));
        queue::sort(&mut queued, |f| f.place.as_ref());
        others.retain(|f| f.agent.is_some());
        others.sort_by_key(|f| (states::rank(f.state()), f.since()));
        Queue { queued, others }
    }

    /// Shows what's in the queues now: each window's count, the profiles'
    /// counts in their menus, and the list where one is open.
    fn queue_changed(&self) {
        let windows = self.windows();
        let Some(first) = windows.first() else { return };
        let mut profiles: Vec<String> = self.status.borrow().profiles.iter().map(|p| p.id.clone()).collect();
        for app in &windows {
            if !profiles.contains(&app.profile_id()) {
                profiles.push(app.profile_id());
            }
        }
        let mut live = HashSet::new();
        let mut queues = HashMap::new();
        for profile in &profiles {
            let queue = self.queue_of(std::slice::from_ref(profile), first);
            live.extend(queue.queued.iter().chain(&queue.others).map(|f| f.key.clone()));
            queues.insert(profile.clone(), queue);
        }
        queue::keep_only(&live);
        *self.queue_counts.borrow_mut() = queues.iter().map(|(id, q)| (id.clone(), q.queued.len())).collect();
        let counted = self.settings.borrow().icon_count;
        crate::dock::show(if counted { queues.values().map(|q| q.queued.len()).sum() } else { 0 });
        crate::tray::refresh();
        // While the lists show every profile's panes, the header counts
        // them all too.
        let every = first.all_profiles().then(|| self.queue_of(&profiles, first));
        for app in &windows {
            match (&every, queues.get(&app.profile_id())) {
                (Some(every), _) => app.show_queue_count(every, true),
                (None, Some(queue)) => app.show_queue_count(queue, false),
                (None, None) => {}
            }
            app.update_profile_menu();
            app.refill_queue();
            app.show_sidebar_queue();
            app.show_preview_mark();
        }
    }

    /// Every profile's queue, the window used last's panes first, and what
    /// they wait for, as the bell says it; none without a window.
    pub(super) fn waiting(&self) -> (Vec<Waiting>, String) {
        let Some(first) = self.last() else { return (Vec::new(), String::new()) };
        let queue = self.queue_of(&profile_ids(&self.status.borrow()), &first);
        let listed = queue
            .queued
            .iter()
            .map(|found| {
                let leaf = found.leaves[0].clone();
                let state = match found.state() {
                    queue::NEW => pgettext("a pane", "new output"),
                    state => agents::words(state).get(),
                };
                let (weak, shared) = (leaf.downgrade(), Shared::get());
                let go = Rc::new(move || {
                    let Some(leaf) = weak.upgrade() else { return };
                    let Some(app) = shared.app_of(&leaf) else { return };
                    if let Some(window) = leaf.root().and_downcast::<gtk::Window>() {
                        crate::tray::hand_token(&window);
                    }
                    app.show_pane(&leaf);
                });
                Waiting {
                    title: agents::clean_title(&panes::title(&leaf).shown).to_string(),
                    place: found.place_said(&first),
                    state,
                    go,
                }
            })
            .collect();
        (listed, waiting_for(&queue.queued))
    }

    /// How many of profile `id`'s panes are in its queue.
    pub(super) fn queue_count(&self, id: &str) -> usize {
        self.queue_counts.borrow().get(id).copied().unwrap_or(0)
    }
}

/// Has the windows follow the queue as it changes.
pub(super) fn follow(shared: &Rc<Shared>) {
    let weak = Rc::downgrade(shared);
    queue::on_change(move || {
        if let Some(shared) = weak.upgrade() {
            shared.queue_changed();
        }
    });
}

impl App {
    /// Shows beside the header bar's bell the tally of the panes in the
    /// queue, `queue`, and of the agents at work in others, as the
    /// profile's preferences say. With `every`, it's every profile's queue.
    fn show_queue_count(&self, queue: &Queue, every: bool) {
        let mut summary = Summary::default();
        for found in &queue.queued {
            summary.add(found.cue(), Some(found.since()));
        }
        for found in queue.others.iter().filter(|f| f.state() == states::WORKING) {
            summary.add(found.cue(), None);
        }
        let shown = self.current_profile().settings.borrow().queue.count;
        self.queue.show(&summary, shown);
        let queued = &queue.queued;
        let button = &self.queue.button;
        if queued.is_empty() {
            let mut tip = vec![match every {
                true => gettext("No panes of any profile need attention"),
                false => gettext("No panes need attention"),
            }];
            if summary.count(Kind::Working) > 0 {
                tip.push(summary.describe(false));
            }
            if let Some(list) = shortcuts::label(QUEUE) {
                // Translators: {list} is keys.
                tip.push(gettext!("{list} lists the queue and the agents", list));
            }
            tip.extend(self.unread_said(every));
            button.set_tooltip_text(Some(&i18n::lines(&tip)));
            return;
        }
        let mut states = waiting_for(queued);
        let working = summary.count(Kind::Working);
        if working > 0 {
            // Translators: {states} is such as "1 needs you, 2 done".
            states = ngettext!("{states}, and {n} working", "{states}, and {n} working", working, states);
        }
        let mut tip = vec![match every {
            true => ngettext!(
                "{n} pane waiting in every profile: {states}",
                "{n} panes waiting in every profile: {states}",
                queued.len(),
                states
            ),
            false => count_waiting(queued.len(), &states),
        }];
        if let (Some(list), Some(next)) = (shortcuts::label(QUEUE), shortcuts::label("next-new-output")) {
            tip.push(match every {
                // Translators: {list} and {next} are keys.
                true => gettext!("{list} lists them, and {next} goes to the first of this profile's", list, next),
                // Translators: {list} and {next} are keys.
                false => gettext!("{list} lists them, and {next} goes to the first", list, next),
            });
        }
        tip.extend(self.unread_said(every));
        button.set_tooltip_text(Some(&i18n::lines(&tip)));
    }

    /// Has the heading of the queue in the sidebar open the queue's list,
    /// and a row go to its pane.
    pub(super) fn connect_sidebar_queue(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.sidebar_queue.heading.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.open_queue();
            }
        });
        let weak = Rc::downgrade(self);
        self.sidebar_queue.list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let runs = this.sidebar_queue.runs.borrow();
            if let Some(run) = usize::try_from(row.index()).ok().and_then(|i| runs.get(i)) {
                run(&this);
            }
        });
    }

    /// Lists the queue in the sidebar as it is now, while the window's
    /// layout has it there: the profile's, or every profile's while the
    /// lists show them all.
    pub(super) fn show_sidebar_queue(&self) {
        let section = &self.sidebar_queue;
        let listed = self.window_layout.borrow().sidebar_queue;
        section.root.set_visible(listed);
        if !listed {
            return;
        }
        // As the queue's list has it, for which window's panes come first.
        let windows = self.shared.windows();
        let Some(this) = windows.iter().find(|app| std::ptr::eq(Rc::as_ptr(app), self)) else { return };
        let profiles = match self.all_profiles() {
            true => profile_ids(&self.status.borrow()),
            false => vec![self.profile_id()],
        };
        let queue = self.shared.queue_of(&profiles, this);
        let now = queue::now();
        let working = queue.others.iter().filter(|f| f.state() == states::WORKING);
        let entries: Vec<Entry> = queue
            .queued
            .iter()
            .map(|f| this.queue_entry(f, false, now))
            .chain(working.map(|f| this.queue_entry(f, true, now)))
            .collect();
        section.empty.set_visible(entries.is_empty());
        section.scrolled.set_visible(!entries.is_empty());
        section.heading.set_tooltip_text(Some(&shortcuts::hinted(gettext("Open the queue's list"), QUEUE)));
        let shown: String = entries
            .iter()
            .map(|e| {
                let mark = e.mark.as_ref().map(|m| format!("{:?} {}", m.cue, m.classes.join(" "))).unwrap_or_default();
                format!("{}\t{}\t{}\t{mark}\t{:?}\t{}\n", e.id, e.item.title, e.item.group, e.detail, e.folded)
            })
            .collect();
        let line = |e: &Entry| match &e.age {
            Some(age) => i18n::facts(&[&e.item.group, age]),
            None => e.item.group.clone(),
        };
        if *section.shown.borrow() == shown {
            for ((label, _), entry) in section.lines.borrow().iter().zip(&entries) {
                label.set_label(&line(entry));
            }
            return;
        }
        *section.shown.borrow_mut() = shown;
        while let Some(row) = section.list.first_child() {
            section.list.remove(&row);
        }
        let mut runs = Vec::new();
        let mut lines = Vec::new();
        for entry in entries {
            let row = gtk::Box::builder().spacing(8).build();
            if let Some(mark) = &entry.mark {
                let widget = mark.widget();
                widget.set_valign(gtk::Align::Start);
                row.append(&widget);
            }
            let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
            let title = gtk::Label::builder()
                .label(&entry.item.title)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let under = gtk::Label::builder()
                .label(line(&entry))
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label"])
                .build();
            text.append(&title);
            text.append(&under);
            row.append(&text);
            let row = gtk::ListBoxRow::builder().child(&row).build();
            row.set_tooltip_text(entry.detail.as_deref());
            crate::a11y::name_row(&row);
            section.list.append(&row);
            lines.push((under, entry.item.group.clone()));
            runs.push(entry.item.run);
        }
        *section.runs.borrow_mut() = runs;
        *section.lines.borrow_mut() = lines;
    }

    /// Makes the queue's list afresh, if it's open.
    pub(super) fn refill_queue(&self) {
        let list = self.queue.list.borrow_mut().take();
        if let Some(list) = list.filter(|list| list.refill()) {
            *self.queue.list.borrow_mut() = Some(list);
        }
    }

    /// Lists the panes in the profile's queue, and under a fold the other
    /// agents.
    pub(super) fn open_queue(self: &Rc<Self>) -> bool {
        self.open_queue_or_history(false)
    }

    /// Opens the queue's list and the notification history's in one
    /// dialog, showing the history's with `history`.
    pub(super) fn open_queue_or_history(self: &Rc<Self>, history: bool) -> bool {
        self.tour.happened("queue");
        let queue = palette::List {
            title: gettext_noop("Queue"),
            name: gettext_noop("Queue"),
            placeholder: gettext_noop("Panes waiting on you, until you've seen them"),
            empty: Some(gettext_noop(
                "Nothing waits on you. A pane joins the queue when its agent finishes, fails, or asks something, or \
                 when it shows something new out of sight, and leaves once you've seen it.",
            )),
            hint: gettext!(
                // Translators: Enter and Delete are keys, as {clear} and
                // {switch} are.
                "Enter goes to it, Shift+Enter previews it, Delete marks it seen, Shift+Delete puts it last, {clear} \
                 clears all, {switch} switches to the history",
                clear = palette::CLEAR_KEYS.get(),
                switch = palette::SWITCH_KEYS.get()
            ),
            fold: Some(|n| ngettext!("{n} more agent", "{n} more agents", n)),
            entries: Rc::new(|app: &Rc<App>| app.queue_entries(app.all_profiles())),
            in_order: true,
            clears: Some(gettext_noop("Clear all: mark every pane listed seen")),
            row_clear: None,
            detail_lines: 2,
            buttons: Vec::new(),
        };
        let lists = vec![queue, self.history_list()];
        let mut refills = palette::open_lists(self, lists, usize::from(history)).into_iter();
        *self.queue.list.borrow_mut() = refills.next();
        *self.history_list.borrow_mut() = refills.next();
        true
    }

    /// Marks every pane in the queue seen, as Delete does each in its list:
    /// the profile's, or every profile's while the lists show them all.
    pub(super) fn clear_queue(self: &Rc<Self>) -> bool {
        let acts: Vec<palette::Run> =
            self.queue_entries(self.all_profiles()).into_iter().filter_map(|entry| entry.dismiss).collect();
        for act in &acts {
            act(self);
        }
        self.toast(&match acts.len() {
            0 => gettext("No panes need attention"),
            n => ngettext!("Marked {n} pane seen", "Marked {n} panes seen", n),
        });
        true
    }

    /// The queue's list: what's in it, then under the fold the agents that
    /// aren't. With `all`, every profile's.
    fn queue_entries(self: &Rc<Self>, all: bool) -> Vec<Entry> {
        let profiles = match all {
            true => profile_ids(&self.status.borrow()),
            false => vec![self.profile_id()],
        };
        let queue = self.shared.queue_of(&profiles, self);
        let now = queue::now();
        let queued = queue.queued.iter().map(|f| self.queue_entry(f, false, now));
        let others = queue.others.iter().map(|f| self.queue_entry(f, true, now));
        queued.chain(others).collect()
    }

    fn queue_entry(self: &Rc<Self>, found: &Found, folded: bool, now: u64) -> Entry {
        let leaf = &found.leaves[0];
        let title = from_home(agents::clean_title(&panes::title(leaf).shown));
        let group = found.listed_place(self);
        let state = found.state();
        let detail = match &found.agent {
            Some(agent) => agents::describe(agent),
            None => crate::notify::said(leaf).unwrap_or_else(|| gettext("New output")),
        };
        let mark = Mark {
            icon: "",
            classes: Vec::new(),
            tooltip: match state {
                queue::NEW => gettext("New output"),
                state => agents::words(state).get(),
            },
            cue: Some(found.cue()),
        };
        let (weak, shared) = (leaf.downgrade(), self.shared.clone());
        let run = Box::new(move |_: &Rc<App>| {
            if let Some(leaf) = weak.upgrade()
                && let Some(app) = shared.app_of(&leaf)
            {
                app.show_pane(&leaf);
            }
        });
        let place = found.place.clone().filter(|_| !folded);
        let dismiss = place.clone().map(|place| {
            let leaves: Vec<glib::WeakRef<gtk::Widget>> = found.leaves.iter().map(|l| l.downgrade()).collect();
            let terminal = found.terminal.clone();
            Box::new(move |app: &Rc<App>| {
                let leaves = leaves.iter().filter_map(|leaf| leaf.upgrade());
                put_aside(app, &place, terminal.as_deref(), leaves);
            }) as palette::Run
        });
        let later = place.map(|place| Box::new(move |_: &Rc<App>| queue::later(&place)) as palette::Run);
        Entry {
            item: palette::Item {
                shortcut: None,
                title,
                group,
                keys: None,
                run,
                preview: panes::root_of(leaf).map(|_| leaf.downgrade()),
                pane: Some(leaf.downgrade()),
            },
            id: found.key.clone(),
            mark: Some(mark),
            detail: Some(detail),
            age: Some(queue::age(found.since(), now)),
            folded,
            dismiss,
            later,
            unread: false,
            gone: false,
            section: None,
        }
    }

    /// Ctrl+Alt+N: goes to the pane after the one in use in the
    /// profile's queue, else the first.
    pub(super) fn next_in_queue(self: &Rc<Self>) -> bool {
        let queued = self.shared.queue_of(&[self.profile_id()], self).queued;
        let active = self.peek_front().or_else(|| self.active_leaf()).filter(|_| self.window.is_active());
        let at = active.and_then(|active| queued.iter().position(|f| f.leaves.contains(&active)));
        let next = match at {
            Some(at) if queued.len() > 1 => queued.get((at + 1) % queued.len()),
            Some(_) => None,
            None => queued.first(),
        };
        let Some(found) = next else {
            self.toast(&if at.is_some() {
                gettext("No other panes need attention")
            } else {
                gettext("No panes need attention")
            });
            return true;
        };
        found.app.show_pane(&found.leaves[0]);
        true
    }

    /// Takes the pane `leaf`'s mark for new output away without showing
    /// it, and its tab's and its workspace's once none of theirs has one.
    pub(super) fn mark_seen_here(&self, leaf: &gtk::Widget) {
        panes::mark_seen(leaf);
        if let Some((_, page)) = panes::root_of(leaf).and_then(|root| page_of_root(&root))
            && !panes::every(&page.child()).iter().any(panes::is_unseen)
        {
            page.set_needs_attention(false);
        }
        let Some(view) = panes::view_of(leaf) else { return };
        let unseen = self.views.borrow().get(&view).is_some_and(|v| {
            (0..v.tabs.n_pages()).any(|i| panes::every(&v.tabs.nth_page(i).child()).iter().any(panes::is_unseen))
        });
        let in_a_peek =
            |peek: &peek::Known| peek.view == view && panes::every(&peek.holder).iter().any(panes::is_unseen);
        let unseen = unseen || self.peeks().iter().any(in_a_peek);
        if !unseen && self.activity.borrow_mut().remove(&view) {
            self.show_activity();
        }
    }
}

/// Takes the pane at `place` out of the queue without going to it, as
/// Delete does in the list: what it showed is seen, its agent's turn too,
/// and one that waits for you or failed stays out until its state
/// changes. `leaves` show it, and `terminal` is the terminal they show.
fn put_aside(app: &Rc<App>, place: &Place, terminal: Option<&str>, leaves: impl Iterator<Item = gtk::Widget>) {
    if place.state == states::DONE
        && let Some(id) = terminal
    {
        agents::seen(id.to_string());
    }
    for leaf in leaves {
        crate::notify::withdraw(&leaf);
        if place.state == queue::NEW {
            match app.shared.app_of(&leaf) {
                Some(owner) => owner.mark_seen_here(&leaf),
                None => panes::mark_seen(&leaf),
            }
        }
    }
    queue::put_aside(place);
}

/// `insulr queue`: the panes in the queue of every profile, those that
/// need you first, as the list shows them; with `json`, the agents of the
/// panes that aren't in it too, each marked whether it is. Printed for
/// where `stdout` goes.
pub fn listed(json: bool, stdout: Stdout) -> Result<String, String> {
    let shared = Shared::get();
    let app = shared.last().ok_or("Insulr has no window")?;
    let profiles = profile_ids(&app.status.borrow());
    let queue = shared.queue_of(&profiles, &app);
    let described = |found: &Found, queued: bool| {
        let leaf = &found.leaves[0];
        // A password prompt marks the pane as an agent would, and isn't one.
        let hidden = found.agent.as_ref().is_some_and(agents::is_hidden_input);
        let agent = found.agent.as_ref().filter(|_| !hidden);
        let mut described = serde_json::json!({
            "pane": panes::id(leaf),
            "terminal": found.terminal,
            "state": found.state(),
            "since": found.since(),
            "queued": queued,
            "workspace": (!is_host(&found.view)).then_some(&found.view),
            "profile": found.app.view_profile(&found.view),
            "tab": found.tab.english,
            "title": panes::title(leaf).english,
            "agent": agent.map(|a| serde_json::to_value(a).unwrap_or_default()),
        });
        if hidden {
            described["hidden_input"] = true.into();
        }
        described
    };
    if json {
        let all: Vec<serde_json::Value> = queue
            .queued
            .iter()
            .map(|f| described(f, true))
            .chain(queue.others.iter().map(|f| described(f, false)))
            .collect();
        return Ok(stdout.json(&all));
    }
    let mut table = Table::new(&["PANE", "TERMINAL", "STATE", "WORKSPACE", "TAB", "TITLE"]);
    for f in &queue.queued {
        let leaf = &f.leaves[0];
        let workspace = if is_host(&f.view) { "Host" } else { f.view.as_str() };
        table.row([
            panes::id(leaf).map_or("-".into(), |id| id.to_string()),
            f.terminal.as_deref().unwrap_or("-").to_string(),
            f.state().to_string(),
            workspace.to_string(),
            f.tab.english.clone(),
            panes::title(leaf).english,
        ]);
    }
    Ok(stdout.table(&table))
}

/// `insulr queue later` and `aside`: puts the pane `target` gives last in
/// its queue, or with `aside` takes it out, as the list's keys do.
pub fn put(target: (Rc<App>, gtk::Widget), aside: bool) -> Result<(), String> {
    let (app, leaf) = target;
    let profiles = profile_ids(&app.status.borrow());
    let queue = app.shared.queue_of(&profiles, &app);
    let found = queue.queued.iter().find(|f| f.leaves.contains(&leaf)).ok_or("that pane isn't in the queue")?;
    let place = found.place.clone().ok_or("that pane isn't in the queue")?;
    match aside {
        true => put_aside(&app, &place, found.terminal.as_deref(), found.leaves.iter().cloned()),
        false => queue::later(&place),
    }
    Ok(())
}
