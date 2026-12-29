//! Room for texts that are longer than their place, as German's and
//! French's often are where the English fits. Those that can't have more
//! room say all of it under the pointer.

use adw::prelude::*;
use gtk::{gio, glib, pango};

use crate::data::Key;

/// Has a text in `widget` that's cut off, as long as it is, show whole while
/// the pointer is over it, or over the button it's in.
pub fn whole_under_pointer(widget: &impl IsA<gtk::Widget>) {
    widget.set_has_tooltip(true);
    widget.connect_query_tooltip(|widget, x, y, keyboard, tooltip| {
        let widget = widget.upcast_ref::<gtk::Widget>();
        let at = match keyboard {
            true => widget.root().and_then(|root| root.focus()),
            false => widget.pick(f64::from(x), f64::from(y), gtk::PickFlags::NON_TARGETABLE),
        };
        let whole = at.filter(|at| at == widget || at.is_ancestor(widget)).and_then(|at| {
            let mut around = std::iter::successors(Some(at), |at| {
                (at != widget && !at.is::<gtk::Button>()).then(|| at.parent()).flatten()
            });
            around.find_map(|at| cut_in(&at))
        });
        tooltip.set_text(whole.as_deref());
        whole.is_some()
    });
}

/// The first text shown in `widget` that's cut off.
fn cut_in(widget: &gtk::Widget) -> Option<String> {
    if !widget.is_mapped() {
        return None;
    }
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.layout().is_ellipsized()
    {
        return Some(label.text().into());
    }
    children(widget).find_map(|child| cut_in(&child))
}

fn children(widget: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> + use<> {
    std::iter::successors(widget.first_child(), |child| child.next_sibling())
}

fn label_in(widget: &gtk::Widget, class: &str) -> Option<gtk::Label> {
    match widget.downcast_ref::<gtk::Label>().filter(|label| label.has_css_class(class)) {
        Some(label) => Some(label.clone()),
        None => children(widget).find_map(|child| label_in(&child, class)),
    }
}

/// Where toasts show, each on more lines when it's wider than that.
pub fn toasts() -> adw::ToastOverlay {
    let overlay = adw::ToastOverlay::new();
    let shown = overlay.observe_children();
    let weak = overlay.downgrade();
    shown.connect_items_changed(move |shown, at, _, added| {
        let Some(overlay) = weak.upgrade() else { return };
        for toast in (at..at + added).filter_map(|i| shown.item(i).and_downcast::<gtk::Widget>()) {
            if toast.css_name() != "toast" {
                continue;
            }
            // One said before the window has been laid out waits for that.
            let weak = overlay.downgrade();
            match overlay.width() {
                0 => drop(toast.add_tick_callback(move |toast, _| match weak.upgrade() {
                    Some(overlay) if overlay.width() == 0 => glib::ControlFlow::Continue,
                    overlay => {
                        overlay.inspect(|overlay| fold(toast, overlay.width()));
                        glib::ControlFlow::Break
                    }
                })),
                width => fold(&toast, width),
            }
        }
    });
    SHOWN.set(&overlay, shown);
    overlay
}

/// Has `toast` be on as many lines as it takes to fit in `width`.
/// libadwaita cuts it off, and measures it at its natural width alone, so
/// that has to be one that fits.
fn fold(toast: &gtk::Widget, width: i32) {
    const MOST_LINES: i32 = 4;
    let Some(label) = label_in(toast, "heading") else { return };
    let natural = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Horizontal, -1).1;
    let text = natural(label.upcast_ref());
    let room = width - (natural(toast) - text);
    if text <= room || room <= 0 {
        return;
    }
    label.set_single_line_mode(false);
    label.set_wrap(true);
    label.set_lines(MOST_LINES);
    // As wide as its lines are when they're about as long as each other,
    // with some more for words that don't end just there.
    let lines = (text + room - 1) / room;
    label.set_max_width_chars((text / lines * 11 / 10).min(room) / char_width(&label));
}

/// How wide GTK takes a character to be in `label`, in pixels.
fn char_width(label: &gtk::Label) -> i32 {
    let metrics = label.pango_context().metrics(None, None);
    (metrics.approximate_char_width().max(metrics.approximate_digit_width()) / pango::SCALE).max(1)
}

/// On the overlay of `toasts`: its children, which are only watched while
/// something has them.
const SHOWN: Key<gio::ListModel> = Key::new("insulr-toasts-shown");

/// Has `row` show the whole of what's picked where it fits, and a good part
/// of it where it doesn't: by itself it cuts it off at 20 characters or so,
/// in the list to pick from too, and beside a long subtitle at none.
pub fn whole_choices(row: &adw::ComboRow) {
    if let Some(factory) = row.factory().and_downcast::<gtk::SignalListItemFactory>() {
        factory.connect_setup(|_, item| {
            if let Some(shown) = item.downcast_ref::<gtk::ListItem>().and_then(|item| item.child()) {
                unlimited(&shown);
            }
        });
    }
    unlimited(row.upcast_ref());
}

/// Has the labels in `widget` ask for all the width their text takes, and
/// keep the width of 20 characters of it, but for those that never had a
/// limit.
fn unlimited(widget: &gtk::Widget) {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.max_width_chars() > 0
    {
        label.set_max_width_chars(-1);
        let keep = |label: &gtk::Label| {
            let text = label.create_pango_layout(Some(&label.label())).pixel_size().0;
            label.set_width_chars((text / char_width(label)).min(20));
        };
        keep(label);
        label.connect_label_notify(keep);
    }
    children(widget).for_each(|child| unlimited(&child));
}
