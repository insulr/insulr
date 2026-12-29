//! Finds the controls of a story that a screen reader has nothing to call
//! by: the check fails a story with one, so that a new button with only an
//! icon, or a new row, isn't left without a name.
//!
//! GTK doesn't give the name it works out, so this looks for what it takes
//! one from, as `gtk_at_context_get_name` does: a label or a relation to one,
//! for some roles what's written inside, and last the tooltip.

use gtk::prelude::*;
use gtk::{AccessibleProperty, AccessibleRelation, AccessibleRole};

/// The roles of what someone acts on or is told by, which say nothing
/// without a name.
const NAMED: [AccessibleRole; 19] = [
    AccessibleRole::AlertDialog,
    AccessibleRole::Button,
    AccessibleRole::Checkbox,
    AccessibleRole::ComboBox,
    AccessibleRole::Dialog,
    AccessibleRole::Link,
    AccessibleRole::MenuItem,
    AccessibleRole::Meter,
    AccessibleRole::Option,
    AccessibleRole::ProgressBar,
    AccessibleRole::Radio,
    AccessibleRole::SearchBox,
    AccessibleRole::Slider,
    AccessibleRole::SpinButton,
    AccessibleRole::Switch,
    AccessibleRole::Tab,
    AccessibleRole::Terminal,
    AccessibleRole::TextBox,
    AccessibleRole::ToggleButton,
];

/// Those of them that take their name from what's written inside.
const FROM_CONTENT: [AccessibleRole; 8] = [
    AccessibleRole::Button,
    AccessibleRole::Checkbox,
    AccessibleRole::Link,
    AccessibleRole::MenuItem,
    AccessibleRole::Option,
    AccessibleRole::Radio,
    AccessibleRole::Switch,
    AccessibleRole::Tab,
];

/// GTK's and libadwaita's own widgets that are made of others, which have
/// their names from the whole.
const WHOLE: [&str; 10] = [
    "AdwComboRow",
    "AdwTabBar",
    "AdwViewSwitcher",
    "GtkDropDown",
    "GtkEntry",
    "GtkMenuButton",
    "GtkPasswordEntry",
    "GtkSearchEntry",
    "GtkSpinButton",
    "GtkWindowControls",
];

/// Whether GTK keeps what a screen reader would be told, which it doesn't
/// with accessibility off.
pub(super) fn can_tell() -> bool {
    let named = gtk::Button::new();
    crate::a11y::name(&named, "Named");
    gtk::test_accessible_has_property(&named, AccessibleProperty::Label)
}

/// What's wrong with each control in `root` that has no name, or that a
/// screen reader doesn't find, as it doesn't anything in a widget that only
/// presents.
pub(super) fn nameless(root: &gtk::Widget) -> Vec<String> {
    let mut found = Vec::new();
    look(root, &mut found);
    found
}

fn look(widget: &gtk::Widget, found: &mut Vec<String>) {
    if !widget.is_mapped() {
        return;
    }
    let role = widget.accessible_role();
    // The row an expander row is has its title's row in it, which the focus
    // goes to.
    let row = role == AccessibleRole::ListItem && widget.is_focusable() && !widget.is::<adw::ExpanderRow>();
    if (NAMED.contains(&role) || row) && !is_named(widget) {
        found.push(format!("a screen reader has no name for {}", described(widget)));
    }
    if matches!(role, AccessibleRole::Presentation | AccessibleRole::None) && children(widget).any(|c| controls(&c)) {
        found.push(format!("a screen reader doesn't find what's in {}", described(widget)));
        return;
    }
    if !WHOLE.contains(&widget.type_().name()) {
        children(widget).for_each(|child| look(&child, found));
    }
}

/// Whether `widget` is a control, or has one in it.
fn controls(widget: &gtk::Widget) -> bool {
    let role = widget.accessible_role();
    widget.is_mapped()
        && (NAMED.contains(&role) || role == AccessibleRole::Tab || children(widget).any(|child| controls(&child)))
}

fn is_named(widget: &gtk::Widget) -> bool {
    labeled(widget) || (FROM_CONTENT.contains(&widget.accessible_role()) && children(widget).any(|child| says(&child)))
}

fn labeled(widget: &gtk::Widget) -> bool {
    gtk::test_accessible_has_relation(widget, AccessibleRelation::LabelledBy)
        || gtk::test_accessible_has_property(widget, AccessibleProperty::Label)
        || widget.tooltip_text().is_some_and(|text| !text.trim().is_empty())
}

/// Whether what's in `widget` gives a name to what it's in.
fn says(widget: &gtk::Widget) -> bool {
    match widget.downcast_ref::<gtk::Label>() {
        _ if !widget.is_visible() => false,
        Some(label) => !label.text().trim().is_empty(),
        None => labeled(widget) || children(widget).any(|child| says(&child)),
    }
}

fn children(widget: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> + use<> {
    std::iter::successors(widget.first_child(), |child| child.next_sibling())
}

/// `widget`'s type, its classes, and the types of what it's in, to find it
/// by.
fn described(widget: &gtk::Widget) -> String {
    let classes: String = widget.css_classes().iter().map(|class| format!(".{class}")).collect();
    let within: Vec<&str> =
        std::iter::successors(widget.parent(), |up| up.parent()).take(3).map(|up| up.type_().name()).collect();
    format!("{}{classes} in {}", widget.type_().name(), within.join(" in "))
}
