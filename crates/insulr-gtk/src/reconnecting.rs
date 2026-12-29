//! What the window shows and says of connections that come back by
//! themselves once they drop. `insulr terminal attach --reconnect` does the
//! work in the pane's terminal (see `insulr_core::reconnect`) and writes
//! down how it stands, which this follows: a chip in the pane's header says
//! that it's connecting again, with what has it try now or stop, and the
//! events tell of it. This tells it in turn what only the window knows:
//! where the shell there was, and when the computer woke or its network
//! changed.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::reconnect::{self, Standing, State, Word};
use rustix::net::netlink::SocketAddrNetlink;
use rustix::net::{AddressFamily, RecvFlags, SocketFlags, SocketType};
use serde_json::{Value, json};

use crate::i18n::{self, gettext, pgettext};
use crate::{events, panes, terminal};

/// How long the network has to be left alone for its change to be told of:
/// one comes as several.
const SETTLES: Duration = Duration::from_secs(1);
/// The groups of netlink's that tell of IPv4 and IPv6 addresses,
/// `RTMGRP_IPV4_IFADDR` and `RTMGRP_IPV6_IFADDR`.
const ADDRESSES: u32 = 0x10 | 0x100;
/// What the terminal shows is told again after this: VTE may not have
/// drawn what ssh said last as ssh is known to have ended.
const TOLD_AGAIN: Duration = Duration::from_millis(250);
/// The chip's CSS class.
const CHIP: &str = "reconnect-button";
/// How many of the terminal's last lines are told.
const LAST_LINES: usize = 8;

/// A connection a pane here shows.
struct Followed {
    leaf: glib::WeakRef<gtk::Widget>,
    /// How it stood when last looked at.
    standing: Option<Standing>,
}

thread_local! {
    /// By the ids of their terminals.
    static FOLLOWED: RefCell<HashMap<String, Followed>> = RefCell::default();
    static WATCH: RefCell<Option<gio::FileMonitor>> = const { RefCell::new(None) };
}

/// Follows terminal `id`, which the pane `leaf` shows from now on, as far
/// as its connection comes back by itself.
pub fn follow(leaf: &gtk::Widget, id: &str) {
    watch_directory();
    // One shown again as Insulr starts may be down already.
    let standing = Standing::of(id);
    show(leaf, standing.as_ref());
    FOLLOWED.with_borrow_mut(|followed| {
        followed.retain(|_, followed| followed.leaf.upgrade().is_some_and(|other| other != *leaf));
        followed.insert(id.to_string(), Followed { leaf: leaf.downgrade(), standing: standing.clone() });
    });
    if standing.is_some_and(|standing| standing.state != State::Connected) {
        tell_seen(id, leaf);
    }
}

/// The terminal of the pane `leaf` has ended, its connection with it.
pub fn ended(leaf: &gtk::Widget) {
    if let Some(id) = id_of(leaf) {
        reconnect::forget(&id);
        look(&id);
    }
}

/// The terminal whose connection the pane `leaf` shows, if there's one that
/// could come back.
fn id_of(leaf: &gtk::Widget) -> Option<String> {
    FOLLOWED.with_borrow(|followed| {
        followed.iter().find(|(_, followed)| followed.leaf.upgrade().as_ref() == Some(leaf)).map(|(id, _)| id.clone())
    })
}

/// How the connection of the pane `leaf` stands, while it's down and comes
/// back by itself.
pub fn down(leaf: &gtk::Widget) -> Option<Standing> {
    Standing::of(&id_of(leaf)?).filter(Standing::reconnecting)
}

/// `down`, as `insulr pane list --json` has it.
pub fn described(leaf: &gtk::Widget) -> Option<Value> {
    let standing = down(leaf)?;
    let mut said = json!({ "trying": standing.state == State::Trying, "why": standing.why });
    if let Some(since) = standing.since {
        said["since"] = since.into();
    }
    if let Some(next) = standing.next {
        said["next"] = next.into();
    }
    Some(said)
}

/// Has the connection of the pane `leaf`, while it's down, try now, or with
/// `stop`, not come back by itself. False when it isn't down, or stays so.
pub fn tell(leaf: &gtk::Widget, stop: bool) -> bool {
    let word = if stop { Word::Stop } else { Word::Now };
    down(leaf).is_some() && id_of(leaf).is_some_and(|id| reconnect::tell(&id, &word))
}

