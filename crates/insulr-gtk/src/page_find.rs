//! The bar that finds text in a page, above it while open, as a terminal's
//! does in its output. Each tab of a browser pane has one, and so has a
//! viewer. WebKit does the finding: it marks every match and selects the
//! one it's at, which stays selected once the bar has closed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use webkit::prelude::*;

use crate::data::Key;
use crate::i18n::{gettext, ngettext};
use crate::terminal::counted;

/// On a page's view: its bar.
const BAR_KEY: Key<Rc<Bar>> = Key::new("insulr-page-find");
/// The script world the scripts here run in.
const WORLD: &str = "insulr-find";
/// The most matches that are marked and counted, as each letter typed does
/// it again: a long page has tens of thousands of some letters.
const MOST: u32 = 1000;

/// Gives the text selected in the page when it's a line or less of it, for
/// the bar to find, and leaves the page where that begins, so that it's the
/// first match. The bar's room comes off the foot of the page, so what's
/// there moves up. Gives where the cursor is in a field too, if it's in one.
const TAKE_SELECTED: &str = "(() => {\
    const field = document.activeElement;\
    const said = { text: '', from: field?.selectionStart ?? -1, to: field?.selectionEnd ?? -1 };\
    const selection = getSelection();\
    const text = selection.toString().trim();\
    if (!text || text.length > 200 || text.includes('\\n')) return said;\
    const foot = selection.getRangeAt(0).getBoundingClientRect().bottom;\
    if (foot > innerHeight - 60) scrollBy({ top: 60, behavior: 'instant' });\
    selection.collapseToStart();\
    return { ...said, text };\
  })()";

/// With nothing selected in the page, finds from the first line that shows,
/// rather than from the top of the page, where WebKit would. What stays put
/// as the page scrolls, such as its header, isn't where it's at.
const FROM_WHAT_SHOWS: &str = "(() => {\
    const selection = getSelection();\
    if (selection.type === 'Range' || document.activeElement?.matches('iframe, frame')) return;\
    const stays = (e) => !!e && (/fixed|sticky/.test(getComputedStyle(e).position) || stays(e.parentElement));\
    for (let y = 1; y < innerHeight; y += 20) {\
      const at = document.caretRangeFromPoint(innerWidth / 2, y);\
      if (!at || stays(at.startContainer.parentElement)) continue;\
      selection.removeAllRanges();\
      selection.addRange(at);\
      selection.modify('move', 'backward', 'lineboundary');\
      return;\
    }\
  })()";

/// The match it's at, which is what's selected, tells from the others WebKit
/// marks in yellow: in the page's own selection color it hardly does.
const MARK: &str = "::selection { background-color: #ff9632 !important; color: black !important; }";

/// In PDF.js, which shows PDFs: opens its own find bar when asked to, or goes
/// on from what's typed there. It has only the text of the pages near what
/// shows, so WebKit would miss the rest. WebKit tells it that the app finds,
/// with which its bar doesn't count matches or open with Ctrl+F, so that's
/// kept from being set.
const IN_PDF: &str = "addEventListener('DOMContentLoaded', () => {\
    const kept = { value: false, writable: false, configurable: false };\
    Object.defineProperty(PDFViewerApplication, 'supportsIntegratedFind', kept);\
  });\
  addEventListener('message', (event) => {\
    const { insulrFind } = event.data ?? {};\
    if (!insulrFind) return;\
    event.stopImmediatePropagation();\
    const bar = PDFViewerApplication.findBar;\
    if (insulrFind === 'toggle' && bar.opened) bar.close();\
    else if (insulrFind.startsWith('step') && bar.findField.value) bar.dispatchEvent('again', insulrFind === 'step back');\
    else bar.open();\
  })";
/// Where PDF.js runs, in a frame of its own.
const PDF_FRAME: &str = "webkit-pdfjs-viewer://pdfjs/*";

struct Bar {
    revealer: gtk::Revealer,
    entry: gtk::SearchEntry,
    case: gtk::ToggleButton,
    /// How many times what's typed is in the page.
    count: gtk::Label,
    /// What was looked for last.
    sought: RefCell<glib::GString>,
    /// What's typed has changed since then, if only to be the same again.
    typed: Cell<bool>,
    /// All of what's typed was selected as it was looked for.
    selected: Cell<bool>,
    /// The page has yet to say what's selected in it, so what was typed
    /// before isn't selected either. What's typed replaces it all the same.
    waiting: Cell<bool>,
    /// What was selected in the field that had the focus as it opened, or
    /// where the cursor was there. Less than 0 when none had it.
    field: Cell<(i32, i32)>,
    /// `MARK`, in the page while it's open.
    mark: webkit::UserStyleSheet,
    view: glib::WeakRef<webkit::WebView>,
}

