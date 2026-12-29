//! Pasting into built-in terminals, as Tilix does it: the text can leave
//! out the prompts copied with it and what it ends with, and a paste with
//! sudo in it, or any with line breaks, shows the text first to change or
//! take back. Paste Special always shows it, with tabs and Windows line
//! endings to turn into spaces and Unix ones. Files and pictures on the
//! clipboard go in as their paths (see `dropped`).

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use vte::prelude::*;

use insulr_core::api::{Reply, Request};

use crate::dropped;
use crate::i18n::{Said, gettext, pgettext_noop, said};
use crate::settings::{PasteCheck, Settings};
use crate::window::asking;

/// Pastes the primary selection into `term`, as a middle click and
/// Shift+Insert do, asking first as the profile's preferences say.
pub fn paste_primary(term: &vte::Terminal, settings: &Rc<RefCell<Settings>>) {
    let (term, settings, later) = (term.clone(), settings.clone(), asking::later());
    glib::spawn_future_local(async move {
        let Ok(Some(text)) = term.primary_clipboard().read_text_future().await else { return };
        later.run(|| paste_text(&term, &settings, &text, false));
    });
}

/// Pastes the clipboard into `term`, asking first as the profile's
/// preferences say, or with `special` always.
pub fn paste(term: &vte::Terminal, settings: &Rc<RefCell<Settings>>, special: bool) {
    let (term, settings, later) = (term.clone(), settings.clone(), asking::later());
    glib::spawn_future_local(async move {
        let clipboard = term.clipboard();
        if !special
            && let Some(items) = dropped::clipboard_items(&clipboard).await
            && let Some((place, toast)) = crate::terminal::place_of(&term)
        {
            dropped::paste(&term, place, items, toast);
            return;
        }
        let Ok(Some(text)) = clipboard.read_text_future().await else { return };
        later.run(|| paste_text(&term, &settings, &text, special));
    });
}

/// Pastes `text` into `term` as `paste` does the clipboard's.
pub fn paste_text(term: &vte::Terminal, settings: &Rc<RefCell<Settings>>, text: &str, special: bool) {
    let (check, strip_prompt, strip_trailing) = {
        let s = settings.borrow();
        (s.paste_check, s.paste_strip_prompt, s.paste_strip_trailing)
    };
    let text = tidied(text, strip_prompt, strip_trailing);
    if text.is_empty() {
        return;
    }
    match why_ask(&text, check) {
        None if !special => term.paste_text(&text),
        // A program with bracketed paste on reads the lines as one paste,
        // and runs none of them until Enter. insulrd knows whether it has,
        // for a terminal it keeps.
        Some(Why::Lines) if !special && let Some(id) = crate::terminal::kept_of(term) => {
            let (term, settings, later) = (term.clone(), settings.clone(), asking::later());
            glib::spawn_future_local(async move {
                let reply = crate::daemon::call(Request::Terminal { id, wait_ms: 0 }).await;
                let bracketed = matches!(reply, Ok(Reply::Terminals { terminals })
                    if terminals.first().is_some_and(|info| info.bracketed_paste && info.ended.is_none()));
                match bracketed {
                    true => term.paste_text(&text),
                    false => later.run(|| ask(&term, &settings, &text, Some(Why::Lines))),
                }
            });
        }
        why => ask(term, settings, &text, why),
    }
}

/// Why a paste asks first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Sudo,
    Lines,
}

impl Why {
    fn says(self) -> Said {
        match self {
            // Translators: It is what's pasted. sudo is a command.
            Why::Sudo => said!("It has sudo in it."),
            // Translators: Its lines are those of what's pasted.
            Why::Lines => said!("Its lines run as they're pasted, unless the program waits."),
        }
    }
}

/// Why pasting `text` asks first, if it does. Sudo comes first, which a
/// program that waits for Enter asks about too.
fn why_ask(text: &str, check: PasteCheck) -> Option<Why> {
    match check {
        PasteCheck::Never => None,
        _ if has_sudo(text) => Some(Why::Sudo),
        PasteCheck::Lines if has_break(text) => Some(Why::Lines),
        PasteCheck::Lines | PasteCheck::Sudo => None,
    }
}

fn has_break(text: &str) -> bool {
    text.contains(['\n', '\r'])
}

/// Whether `text` has sudo in it, as a word, whether or not its line ends
/// and so runs as it's pasted.
pub fn has_sudo(text: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).any(|word| word == "sudo")
}

/// `text` without the `$ ` or `# ` prompts its lines start with, with
/// `strip_prompt`, and without the spaces and line breaks it ends with,
/// with `strip_trailing`.
pub fn tidied(text: &str, strip_prompt: bool, strip_trailing: bool) -> String {
    let mut out = if strip_prompt {
        text.split_inclusive('\n')
            .map(|line| {
                let start = line.len() - line.trim_start_matches([' ', '\t']).len();
                let (indent, rest) = line.split_at(start);
                match rest.strip_prefix("$ ").or_else(|| rest.strip_prefix("# ")) {
                    Some(command) => format!("{indent}{command}"),
                    None => line.to_string(),
                }
            })
            .collect()
    } else {
        text.to_string()
    };
    if strip_trailing {
        out.truncate(out.trim_end().len());
    }
    out
}

/// `text` with each tab as `tab_spaces` spaces (0 keeps them), and with
/// `unix_endings`, Windows line endings as Unix ones.
pub fn converted(text: &str, tab_spaces: u32, unix_endings: bool) -> String {
    let mut out = if unix_endings { text.replace("\r\n", "\n") } else { text.to_string() };
    if tab_spaces > 0 {
        out = out.replace('\t', &" ".repeat(tab_spaces as usize));
    }
    out
}