/// Stops what's being made again in the panes whose profile doesn't want it
/// any more, after its preferences changed.
pub fn preference_changed() {
    let down = FOLLOWED.with_borrow(|followed| {
        let down = followed.values().filter(|one| one.standing.as_ref().is_some_and(Standing::reconnecting));
        down.filter_map(|one| one.leaf.upgrade()).collect::<Vec<_>>()
    });
    for leaf in down.iter().filter(|leaf| !crate::window::reconnects(leaf)) {
        tell(leaf, true);
    }
}

/// Watches the directory the connections write down how they stand in.
fn watch_directory() {
    if WATCH.with_borrow(Option::is_some) {
        return;
    }
    let Ok(dir) = reconnect::make_dir() else { return };
    let watch = gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE);
    let Ok(watch) = watch else { return };
    watch.connect_changed(|_, file, other, _| {
        for path in [Some(file), other].into_iter().flatten().filter_map(|file| file.path()) {
            let id = path.file_stem().and_then(|id| id.to_str());
            if let Some(id) = id.filter(|_| path.extension().is_some_and(|extension| extension == "json")) {
                look(id);
            }
        }
    });
    WATCH.set(Some(watch));
}

/// Looks at how the connection of terminal `id` stands now, and does what
/// its having changed asks for.
fn look(id: &str) {
    let now = Standing::of(id);
    let looked = FOLLOWED.with_borrow_mut(|followed| {
        let known = followed.get_mut(id)?;
        let Some(leaf) = known.leaf.upgrade() else {
            followed.remove(id);
            return None;
        };
        let was = std::mem::replace(&mut known.standing, now.clone());
        (was != now).then_some((leaf, was))
    });
    let Some((leaf, was)) = looked else { return };
    let state = |standing: &Option<Standing>| standing.as_ref().map(|standing| standing.state);
    if state(&now) == Some(State::Ended) || (state(&now) == Some(State::Waiting) && state(&was) != state(&now)) {
        tell_seen(id, &leaf);
    }
    match (was.filter(Standing::reconnecting), &now) {
        (None, Some(standing)) if standing.reconnecting() => {
            terminal::connection_dropped(&leaf);
            let said = json!({ "connection": standing.name, "why": standing.why });
            events::connection(events::CONNECTION_DROPPED, &leaf, said);
            // One started before the preference was turned off.
            if !crate::window::reconnects(&leaf) {
                reconnect::tell(id, &Word::Stop);
            }
        }
        (Some(was), now) if now.as_ref().is_none_or(|now| now.state == State::Connected) => {
            let kind = if now.is_some() { events::CONNECTION_BACK } else { events::CONNECTION_STOPPED };
            let down_for = was.since.map(|since| seconds_now().saturating_sub(since));
            events::connection(kind, &leaf, json!({ "connection": was.name, "duration": down_for }));
            if now.is_some() {
                crate::window::connection_back(&leaf);
            }
        }
        _ => {}
    }
    show(&leaf, now.as_ref());
}

/// Tells the connection of terminal `id` what the pane `leaf` shows last,
/// and where the shell there last said it was.
fn tell_seen(id: &str, leaf: &gtk::Widget) {
    let tell = |id: &str, leaf: &gtk::Widget| {
        let last = terminal::last_shown(leaf, LAST_LINES).unwrap_or_default();
        reconnect::tell(id, &Word::Seen { last, directory: terminal::far_directory(leaf) });
    };
    tell(id, leaf);
    let (id, leaf) = (id.to_string(), leaf.downgrade());
    glib::timeout_add_local_once(TOLD_AGAIN, move || {
        let standing = Standing::of(&id).filter(|standing| standing.state != State::Connected);
        if let (Some(leaf), Some(_)) = (leaf.upgrade(), standing) {
            tell(&id, &leaf);
        }
    });
}

/// Seconds since 1970.
fn seconds_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Shows in the pane's header that its connection comes back by itself,
/// while it's down.
fn show(leaf: &gtk::Widget, standing: Option<&Standing>) {
    let down = standing.is_some_and(Standing::reconnecting);
    if panes::tool(leaf, CHIP).is_none() {
        if !down {
            return;
        }
        panes::add_chip(leaf, &chip(leaf));
    }
    panes::show_tool(leaf, CHIP, down);
}