impl Bar {
    fn new(view: &webkit::WebView) -> Rc<Bar> {
        let entry = gtk::SearchEntry::builder().placeholder_text(gettext("Find in the page")).hexpand(true).build();
        crate::a11y::name_entry(&entry);
        let case = gtk::ToggleButton::builder()
            // Not translated: letters as a picture of what it does.
            .label("Aa")
            .tooltip_text(gettext("Match case"))
            .css_classes(["flat", "pane-button"])
            .build();
        let button = |icon: &str, tip: &str| {
            gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat", "pane-button"]).build()
        };
        let previous = button("go-up-symbolic", &gettext("Previous match (Shift+Enter)"));
        let next = button("go-down-symbolic", &gettext("Next match (Enter)"));
        let close = button("window-close-symbolic", &gettext("Close (Esc)"));
        let count = gtk::Label::builder().visible(false).css_classes(["caption", "dim-label", "numeric"]).build();
        crate::a11y::say_changes(&count);
        let bar = gtk::Box::builder().spacing(4).css_classes(["find-bar"]).build();
        for w in [entry.upcast_ref::<gtk::Widget>(), count.upcast_ref(), case.upcast_ref()] {
            bar.append(w);
        }
        for w in [&previous, &next, &close] {
            bar.append(w);
        }
        // Clipped in a narrow pane, as a terminal's is.
        let bar = gtk::ScrolledWindow::builder()
            .child(&bar)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .build();
        let revealer = gtk::Revealer::builder().child(&bar).reveal_child(false).build();
        if let Some(manager) = view.user_content_manager() {
            manager.add_script(&webkit::UserScript::new(
                IN_PDF,
                webkit::UserContentInjectedFrames::AllFrames,
                webkit::UserScriptInjectionTime::Start,
                &[PDF_FRAME],
                &[],
            ));
        }
        let mark = webkit::UserStyleSheet::new(
            MARK,
            webkit::UserContentInjectedFrames::AllFrames,
            webkit::UserStyleLevel::User,
            &[],
            &[],
        );
        let bar = Rc::new(Bar {
            revealer,
            entry,
            case,
            count,
            sought: RefCell::default(),
            typed: Cell::default(),
            selected: Cell::default(),
            waiting: Cell::default(),
            field: Cell::new((-1, -1)),
            mark,
            view: view.downgrade(),
        });
        let weak = Rc::downgrade(&bar);
        let with = move |f: fn(&Rc<Bar>)| {
            let weak = weak.clone();
            move || {
                if let Some(bar) = weak.upgrade() {
                    f(&bar);
                }
            }
        };
        if let Some(text) = bar.entry.delegate().and_downcast::<gtk::Text>() {
            let weak = Rc::downgrade(&bar);
            text.connect_insert_text(move |text, _, position| {
                if weak.upgrade().is_some_and(|bar| bar.waiting.take()) {
                    text.delete_text(0, -1);
                    *position = 0;
                }
            });
        }
        let typed = with(|b| b.typed.set(true));
        bar.entry.connect_changed(move |_| typed());
        let changed = with(|b| b.changed());
        bar.entry.connect_search_changed(move |_| changed());
        let again = with(|b| b.look(false));
        bar.case.connect_toggled(move |_| again());
        let on = with(|b| b.step(false));
        bar.entry.connect_activate(move |_| on());
        let on = with(|b| b.step(false));
        bar.entry.connect_next_match(move |_| on());
        let on = with(|b| b.step(false));
        next.connect_clicked(move |_| on());
        let back = with(|b| b.step(true));
        bar.entry.connect_previous_match(move |_| back());
        let back = with(|b| b.step(true));
        previous.connect_clicked(move |_| back());
        let shut = with(|b| b.close());
        bar.entry.connect_stop_search(move |_| shut());
        let shut = with(|b| b.close());
        close.connect_clicked(move |_| shut());
        // Shift+Enter goes the other way, and F3 as Enter does.
        let keys = gtk::EventControllerKey::new();
        let (on, back) = (with(|b| b.step(false)), with(|b| b.step(true)));
        keys.connect_key_pressed(move |_, key, _, state| {
            match (key, state.contains(gdk::ModifierType::SHIFT_MASK)) {
                (gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::F3, true) => back(),
                (gdk::Key::F3, false) => on(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        bar.entry.add_controller(keys);

        if let Some(find) = view.find_controller() {
            let weak = Rc::downgrade(&bar);
            let found = move |n: u32| {
                if let Some(bar) = weak.upgrade() {
                    bar.found(n);
                }
            };
            let f = found.clone();
            find.connect_found_text(move |_, n| f(n));
            let f = found.clone();
            find.connect_counted_matches(move |_, n| f(n));
            find.connect_failed_to_find_text(move |_| found(0));
        }
        // Another page is counted, and stays where it is until the next
        // match is asked for. A PDF has a bar of its own.
        let weak = Rc::downgrade(&bar);
        view.connect_load_changed(move |view, event| {
            let Some(bar) = weak.upgrade() else { return };
            match event {
                webkit::LoadEvent::Committed if bar.is_open() && is_pdf(view) => {
                    let had_focus = bar.revealer.focus_child().is_some();
                    bar.hide();
                    if had_focus {
                        view.grab_focus();
                    }
                }
                webkit::LoadEvent::Committed => bar.say_nothing(),
                webkit::LoadEvent::Finished => bar.recount(),
                _ => {}
            }
        });
        bar
    }

    fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }

    /// Opens it, or goes back to it, with what's typed selected. It starts
    /// with what's selected in the page, else with what it found last.
    fn open(self: &Rc<Self>) {
        let was_open = self.is_open();
        let Some(text) = self.entry.delegate().and_downcast::<gtk::Text>() else { return };
        if was_open && text.has_focus() {
            return self.entry.select_region(0, -1);
        }
        self.revealer.set_reveal_child(true);
        // What's typed is selected once the page has said what is there: both
        // are the primary selection, and the page lets go of its own when
        // that's changed from under it.
        text.grab_focus_without_selecting();
        let Some(view) = self.view.upgrade() else { return };
        if let Some(manager) = view.user_content_manager().filter(|_| !was_open) {
            manager.add_style_sheet(&self.mark);
        }
        let there = self.entry.text();
        self.waiting.set(true);
        let weak = Rc::downgrade(self);
        view.evaluate_javascript(TAKE_SELECTED, Some(WORLD), None, None::<&gio::Cancellable>, move |said| {
            let Some(bar) = weak.upgrade() else { return };
            // Something has been typed meanwhile.
            let typed = !bar.waiting.take();
            if !bar.is_open() {
                return;
            }
            let said = |name: &str| said.as_ref().ok().and_then(|said| said.object_get_property(name));
            let at = |name: &str| said(name).map_or(-1, |at| at.to_int32());
            bar.field.set((at("from"), at("to")));
            if typed || bar.entry.text() != there {
                return;
            }
            let taken = said("text").map(|text| text.to_str()).unwrap_or_default();
            // The match it's at may differ in case from what's typed.
            if !taken.is_empty() && taken.to_lowercase() != there.to_lowercase() {
                bar.entry.set_text(&taken);
            }
            bar.entry.select_region(0, -1);
            if !taken.is_empty() {
                bar.search(false);
            } else if !was_open {
                bar.look(false);
            }
        });
    }

    /// Closes it, with the focus back on the page and the match it's at
    /// still selected there.
    fn close(&self) {
        self.hide();
        if let Some(view) = self.view.upgrade() {
            view.grab_focus();
        }
    }

    fn hide(&self) {
        self.revealer.set_reveal_child(false);
        let Some(view) = self.view.upgrade() else { return };
        if let Some(manager) = view.user_content_manager() {
            manager.remove_style_sheet(&self.mark);
        }
        if let Some(find) = view.find_controller() {
            find.search_finish();
        }
        // The cursor is gone from the field it was in when nothing was found.
        if let (from @ 0.., to) = self.field.get() {
            let back = format!("document.activeElement?.setSelectionRange?.({from}, {to})");
            run(&view, &format!("if (!getSelection().rangeCount) {back}"));
        }
    }

    /// Finds what's typed now, unless Enter has already.
    fn changed(&self) {
        if !self.is_open() || !self.typed.get() {
            return;
        }
        let Some(view) = self.view.upgrade() else { return };
        let text = self.entry.text();
        if text.is_empty() {
            run(&view, "getSelection().empty()");
        } else if text == *self.sought.borrow() {
            // It stays at the match it's at, where Enter would go on.
            run(&view, "getSelection().collapseToStart()");
        }
        self.look(false);
    }

    /// Goes to the next match, or with `back` the one before. With nothing
    /// to find yet, opens the bar.
    fn step(self: &Rc<Self>, back: bool) {
        match self.entry.text().is_empty() {
            true => self.open(),
            false => self.look(back),
        }
    }

    /// Finds what's typed from what's selected in the page, else from what
    /// shows of it, or with `back` the other way.
    fn look(&self, back: bool) {
        if let Some(view) = self.view.upgrade().filter(|_| !self.entry.text().is_empty()) {
            run(&view, FROM_WHAT_SHOWS);
        }
        self.search(back);
    }

    /// Finds what's typed from where the page is at, round again at either
    /// end: the match there while that isn't what was found last, else the
    /// next. With nothing typed, no match is marked.
    fn search(&self, back: bool) {
        let Some(find) = self.view.upgrade().and_then(|view| view.find_controller()) else { return };
        let text = self.entry.text();
        self.typed.set(false);
        self.sought.replace(text.clone());
        if text.is_empty() {
            self.say_nothing();
            find.search_finish();
            return;
        }
        self.selected.set(self.entry.selection_bounds() == Some((0, text.chars().count() as i32)));
        find.search(&text, self.options(back).bits(), MOST);
        // The matches are marked only while it's open.
        if !self.is_open() {
            find.search_finish();
        }
    }

    fn options(&self, back: bool) -> webkit::FindOptions {
        let mut options = webkit::FindOptions::WRAP_AROUND;
        options.set(webkit::FindOptions::CASE_INSENSITIVE, !self.case.is_active());
        options.set(webkit::FindOptions::BACKWARDS, back);
        options
    }

    /// Counts what's typed in the page there is now.
    fn recount(&self) {
        let Some(find) = self.view.upgrade().and_then(|view| view.find_controller()) else { return };
        if self.is_open() && !self.entry.text().is_empty() {
            find.count_matches(&self.entry.text(), self.options(false).bits(), MOST);
        }
    }

    /// Says how many matches there are.
    fn found(&self, n: u32) {
        // For what has been cleared since.
        if self.entry.text().is_empty() {
            return;
        }
        // WebKit's for more than were asked for.
        self.count.set_label(&match n {
            // Translators: More matches than are counted.
            u32::MAX => ngettext!("{n}+ match", "{n}+ matches", MOST as usize),
            n => counted(n as usize),
        });
        self.count.set_visible(true);
        // The match selected in the page is the primary selection now, which
        // takes it from what's typed.
        if self.selected.take() && !self.typed.get() {
            self.entry.select_region(0, -1);
        }
        match n {
            0 => self.entry.add_css_class("error"),
            _ => self.entry.remove_css_class("error"),
        }
    }

    fn say_nothing(&self) {
        self.count.set_visible(false);
        self.entry.remove_css_class("error");
    }
}

fn is_pdf(view: &webkit::WebView) -> bool {
    let response = view.main_resource().and_then(|r| r.response());
    response.and_then(|r| r.mime_type()).is_some_and(|mime| mime == "application/pdf")
}

/// Has PDF.js do `what` in the page in `view`, as `IN_PDF` has it. False when
/// that isn't a PDF.
fn in_pdf(view: &webkit::WebView, what: &str) -> bool {
    let is_pdf = is_pdf(view);
    if is_pdf {
        view.grab_focus();
        run(view, &format!("frames[0]?.postMessage({{ insulrFind: '{what}' }}, '*')"));
    }
    is_pdf
}

fn run(view: &webkit::WebView, script: &str) {
    view.evaluate_javascript(script, Some(WORLD), None, None::<&gio::Cancellable>, |_| {});
}

/// Makes the bar for the page in `view`, to go above it.
pub fn bar_for(view: &webkit::WebView) -> gtk::Widget {
    let bar = Bar::new(view);
    let revealer = bar.revealer.clone();
    BAR_KEY.set(view, bar);
    revealer.upcast()
}

/// Opens the bar of the page in `view`, or goes back to it.
pub fn open(view: &webkit::WebView) {
    if !in_pdf(view, "open")
        && let Some(bar) = BAR_KEY.get(view)
    {
        bar.open();
    }
}

/// Opens the bar of the page in `view`, or closes it when it's open.
pub fn toggle(view: &webkit::WebView) {
    match BAR_KEY.get(view) {
        Some(bar) if bar.is_open() => bar.close(),
        _ if in_pdf(view, "toggle") => {}
        _ => open(view),
    }
}

/// Closes the bar of the page in `view` if it's open.
pub fn close(view: &webkit::WebView) {
    if let Some(bar) = BAR_KEY.get(view).filter(|bar| bar.is_open()) {
        bar.close();
    }
}

/// Goes to the next match in the page in `view`, or with `back` the one
/// before, whether its bar is open or not.
pub fn step(view: &webkit::WebView, back: bool) {
    if !in_pdf(view, if back { "step back" } else { "step" })
        && let Some(bar) = BAR_KEY.get(view)
    {
        bar.step(back);
    }
}
