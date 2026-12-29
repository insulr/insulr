//! A pane's usage in detail, in a popover that shows while the pointer is
//! on the figures in its header: every process the pane has, each under the
//! one that started it, with the CPU and memory each uses itself, and the
//! ports they listen on. A process's buttons stop it, or with Shift kill
//! it, and copy its command line; a TCP port's opens it in a browser pane;
//! and the last button opens Resource Usage at the pane. A command line
//! longer than its row has room for slides along as it's scrolled sideways,
//! or by a scrollbar that shows while the pointer is on it. It follows the
//! figures as they're read again, and goes once the pointer has left both
//! the figures and it, or the pane has moved or is out of sight.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use insulr_core::signals::{self, Signal};

use crate::data::Key;
use crate::i18n::{self, gettext, ngettext};
use crate::usage::{self, Figures, Proc};

/// On a pane's usage figures: their popover (see `attach`).
const DETAILS: Key<Rc<Details>> = Key::new("insulr-usage-details");
/// How long the pointer rests on the figures before it shows, and how long
/// it stays once the pointer has left.
const SHOW_AFTER: Duration = Duration::from_millis(350);
const HIDE_AFTER: Duration = Duration::from_millis(300);
/// How often it looks where the pointer is, from when that comes onto the
/// figures until it has gone.
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// How much each level of the tree is indented.
const INDENT: i32 = 14;
/// How wide its list is, whatever it lists, so it stays put as what it
/// lists changes. A width request, as a scrolled window that doesn't
/// scroll sideways goes by its content's width and not its minimum.
const WIDTH: i32 = 560;
/// How far a click of a mouse's wheel slides a command line along.
const WHEEL_STEP: f64 = 48.0;
/// On a command line's scrollbar while it shows.
const SHOWN: &str = "shown";

mod slide {
    use super::*;