/// The chip that says so, which opens what it says of it.
fn chip(leaf: &gtk::Widget) -> gtk::Button {
    let chip = gtk::Button::builder()
        // Translators: On a pane whose connection dropped. Short, in capitals
        // where your language has them.
        .child(&panes::chip_content("network-wired-disconnected-symbolic", &pgettext("a chip", "RECONNECTING")))
        .visible(false)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "pane-chip", CHIP])
        .has_tooltip(true)
        .build();
    let weak = leaf.downgrade();
    chip.connect_query_tooltip(move |_, _, _, _, tooltip| {
        let said = weak.upgrade().and_then(|leaf| down(&leaf)).map(|standing| said_of(&standing, seconds_now()));
        tooltip.set_text(said.as_deref());
        said.is_some()
    });
    attach(&chip, leaf);
    chip
}

/// What the header says of a connection that stands so at `now`, in
/// seconds since 1970: why it's down, for how long, and when it's tried
/// next.
fn said_of(standing: &Standing, now: u64) -> String {
    let down_for = standing.since.map(|since| now.saturating_sub(since)).filter(|seconds| *seconds > 0);
    let dropped = match down_for {
        Some(seconds) => {
            let time = terminal::duration(Duration::from_secs(seconds));
            // Translators: {connection} is the name of a connection, which
            // dropped, and not the machine. {time} is such as "5 minutes".
            gettext!("{connection} dropped {time} ago.", connection = standing.name, time)
        }
        // Translators: {connection} is the name of a connection, which dropped,
        // and not the machine.
        None => gettext!("{connection} dropped.", connection = standing.name),
    };
    let why = standing.why.trim_end_matches(['.', ' ']);
    let next = match (standing.state, standing.next) {
        (State::Waiting, Some(next)) if next > now => {
            gettext!("It's tried again in {time}.", time = terminal::duration(Duration::from_secs(next - now)))
        }
        _ => gettext("It's being tried now."),
    };
    let next = if why.is_empty() { next } else { i18n::notes(&[why, &next]) };
    i18n::sentences(&[dropped, next])
}

/// Gives `chip` the popover a click on it opens: what's said of the
/// connection of the pane `leaf`, with what has it try now or stop.
fn attach(chip: &gtk::Button, leaf: &gtk::Widget) {
    let label = gtk::Label::builder().xalign(0.0).yalign(0.0).wrap(true).width_chars(40).max_width_chars(40).build();
    let try_now =
        gtk::Button::builder().label(gettext("Try Now")).hexpand(true).css_classes(["suggested-action"]).build();
    let stop = gtk::Button::builder().label(pgettext("an action", "Stop")).hexpand(true).build();
    // Translators: It is the pane, whose connection dropped.
    stop.set_tooltip_text(Some(&gettext("It stays as it is, until you connect again")));
    let buttons = gtk::Box::builder().spacing(6).homogeneous(true).build();
    buttons.append(&stop);
    buttons.append(&try_now);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    content.append(&label);
    content.append(&buttons);
    let popover = gtk::Popover::builder().child(&content).build();
    popover.set_parent(chip);
    for (button, stops) in [(&try_now, false), (&stop, true)] {
        let (leaf, popover) = (leaf.downgrade(), popover.downgrade());
        button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            if let Some(leaf) = leaf.upgrade() {
                tell(&leaf, stops);
                panes::focus(&leaf);
            }
        });
    }
    let update = {
        let (leaf, label, popover) = (leaf.downgrade(), label.downgrade(), popover.downgrade());
        move || {
            let (Some(label), Some(popover)) = (label.upgrade(), popover.upgrade()) else { return };
            match leaf.upgrade().and_then(|leaf| down(&leaf)) {
                Some(standing) => say(&label, &said_of(&standing, seconds_now())),
                None => popover.popdown(),
            }
        }
    };
    let weak = popover.downgrade();
    chip.connect_clicked({
        let update = update.clone();
        move |_| {
            let Some(popover) = weak.upgrade() else { return };
            // Room for as much as it mostly says.
            say(&label, "\n\n");
            update();
            popover.popup();
        }
    });
    // As the time passes, while it's open.
    let ticking: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
    popover.connect_map({
        let ticking = ticking.clone();
        move |_| {
            let update = update.clone();
            let tick = glib::timeout_add_local(Duration::from_secs(1), move || {
                update();
                glib::ControlFlow::Continue
            });
            ticking.set(Some(tick));
        }
    });
    popover.connect_unmap(move |_| {
        if let Some(tick) = ticking.take() {
            tick.remove();
        }
    });
    // Back by itself, the chip goes, and with its pane closed it's no more.
    let weak = popover.downgrade();
    chip.connect_unmap(move |_| {
        if let Some(popover) = weak.upgrade() {
            popover.popdown();
        }
    });
    let popover = popover.downgrade();
    chip.connect_destroy(move |_| {
        if let Some(popover) = popover.upgrade() {
            popover.unparent();
        }
    });
}