/// Shows `text` to change before it's pasted, or not pasted at all, saying
/// `why` it asks when it wasn't asked to. A command that pasted hears of it
/// as of a question when it asks why, and as of a dialog to fill in when
/// it was asked to.
fn ask(term: &vte::Terminal, settings: &Rc<RefCell<Settings>>, text: &str, why: Option<Why>) {
    let (heading, body) = match why {
        Some(why) => (said!("Paste This?"), why.says().then(said!("Change it below, or paste it as it is."))),
        None => (said!("Paste Special"), said!("Change what's pasted first.")),
    };
    let answers = [("cancel", said!("Cancel")), ("paste", pgettext_noop("an action", "Paste").said())];
    let dialog = asking::alert(heading, body, &answers);
    let buffer = gtk::TextBuffer::new(None);
    buffer.set_text(text);
    let view = gtk::TextView::builder()
        .buffer(&buffer)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(6)
        .right_margin(6)
        .build();
    crate::a11y::name(&view, &gettext("Text to paste"));
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&view)
        .min_content_height(120)
        .max_content_height(320)
        .propagate_natural_height(true)
        .css_classes(["card"])
        .build();
    let (tab_spaces, unix_endings) = {
        let s = settings.borrow();
        (s.paste_tab_spaces, s.paste_unix_endings)
    };
    let tabs = adw::SpinRow::builder()
        // Translators: Tab characters, in what's pasted.
        .title(gettext("Tabs as spaces"))
        // Translators: Tab characters, in what's pasted.
        .subtitle(gettext("How many spaces each tab becomes; 0 keeps tabs"))
        .adjustment(&gtk::Adjustment::new(f64::from(tab_spaces), 0.0, 16.0, 1.0, 4.0, 0.0))
        .build();
    let endings = adw::SwitchRow::builder()
        .title(gettext("Unix line endings"))
        .subtitle(gettext("Windows' CR LF becomes LF"))
        .active(unix_endings)
        .build();
    let options = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    options.append(&tabs);
    options.append(&endings);
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&scrolled);
    body.append(&options);
    dialog.set_extra_child(Some(&body));
    dialog.set_prefer_wide_layout(true);
    dialog.set_response_appearance("paste", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (parent, term, settings) = (term.clone(), term.clone(), settings.clone());
    let done = move |response: String| {
        let (tab_spaces, unix_endings) = (tabs.value() as u32, endings.is_active());
        {
            let mut s = settings.borrow_mut();
            if (s.paste_tab_spaces, s.paste_unix_endings) != (tab_spaces, unix_endings) {
                s.paste_tab_spaces = tab_spaces;
                s.paste_unix_endings = unix_endings;
                let _ = s.save();
            }
        }
        if response != "paste" {
            return;
        }
        let (start, end) = buffer.bounds();
        let text = converted(&buffer.text(&start, &end, false), tab_spaces, unix_endings);
        if !text.is_empty() {
            term.paste_text(&text);
            term.grab_focus();
        }
    };
    if why.is_some() {
        let about = format!("pasting into {:p}", parent.as_ptr());
        asking::choose(&dialog, &parent, &about, "paste", Vec::new(), done);
        return;
    }
    asking::waits_on(&dialog);
    crate::dialogs::choose(&dialog, Some(&parent), done);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sudo_asks_whether_its_line_ends_or_not() {
        assert!(has_sudo("sudo pacman -Syu\n"));
        assert!(has_sudo("cd /tmp\nsudo rm -rf build\nls"));
        assert!(has_sudo("echo hi; sudo -i\r"));
        assert!(has_sudo("sudo ls"));
        assert!(has_sudo("cd /srv && sudo -u www make"));
        // not sudo
        assert!(!has_sudo("echo pseudo\n"));
        assert!(!has_sudo("visudo-ish"));
        assert!(!has_sudo("ls ~/sudoers.d"));
        assert!(why_ask("sudo ls", PasteCheck::Sudo).is_some());
        // asking for line breaks asks for sudo too
        assert!(why_ask("sudo ls", PasteCheck::Lines).is_some());
        assert_eq!(why_ask("ls\nls\n", PasteCheck::Sudo), None);
        assert_eq!(why_ask("ls\nls", PasteCheck::Lines), Some(Why::Lines));
        assert_eq!(why_ask("sudo ls\nls", PasteCheck::Lines), Some(Why::Sudo));
        assert_eq!(why_ask("sudo ls\n", PasteCheck::Never), None);
    }

    #[test]
    fn prompts_and_ends_come_off() {
        assert_eq!(tidied("$ npm install\n$ npm run dev\n", true, false), "npm install\nnpm run dev\n");
        assert_eq!(tidied("  # pacman -S git\n", true, false), "  pacman -S git\n");
        // only a prompt with its space, and only when asked
        assert_eq!(tidied("$HOME/bin\n#comment\n", true, false), "$HOME/bin\n#comment\n");
        assert_eq!(tidied("$ ls\n", false, false), "$ ls\n");
        assert_eq!(tidied("ls -la \n\n", false, true), "ls -la");
        assert_eq!(tidied("$ make  \n", true, true), "make");
    }

    #[test]
    fn tabs_and_endings_convert() {
        assert_eq!(converted("a\tb\r\nc\r\n", 2, true), "a  b\nc\n");
        assert_eq!(converted("a\tb\r\n", 0, false), "a\tb\r\n");
    }
}