    #[derive(Default)]
    pub struct Slide {
        /// The command line, and over its bottom edge the scrollbar that
        /// slides it along.
        pub line: OnceCell<gtk::Widget>,
        pub bar: OnceCell<gtk::Scrollbar>,
        /// How far along it was slid when it was laid out last, and when
        /// a drag of its scrollbar started.
        pub along: Cell<f64>,
        pub dragged_from: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Slide {
        const NAME: &'static str = "InsulrUsageSlide";
        type Type = super::Slide;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Slide {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Slide {
        /// As high as its line, and as wide at most, but as narrow as its
        /// row needs.
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let Some(line) = self.line.get() else { return (0, 0, -1, -1) };
            let (min, natural, ..) = line.measure(orientation, -1);
            match orientation {
                gtk::Orientation::Horizontal => (0, natural, -1, -1),
                _ => (min, natural, -1, -1),
            }
        }

        /// Its line at its whole width, slid along as far as its scrollbar
        /// says, and the scrollbar over the bottom of it while there's
        /// somewhere to slide it.
        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let (Some(line), Some(bar)) = (self.line.get(), self.bar.get()) else { return };
            let (_, natural, ..) = line.measure(gtk::Orientation::Horizontal, height);
            let overflow = (natural - width).max(0);
            let adjustment = bar.adjustment();
            let along = adjustment.value().clamp(0.0, f64::from(overflow));
            self.along.set(along);
            let page = f64::from(width.max(1));
            adjustment.configure(along, 0.0, page + f64::from(overflow), page / 10.0, page * 0.9, page);
            let slid = gsk::Transform::new().translate(&graphene::Point::new(-along.round() as f32, 0.0));
            line.allocate(width + overflow, height, -1, Some(slid));
            bar.set_child_visible(overflow > 0);
            let (bar_height, ..) = bar.measure(gtk::Orientation::Vertical, width);
            let (bar_width, ..) = bar.measure(gtk::Orientation::Horizontal, bar_height);
            bar.size_allocate(&gtk::Allocation::new(0, height - bar_height, width.max(bar_width), bar_height), -1);
        }
    }
}

glib::wrapper! {
    /// A process's command line, in a row with room for less of it.
    pub struct Slide(ObjectSubclass<slide::Slide>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Slide {
    /// `line`, which slides along as it's scrolled sideways, or with Shift
    /// held; scrolling up and down goes through the list. Its scrollbar
    /// shows while the pointer is on it, thin, over the bottom of the line,
    /// and takes no events itself, so that the wheel over it goes through
    /// the list too: the slide takes a press there instead.
    fn new(line: &impl IsA<gtk::Widget>) -> Slide {
        let slide: Slide = glib::Object::builder().property("hexpand", true).build();
        slide.set_overflow(gtk::Overflow::Hidden);
        slide.add_css_class("usage-slide");
        line.set_parent(&slide);
        let bar = gtk::Scrollbar::new(gtk::Orientation::Horizontal, None::<&gtk::Adjustment>);
        bar.add_css_class("overlay-indicator");
        bar.set_can_target(false);
        bar.set_parent(&slide);
        let weak = slide.downgrade();
        bar.adjustment().connect_value_changed(move |adjustment| {
            // Laying it out puts it where the line is already.
            if let Some(slide) = weak.upgrade()
                && (adjustment.value() - slide.imp().along.get()).abs() >= 0.5
            {
                slide.queue_allocate();
            }
        });
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = slide.downgrade();
        scroll.connect_scroll(move |scroll, dx, dy| {
            let Some(slide) = weak.upgrade() else { return glib::Propagation::Proceed };
            let Some(bar) = slide.imp().bar.get() else { return glib::Propagation::Proceed };
            let along = match scroll.current_event_state().contains(gdk::ModifierType::SHIFT_MASK) {
                true if dy != 0.0 => dy,
                true => dx,
                false if dx.abs() > dy.abs() => dx,
                false => 0.0,
            };
            let adjustment = bar.adjustment();
            if along == 0.0 || adjustment.upper() <= adjustment.page_size() {
                return glib::Propagation::Proceed;
            }
            let step = if scroll.unit() == gdk::ScrollUnit::Wheel { WHEEL_STEP } else { 1.0 };
            adjustment.set_value(adjustment.value() + along * step);
            glib::Propagation::Stop
        });
        slide.add_controller(scroll);
        // A press on the scrollbar puts its slider there, and dragging
        // slides the line along.
        let drag = gtk::GestureDrag::new();
        let weak = slide.downgrade();
        drag.connect_drag_begin(move |drag, x, y| {
            let Some(slide) = weak.upgrade() else { return };
            let Some(bar) = slide.imp().bar.get().filter(|_| slide.on_bar(y)) else {
                drag.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            drag.set_state(gtk::EventSequenceState::Claimed);
            let adjustment = bar.adjustment();
            let across = x / f64::from(slide.width().max(1));
            adjustment.set_value(across * adjustment.upper() - adjustment.page_size() / 2.0);
            slide.imp().dragged_from.set(adjustment.value());
        });
        let weak = slide.downgrade();
        drag.connect_drag_update(move |_, dx, _| {
            let Some(slide) = weak.upgrade() else { return };
            if let Some(bar) = slide.imp().bar.get() {
                let adjustment = bar.adjustment();
                let along = dx * adjustment.upper() / f64::from(slide.width().max(1));
                adjustment.set_value(slide.imp().dragged_from.get() + along);
            }
        });
        slide.add_controller(drag);
        let motion = gtk::EventControllerMotion::new();
        let weak = slide.downgrade();
        let follow = move |on: bool| {
            if let Some(slide) = weak.upgrade() {
                slide.show_bar(on);
            }
        };
        let enter = follow.clone();
        motion.connect_enter(move |_, _, _| enter(true));
        // Dragging the scrollbar keeps it, wherever the pointer goes.
        motion.connect_leave(move |motion| {
            if !crate::panes::button_held(motion.current_event_state()) {
                follow(false);
            }
        });
        slide.add_controller(motion);
        let _ = slide.imp().line.set(line.clone().upcast());
        let _ = slide.imp().bar.set(bar);
        slide
    }

    /// Shows its scrollbar, with `on` the pointer on it, while it has
    /// somewhere to slide; else hides it.
    fn show_bar(&self, on: bool) {
        let Some(bar) = self.imp().bar.get() else { return };
        let adjustment = bar.adjustment();
        if on && adjustment.upper() > adjustment.page_size() {
            bar.add_css_class(SHOWN);
        } else {
            bar.remove_css_class(SHOWN);
        }
    }

    /// Whether `y` down it is on its scrollbar, while that shows.
    fn on_bar(&self, y: f64) -> bool {
        let bar = self.imp().bar.get();
        bar.is_some_and(|bar| bar.has_css_class(SHOWN) && y >= f64::from(self.height() - bar.height()))
    }

    /// Slides it back to its start.
    fn rewind(&self) {
        if let Some(bar) = self.imp().bar.get() {
            bar.adjustment().set_value(0.0);
        }
    }
}

struct Details {
    popover: gtk::Popover,
    heading: gtk::Label,
    processes: gtk::Box,
    ports: gtk::Box,
    figures: RefCell<Figures>,
    /// The processes listed, in order, with the labels of their figures.
    rows: RefCell<Vec<(i32, gtk::Label, gtk::Label)>>,
    /// Their command lines.
    slides: RefCell<Vec<Slide>>,
    /// The ports listed: each one's number, whether it's UDP, and who
    /// listens.
    ports_shown: RefCell<Vec<(u16, bool, String)>>,
    /// What looks where the pointer is (see `Details::look`), and when that
    /// was last where it keeps things as they are.
    looking: RefCell<Option<glib::SourceId>>,
    since: Cell<Instant>,
    /// Where the header its figures are in was as it showed.
    shown_at: Cell<Option<graphene::Rect>>,
    /// A mouse button went down in it, and hasn't been seen let go of.
    pressed: Cell<bool>,
    stop: Stop,
}

/// Sends a process, by its id, a signal, as its stop button does.
type Stop = Rc<dyn Fn(i32, Signal)>;

/// Gives `badge`, a pane's usage figures, its popover.
pub fn attach(badge: &gtk::Widget) {
    let details = Details::new(Rc::new(signals::send));
    details.popover.set_parent(badge);
    // Only the pointer coming onto them shows it. As a pane comes under a
    // pointer that's still, GTK makes a motion of its own, with no time.
    let motion = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(&details);
    motion.connect_motion(move |motion, _, _| {
        if let Some(details) = weak.upgrade().filter(|_| motion.current_event_time() != 0) {
            details.start_looking();
        }
    });
    badge.add_controller(motion);
    let press = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
    let weak = Rc::downgrade(&details);
    press.connect_pressed(move |_, _, _, _| {
        if let Some(details) = weak.upgrade() {
            details.pressed.set(true);
        }
    });
    details.popover.add_controller(press);
    let weak = Rc::downgrade(&details);
    badge.connect_unmap(move |_| {
        if let Some(details) = weak.upgrade() {
            details.hide();
        }
    });
    let popover = details.popover.downgrade();
    badge.connect_destroy(move |_| {
        if let Some(popover) = popover.upgrade() {
            popover.unparent();
        }
    });
    DETAILS.set(badge, details);
}

/// Whether `badge`'s popover is open.
pub fn is_open(badge: &gtk::Widget) -> bool {
    details_of(badge).is_some_and(|details| details.popover.is_visible())
}

/// Calls `f` each time `badge`'s popover has closed.
pub fn connect_closed(badge: &gtk::Widget, f: impl Fn() + 'static) {
    if let Some(details) = details_of(badge) {
        details.popover.connect_closed(move |_| f());
    }
}

/// Has the tooltip of `widget`, which has `badge` in it, not show while the
/// pointer is on `badge`, whose popover shows there. It goes before what
/// else answers for that tooltip.
pub fn keep_tooltip_off(widget: &gtk::Widget, badge: &gtk::Widget) {
    let badge = badge.downgrade();
    widget.connect_query_tooltip(move |widget, x, y, _, _| {
        // Answering false would leave it to the text the tooltip was given.
        if badge.upgrade().is_some_and(|badge| shows_at(&badge, widget, f64::from(x), f64::from(y))) {
            widget.stop_signal_emission_by_name("query-tooltip");
        }
        false
    });
}

/// What the popover shows for `figures`, out of any popover, its stop
/// buttons calling `stop`: for the storybook, which shows it without a
/// pane.
pub(crate) fn panel(figures: &Figures, stop: impl Fn(i32, Signal) + 'static) -> gtk::Widget {
    let details = Details::new(Rc::new(stop));
    *details.figures.borrow_mut() = figures.clone();
    details.fill();
    let content = details.popover.child().expect("the popover's content");
    details.popover.set_child(gtk::Widget::NONE);
    DETAILS.set(&content, details);
    content
}

fn details_of(badge: &gtk::Widget) -> Option<Rc<Details>> {
    DETAILS.get(badge)
}

/// What the popover of `badge` shows from now on, and while it's open
/// shows at once; with `None` it goes.
pub fn update(badge: &gtk::Widget, figures: Option<&Figures>) {
    let Some(details) = details_of(badge) else { return };
    match figures {
        Some(figures) => {
            *details.figures.borrow_mut() = figures.clone();
            if details.popover.is_visible() {
                details.fill();
            }
        }
        None => details.hide(),
    }
}

impl Details {
    /// The popover, empty until it's filled, its stop buttons calling
    /// `stop`.
    fn new(stop: Stop) -> Rc<Details> {
        let heading = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["heading"]).build();
        let processes = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&processes)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(420)
            .width_request(WIDTH)
            .build();
        let ports = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
        let open = gtk::Button::builder()
            .label(gettext("Open in Resource Usage"))
            .action_name("pane.show-usage")
            .halign(gtk::Align::End)
            .css_classes(["flat"])
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .css_classes(["usage-details"])
            .build();
        content.append(&heading);
        content.append(&scroll);
        content.append(&ports);
        content.append(&open);
        // Its right edge under the figures', which are towards the right
        // of the header.
        let popover = gtk::Popover::builder()
            .child(&content)
            .autohide(false)
            .position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End)
            .can_focus(false)
            .build();
        // Set, so what's in it doesn't make the figures it's on expand:
        // GTK asks a widget's children whether it should, popovers too, and
        // a row that fills its width would pull the figures to the header's
        // middle.
        popover.set_hexpand(false);
        popover.set_vexpand(false);
        Rc::new(Details {
            popover,
            heading,
            processes,
            ports,
            figures: RefCell::default(),
            rows: RefCell::default(),
            slides: RefCell::default(),
            ports_shown: RefCell::default(),
            looking: RefCell::default(),
            since: Cell::new(Instant::now()),
            shown_at: Cell::default(),
            pressed: Cell::new(false),
            stop,
        })
    }

    /// Looks where the pointer is from now until it's gone, as the pointer
    /// has come onto the figures.
    fn start_looking(self: &Rc<Self>) {
        if self.looking.borrow().is_some() {
            return;
        }
        self.since.set(Instant::now());
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(LOOK_EVERY, move || {
            let Some(details) = weak.upgrade() else { return glib::ControlFlow::Break };
            details.look();
            glib::ControlFlow::Continue
        });
        *self.looking.borrow_mut() = Some(id);
    }

    /// Shows it once the pointer has been on the figures a moment, and hides
    /// it once the pointer has been off them and it a moment, or at once if
    /// its pane moves. It asks where the pointer is each time, as GTK
    /// doesn't always say that it left: when the row it's on goes, as the
    /// processes listed change, neither the popover nor the figures hear
    /// of it leaving after that.
    fn look(self: &Rc<Self>) {
        let Some(figures) = self.popover.parent() else { return self.hide() };
        let on = pointer_on(&figures) || self.has_pointer();
        let Some(shown_at) = self.shown_at.get() else {
            if !on {
                self.hide();
            } else if self.since.get().elapsed() >= SHOW_AFTER {
                self.shown_at.set(place_of(&figures));
                self.fill();
                self.popover.popup();
            }
            return;
        };
        if on {
            self.since.set(Instant::now());
        }
        let stays = self.popover.is_visible() && place_of(&figures) == Some(shown_at) && in_sight(&figures);
        if !stays || self.since.get().elapsed() >= HIDE_AFTER {
            self.hide();
        }
    }

    /// Whether the pointer is on it, or a drag that began in it, such as of
    /// a command line's scrollbar, goes on, wherever that has the pointer.
    fn has_pointer(&self) -> bool {
        self.pressed.set(self.pressed.get() && crate::glide::button_held(self.popover.upcast_ref()));
        // What its content is in has its background: around that is only
        // its shadow.
        let inside = self.popover.child().and_then(|content| content.parent());
        self.pressed.get() || inside.is_some_and(|inside| pointer_on(&inside))
    }

    /// Hides it, and stops looking where the pointer is until that comes
    /// onto the figures again.
    fn hide(&self) {
        if let Some(looking) = self.looking.borrow_mut().take() {
            looking.remove();
        }
        self.shown_at.set(None);
        self.pressed.set(false);
        self.popover.popdown();
        for slide in self.slides.borrow().iter() {
            slide.rewind();
        }
    }

    /// Lists the figures, updating the rows in place while the same
    /// processes are there.
    fn fill(self: &Rc<Self>) {
        let figures = self.figures.borrow().clone();
        let (cpu, memory) = (usage::percent(figures.cpu), glib::format_size(figures.mem));
        self.heading.set_label(&match &figures.host {
            // Reported from inside its connection: the shell's processes
            // there, and the machine they're on.
            Some((host, machine)) => {
                let counted = ngettext!(
                    "On {host}, {n} process: {cpu} CPU, {memory}",
                    "On {host}, {n} processes: {cpu} CPU, {memory}",
                    figures.processes,
                    host,
                    cpu,
                    memory,
                );
                format!("{counted}\n{}", i18n::labeled(host, &i18n::list(&[machine.summary(), machine.disk_summary()])))
            }
            None => ngettext!(
                "{n} process: {cpu} CPU, {memory}",
                "{n} processes: {cpu} CPU, {memory}",
                figures.processes,
                cpu,
                memory,
            ),
        });
        let mut flat = Vec::new();
        for proc in &figures.tree {
            flatten(proc, 0, &mut flat);
        }
        let same =
            !flat.is_empty() && self.rows.borrow().iter().map(|(pid, ..)| *pid).eq(flat.iter().map(|(_, p)| p.pid));
        if same {
            for ((_, cpu, mem), (_, proc)) in self.rows.borrow().iter().zip(&flat) {
                cpu.set_label(&usage::percent(proc.cpu));
                mem.set_label(&glib::format_size(proc.mem));
            }
        } else {
            while let Some(child) = self.processes.first_child() {
                self.processes.remove(&child);
            }
            self.slides.borrow_mut().clear();
            let mut rows = Vec::new();
            for (depth, proc) in &flat {
                let (row, cpu, mem) = self.process_row(*depth, proc);
                self.processes.append(&row);
                rows.push((proc.pid, cpu, mem));
            }
            if flat.is_empty() {
                let said = match &figures.host {
                    // Translators: What's reported is what the connection's
                    // processes use, and them are those processes.
                    Some(_) => gettext("Reported from inside the connection, which doesn't list them"),
                    // Translators: The pane has none.
                    None => gettext("No processes of its own"),
                };
                let none = gtk::Label::builder().label(said).xalign(0.0).wrap(true).build();
                none.add_css_class("dim-label");
                self.processes.append(&none);
            }
            *self.rows.borrow_mut() = rows;
        }
        let mut ports = figures.ports.clone();
        ports.sort_by_key(|p| (p.address.port(), p.udp));
        ports.dedup_by_key(|p| (p.address.port(), p.udp));
        let shown: Vec<(u16, bool, String)> = ports.iter().map(|p| (p.address.port(), p.udp, p.process())).collect();
        if *self.ports_shown.borrow() == shown {
            return;
        }
        *self.ports_shown.borrow_mut() = shown;
        while let Some(child) = self.ports.first_child() {
            self.ports.remove(&child);
        }
        if !ports.is_empty() {
            // Translators: Over a list of ports.
            let listening = gettext("Listening on");
            let heading = gtk::Label::builder().label(listening).xalign(0.0).css_classes(["heading"]).build();
            heading.set_margin_top(4);
            self.ports.append(&heading);
        }
        for port in &ports {
            let row = gtk::Box::builder().spacing(8).build();
            let label = gtk::Label::builder()
                .label(format!("{} {}", port.protocol(), port.address))
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["numeric"])
                .build();
            let process = gtk::Label::builder()
                .label(port.process())
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(24)
                .css_classes(["dim-label"])
                .build();
            row.append(&label);
            row.append(&process);
            if !port.udp {
                let address = format!("localhost:{}", port.address.port());
                let open = gtk::Button::builder()
                    .icon_name("web-browser-symbolic")
                    .tooltip_text(gettext!("Open {address} in a browser pane", address))
                    .action_name("pane.open-port")
                    .action_target(&i32::from(port.address.port()).to_variant())
                    .css_classes(["flat", "circular"])
                    .build();
                row.append(&open);
            }
            self.ports.append(&row);
        }
    }