/// Has `label` say `said`, and be no lower than it was, so that the buttons
/// below it stay where the pointer goes to them.
fn say(label: &gtk::Label, said: &str) {
    label.set_label(said);
    let (_, width, ..) = label.measure(gtk::Orientation::Horizontal, -1);
    let (_, height, ..) = label.measure(gtk::Orientation::Vertical, width);
    label.set_height_request(height);
}

/// Has the connections look whether they're there, and try again, once the
/// computer wakes or its network changes.
pub fn watch() {
    let due: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
    let changed = move || {
        if let Some(due) = due.take() {
            due.remove();
        }
        let done = due.clone();
        due.set(Some(glib::timeout_add_local_once(SETTLES, move || {
            done.take();
            reconnect::tell_all(&Word::Look);
        })));
    };
    gio::NetworkMonitor::default().connect_network_changed({
        let changed = changed.clone();
        move |_, _| changed()
    });
    if let Err(e) = watch_addresses(changed) {
        eprintln!("insulr: can't watch this computer's addresses: {e}");
    }
    glib::spawn_future_local(async {
        // Without a logind, the network says most of it.
        let Ok(system) = gio::bus_get_future(gio::BusType::System).await else { return };
        let woke = system.subscribe_to_signal(
            Some("org.freedesktop.login1"),
            Some("org.freedesktop.login1.Manager"),
            Some("PrepareForSleep"),
            Some("/org/freedesktop/login1"),
            None,
            gio::DBusSignalFlags::NONE,
            |signal| {
                if signal.parameters.child_value(0).get::<bool>() == Some(false) {
                    reconnect::tell_all(&Word::Look);
                }
            },
        );
        // For as long as Insulr runs.
        std::mem::forget(woke);
    });
}

/// Calls `changed` whenever this computer gets an address or loses one. With
/// NetworkManager, a `gio::NetworkMonitor` says nothing of a cable pulled
/// out while there's Wi-Fi too, which leaves the connections made over the
/// cable without an answer.
fn watch_addresses(changed: impl Fn() + 'static) -> rustix::io::Result<()> {
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let kernel = rustix::net::socket_with(AddressFamily::NETLINK, SocketType::RAW, flags, None)?;
    rustix::net::bind(&kernel, &SocketAddrNetlink::new(0, ADDRESSES))?;
    let mut known = addresses();
    glib_unix::unix_fd_add_local(kernel.as_raw_fd(), glib::IOCondition::IN, move |_, _| {
        // What it says is left unread: a router that renews an address says
        // as much as one that gives a new one.
        while rustix::net::recv(&kernel, &mut [0; 4096], RecvFlags::empty()).is_ok() {}
        let now = addresses();
        if now != known {
            known = now;
            changed();
        }
        glib::ControlFlow::Continue
    });
    Ok(())
}

/// This computer's addresses, without those that only reach its own links:
/// each container that starts brings some.
fn addresses() -> BTreeSet<IpAddr> {
    let read = |name| std::fs::read_to_string(format!("/proc/self/net/{name}")).unwrap_or_default();
    let mut all = reconnect::addresses(&read("fib_trie"), &read("if_inet6"));
    all.retain(|address| !matches!(address, IpAddr::V6(address) if address.is_unicast_link_local()));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_says_why_it_is_down_and_when_it_is_tried() {
        let standing = Standing {
            state: State::Waiting,
            name: "devbox".into(),
            why: "Connection to devbox closed by remote host.".into(),
            since: Some(1000),
            next: Some(1100),
        };
        assert_eq!(
            said_of(&standing, 1060),
            "devbox dropped 1 min ago. Connection to devbox closed by remote host. It's tried again in 40 s."
        );
        let trying = Standing { state: State::Trying, why: String::new(), next: None, ..standing };
        assert_eq!(said_of(&trying, 1000), "devbox dropped. It's being tried now.");
    }
}