    /// A process's row: its name and what follows its command, indented
    /// `depth` levels and sliding along with the others' (see `Slide`),
    /// its id, what it uses itself, and its buttons. Gives the labels of
    /// its figures too.
    fn process_row(self: &Rc<Self>, depth: usize, proc: &Proc) -> (gtk::Box, gtk::Label, gtk::Label) {
        let row = gtk::Box::builder().spacing(8).margin_start(depth as i32 * INDENT).build();
        row.set_tooltip_text(Some(if proc.command.is_empty() { &proc.name } else { &proc.command }));
        let name = gtk::Label::builder().label(&proc.name).xalign(0.0).build();
        let args = proc.command.split_once(' ').map(|(_, rest)| rest.trim()).unwrap_or_default();
        let args = gtk::Label::builder().label(args).xalign(0.0).css_classes(["dim-label", "caption"]).build();
        let line = gtk::Box::builder().spacing(8).build();
        line.append(&name);
        line.append(&args);
        let line = Slide::new(&line);
        self.slides.borrow_mut().push(line.clone());
        let pid = gtk::Label::builder().label(proc.pid.to_string()).css_classes(["dim-label", "numeric"]).build();
        let cpu = gtk::Label::builder()
            .label(usage::percent(proc.cpu))
            .width_chars(6)
            .xalign(1.0)
            .css_classes(["numeric"])
            .build();
        let mem = gtk::Label::builder()
            .label(glib::format_size(proc.mem))
            .width_chars(9)
            .xalign(1.0)
            .css_classes(["numeric"])
            .build();
        let copy = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            // Translators: A process's.
            .tooltip_text(gettext("Copy its command line"))
            .css_classes(["flat", "circular"])
            .build();
        let command = if proc.command.is_empty() { proc.name.clone() } else { proc.command.clone() };
        copy.connect_clicked(move |button| button.clipboard().set_text(&command));
        let stop = gtk::Button::builder()
            .icon_name("process-stop-symbolic")
            // Translators: A process.
            .tooltip_text(gettext("Stop it (SIGTERM); with Shift, kill it (SIGKILL)"))
            .css_classes(["flat", "circular"])
            .build();
        let (pid_number, send) = (proc.pid, self.stop.clone());
        stop.connect_clicked(move |button| {
            let shift = button
                .display()
                .default_seat()
                .and_then(|seat| seat.keyboard())
                .is_some_and(|keyboard| keyboard.modifier_state().contains(gdk::ModifierType::SHIFT_MASK));
            let signal = if shift { Signal::KILL } else { Signal::TERM };
            send(pid_number, signal);
        });
        row.append(&line);
        row.append(&pid);
        row.append(&cpu);
        row.append(&mem);
        row.append(&copy);
        row.append(&stop);
        (row, cpu, mem)
    }
}

/// Whether the pointer is on `widget`, or on something in it.
fn pointer_on(widget: &gtk::Widget) -> bool {
    pointer_at(widget).is_some()
}

/// Where the pointer is on `widget`, or on something in it, if it is.
pub fn pointer_at(widget: &gtk::Widget) -> Option<(f64, f64)> {
    let native = widget.native()?;
    let pointer = widget.display().default_seat()?.pointer()?;
    let (x, y, _) = native.surface()?.device_position(&pointer)?;
    let (left, top) = native.surface_transform();
    let within = native.upcast_ref::<gtk::Widget>();
    let at = gtk::graphene::Point::new((x - left) as f32, (y - top) as f32);
    let on = within.compute_point(widget, &at)?;
    shows_at(widget, within, x - left, y - top).then(|| (on.x().into(), on.y().into()))
}

/// Whether `widget`'s middle shows in its window, with nothing over it such
/// as a dialog.
fn in_sight(widget: &gtk::Widget) -> bool {
    let Some(native) = widget.native() else { return false };
    let middle = widget.compute_bounds(&native).map(|bounds| bounds.center());
    middle.is_some_and(|at| shows_at(widget, native.upcast_ref(), f64::from(at.x()), f64::from(at.y())))
}

/// Whether what `within` shows at `x`, `y` is `widget` or something in it.
fn shows_at(widget: &gtk::Widget, within: &gtk::Widget, x: f64, y: f64) -> bool {
    within.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|under| under == *widget || under.is_ancestor(widget))
}

/// Where the header that `figures` are in is in its window. The figures
/// themselves move along it as they and the buttons after them change.
fn place_of(figures: &gtk::Widget) -> Option<graphene::Rect> {
    figures.parent()?.compute_bounds(&figures.root()?)
}

/// `proc` and those under it, depth first, each with how deep it is.
fn flatten<'a>(proc: &'a Proc, depth: usize, out: &mut Vec<(usize, &'a Proc)>) {
    out.push((depth, proc));
    for child in &proc.children {
        flatten(child, depth + 1, out);
    }
}
