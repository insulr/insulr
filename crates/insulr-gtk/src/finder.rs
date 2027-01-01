//! Finding a file or folder by typing, as fzf does: a few letters of its
//! path under a folder, matched fuzzily and ranked, or a path typed out
//! from `/`, `~`, or that directory with `./` or `../`, completed with Tab.
//! Viewers' launchers show one, and `pick` shows one in a dialog of its
//! own, with the desktop's file chooser a button away. What's typed stays where it is, on top: the results
//! scroll in a place of their own under it, however many there are, and
//! while nothing's typed, what the finder was given to offer is listed
//! there to pick from the same way.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, mpsc};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::data::keep;
use crate::editing;
use crate::i18n::{Said, gettext};
use crate::window::asking;

/// What a finder finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Files,
    Folders,
}

/// The most results shown at once.
const SHOWN: usize = 50;
/// How much of a folder's tree the finder reads, and how deep.
const MOST_ENTRIES: usize = 200_000;
const DEEPEST: usize = 16;

/// One path found under the finder's folder, relative to it.
struct Entry {
    path: String,
    dir: bool,
}

/// A path to show, with the positions of the characters that matched.
#[derive(Debug, Clone)]
struct Found {
    /// As shown, and as the entry's text takes it on Tab.
    shown: String,
    path: PathBuf,
    dir: bool,
    positions: Vec<usize>,
}

pub struct Finder {
    /// What's typed, with any buttons beside it, over the results.
    pub widget: gtk::Box,
    pub bar: gtk::Box,
    pub entry: gtk::Entry,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    base: PathBuf,
    want: Want,
    /// Directories not worth looking in, by name, such as tools' caches and
    /// dependencies, as the profile's Preferences say.
    skipped: Vec<String>,
    /// What's typed goes to the matcher, which matches it against the index
    /// in a thread of its own (see `matcher`), and answers with the number
    /// it was asked with.
    requests: mpsc::Sender<(u64, String)>,
    asked: Arc<AtomicU64>,
    found: RefCell<Vec<Found>>,
    /// What's listed while nothing's typed (see `offer`).
    offered: RefCell<Vec<Found>>,
    /// Whether the index is still being read.
    reading: Cell<bool>,
    /// Matching again once more of the index has come in.
    pending: RefCell<Option<glib::SourceId>>,
    on_pick: Rc<dyn Fn(PathBuf)>,
}

impl Finder {
    /// A finder for what's under `base`, leaving out the directories called
    /// what `skipped` names, which calls `on_pick` with what's picked.
    pub fn new(base: &Path, want: Want, skipped: Vec<String>, on_pick: impl Fn(PathBuf) + 'static) -> Rc<Finder> {
        let index: Arc<RwLock<Vec<Entry>>> = Arc::default();
        let finder = Finder::over(base, want, skipped, index.clone(), on_pick);
        finder.read_index(index);
        finder
    }

    /// A finder of `paths` alone, each under `base` with whether it's a
    /// directory, as if it had read them there, for the storybook. With
    /// `reading`, it's as if it were still reading more.
    pub fn of_paths(
        base: &Path,
        want: Want,
        paths: &[(&str, bool)],
        reading: bool,
        on_pick: impl Fn(PathBuf) + 'static,
    ) -> Rc<Finder> {
        let entries = paths.iter().map(|(path, dir)| Entry { path: path.to_string(), dir: *dir }).collect();
        let finder = Finder::over(base, want, Vec::new(), Arc::new(RwLock::new(entries)), on_pick);
        finder.reading.set(reading);
        finder
    }

    /// A finder that matches what's typed against `index`, as it's read.
    fn over(
        base: &Path,
        want: Want,
        skipped: Vec<String>,
        index: Arc<RwLock<Vec<Entry>>>,
        on_pick: impl Fn(PathBuf) + 'static,
    ) -> Rc<Finder> {
        let placeholder = match want {
            Want::Files => gettext("Type to find a file, or a path from / or ~"),
            Want::Folders => gettext("Type to find a directory, or a path from / or ~"),
        };
        let entry = gtk::Entry::builder()
            .placeholder_text(placeholder)
            .primary_icon_name("system-search-symbolic")
            .hexpand(true)
            .build();
        crate::longer::whole_under_pointer(&entry);
        let bar = gtk::Box::builder().spacing(6).build();
        bar.append(&entry);
        let list =
            gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["finder-list"]).build();
        crate::a11y::picks_from(&entry, &list);
        let scroll =
            gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        let widget = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        widget.append(&bar);
        widget.append(&scroll);
        let (requests, asked_for) = mpsc::channel();
        let (answers, answered) = async_channel::unbounded();
        let asked = Arc::new(AtomicU64::new(0));
        {
            let (base, asked) = (base.to_owned(), asked.clone());
            std::thread::spawn(move || matcher(&base, &index, &asked_for, &asked, &answers));
        }
        let finder = Rc::new(Finder {
            widget,
            bar,
            entry,
            list,
            scroll,
            base: base.to_owned(),
            want,
            skipped,
            requests,
            asked,
            found: RefCell::default(),
            offered: RefCell::default(),
            reading: Cell::new(true),
            pending: RefCell::default(),
            on_pick: Rc::new(on_pick),
        });
        finder.connect();
        finder.show(Vec::new());
        // The matcher's answers, shown unless something else has been typed
        // since.
        let weak = Rc::downgrade(&finder);
        glib::spawn_future_local(async move {
            while let Ok((number, found)) = answered.recv().await {
                let Some(finder) = weak.upgrade() else { return };
                if number == finder.asked.load(Ordering::Relaxed) {
                    finder.show(found);
                }
            }
        });
        finder
    }

    /// Lists `paths` while nothing's typed, to pick from as from what's
    /// found, in place of the hint about its keys.
    pub fn offer(&self, paths: &[PathBuf]) {
        let offered = paths.iter().map(|path| {
            let shown = match path.strip_prefix(&self.base) {
                Ok(inside) => inside.display().to_string(),
                Err(_) => tilde(path, path.is_dir()),
            };
            Found { shown, path: path.clone(), dir: path.is_dir(), positions: Vec::new() }
        });
        *self.offered.borrow_mut() = offered.collect();
        if self.entry.text().is_empty() {
            self.show(self.offered.borrow().clone());
        }
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            if let Some(finder) = weak.upgrade() {
                finder.refresh();
            }
        });
        let weak = Rc::downgrade(self);
        self.entry.connect_activate(move |_| {
            if let Some(finder) = weak.upgrade() {
                finder.activate(None);
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            if let Some(finder) = weak.upgrade() {
                finder.activate(usize::try_from(row.index()).ok());
            }
        });
        // Up and Down move through the results, Tab completes the one
        // picked, and the rest edit what's typed as a shell does.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(finder) = weak.upgrade() else { return glib::Propagation::Proceed };
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            match key {
                gdk::Key::Down | gdk::Key::KP_Down => finder.step(1),
                gdk::Key::Up | gdk::Key::KP_Up => finder.step(-1),
                gdk::Key::n if ctrl => finder.step(1),
                gdk::Key::p if ctrl => finder.step(-1),
                gdk::Key::Page_Down | gdk::Key::KP_Page_Down => finder.page(1),
                gdk::Key::Page_Up | gdk::Key::KP_Page_Up => finder.page(-1),
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab if !finder.found.borrow().is_empty() => finder.complete(),
                _ if editing::key(&finder.entry, key, state) => {}
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.entry.add_controller(keys);
    }

    /// Reads the tree under the folder into `index` in the background,
    /// matching what's typed again as more comes in.
    fn read_index(self: &Rc<Self>, index: Arc<RwLock<Vec<Entry>>>) {
        let (send, receive) = async_channel::unbounded::<()>();
        let (base, want, skipped) = (self.base.clone(), self.want, self.skipped.clone());
        std::thread::spawn(move || walk(&base, want, &skipped, &index, &send));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while receive.recv().await.is_ok() {
                let Some(finder) = weak.upgrade() else { return };
                finder.refresh_soon();
            }
            if let Some(finder) = weak.upgrade() {
                finder.reading.set(false);
                finder.refresh_soon();
            }
        });
    }

    /// Matches what's typed against the index again in a moment, while
    /// more of it comes in.
    fn refresh_soon(self: &Rc<Self>) {
        let text = self.entry.text();
        if text.is_empty() || is_typed_path(&text) || self.pending.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            if let Some(finder) = weak.upgrade() {
                finder.pending.take();
                finder.refresh();
            }
        });
        *self.pending.borrow_mut() = Some(id);
    }

    /// Matches what's typed: a path typed out lists what's in its folder
    /// now, and anything else goes to the matcher, whose answer shows once
    /// it comes, the results so far staying until then.
    fn refresh(&self) {
        let text = self.entry.text().to_string();
        let number = self.asked.fetch_add(1, Ordering::Relaxed) + 1;
        if text.is_empty() {
            self.show(self.offered.borrow().clone());
        } else if is_typed_path(&text) {
            self.show(self.in_typed_folder(&text));
        } else {
            let _ = self.requests.send((number, text.clone()));
        }
    }

    /// What's in the folder of the path typed, matching what follows its
    /// last slash. For folders, the folder typed itself first.
    fn in_typed_folder(&self, text: &str) -> Vec<Found> {
        let (folder, leaf) = text.rsplit_once('/').map_or(("", text), |(f, l)| (f, l));
        let folder_shown = format!("{folder}/");
        let Some(dir) = expand(&folder_shown, &self.base) else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
        let hidden = leaf.starts_with('.');
        let mut scored: Vec<(i64, Found)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let is_dir = e.path().is_dir();
                if (name.starts_with('.') && !hidden) || (self.want == Want::Folders && !is_dir) {
                    return None;
                }
                let (score, positions) = if leaf.is_empty() { (0, Vec::new()) } else { fuzzy(leaf, &name, true)? };
                let offset = folder_shown.chars().count();
                let shown = format!("{folder_shown}{name}{}", if is_dir { "/" } else { "" });
                let positions = positions.into_iter().map(|p| p + offset).collect();
                Some((score, Found { shown, path: dir.join(&name), dir: is_dir, positions }))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.dir.cmp(&a.1.dir))
                .then_with(|| a.1.shown.to_lowercase().cmp(&b.1.shown.to_lowercase()))
        });
        let mut found: Vec<Found> = scored.into_iter().map(|(_, f)| f).take(SHOWN).collect();
        if self.want == Want::Folders && leaf.is_empty() {
            found.insert(0, Found { shown: folder_shown, path: dir, dir: true, positions: Vec::new() });
        }
        found
    }

    fn show(&self, found: Vec<Found>) {
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        for f in &found {
            let label = gtk::Label::builder()
                .label(highlighted(&f.shown, &f.positions))
                .use_markup(true)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Start)
                .build();
            let icon = if f.dir {
                gtk::Image::from_icon_name("folder-symbolic")
            } else {
                let (kind, _) = gio::content_type_guess(Some(&f.path), None);
                gtk::Image::from_gicon(&gio::content_type_get_symbolic_icon(&kind))
            };
            let row_box = gtk::Box::builder().spacing(10).margin_top(6).margin_bottom(6).margin_start(10).build();
            row_box.append(&icon);
            row_box.append(&label);
            // What's typed keeps the focus, and drives the list.
            let row = gtk::ListBoxRow::builder().child(&row_box).focusable(false).build();
            crate::a11y::name_row(&row);
            self.list.append(&row);
        }
        if found.is_empty() {
            let note = match (self.entry.text().is_empty(), self.reading.get()) {
                // Translators: Up, Down, Tab, and Enter are keys.
                (true, _) => gettext("Up and Down pick one, Tab fills it in to go on from, and Enter opens it."),
                (false, true) => gettext("Still looking…"),
                (false, false) => gettext("Nothing matches"),
            };
            let label = gtk::Label::builder()
                .label(&note)
                .wrap(true)
                .justify(gtk::Justification::Center)
                .css_classes(["dim-label"])
                .margin_top(8)
                .margin_bottom(8)
                .build();
            let row = gtk::ListBoxRow::builder()
                .child(&label)
                .activatable(false)
                .selectable(false)
                .focusable(false)
                .accessible_role(gtk::AccessibleRole::Generic)
                .build();
            self.list.append(&row);
            if !self.entry.text().is_empty() && self.list.is_mapped() {
                crate::a11y::say(&self.list, &note);
            }
        }
        if let Some(first) = self.list.row_at_index(0).filter(|_| !found.is_empty()) {
            self.list.select_row(Some(&first));
        }
        self.scroll.vadjustment().set_value(0.0);
        *self.found.borrow_mut() = found;
    }

    fn selected(&self) -> Option<usize> {
        self.list
            .selected_row()
            .and_then(|r| usize::try_from(r.index()).ok())
            .filter(|i| *i < self.found.borrow().len())
    }

    /// Picks the result `delta` on, going round from the last to the
    /// first.
    fn step(&self, delta: i32) {
        let n = self.found.borrow().len() as i32;
        if n > 0 {
            self.pick((self.selected().map_or(-1, |i| i as i32) + delta).rem_euclid(n));
        }
    }

    /// Picks the result a page on, stopping at the first and the last.
    fn page(&self, pages: i32) {
        let n = self.found.borrow().len() as i32;
        if n > 0 {
            self.pick((self.selected().map_or(0, |i| i as i32) + pages * 8).clamp(0, n - 1));
        }
    }

    /// Picks the result at `index` and scrolls it into view. What's typed
    /// keeps the focus.
    fn pick(&self, index: i32) {
        let Some(row) = self.list.row_at_index(index) else { return };
        self.list.select_row(Some(&row));
        let Some(bounds) = row.compute_bounds(&self.list) else { return };
        let adj = self.scroll.vadjustment();
        let (top, bottom) = (bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
        if top < adj.value() {
            adj.set_value(top);
        } else if bottom > adj.value() + adj.page_size() {
            adj.set_value(bottom - adj.page_size());
        }
    }

    /// The entry takes the path picked, to go on from.
    fn complete(&self) {
        let Some(found) = self.selected().and_then(|i| self.found.borrow().get(i).cloned()) else { return };
        let text = if is_typed_path(&found.shown) { found.shown } else { tilde(&found.path, found.dir) };
        self.entry.set_text(&text);
        self.entry.set_position(-1);
    }

    /// Picks the result at `index`, else the one selected: a folder, when
    /// looking for files, is gone into instead.
    fn activate(&self, index: Option<usize>) {
        let found = index.or_else(|| self.selected()).and_then(|i| self.found.borrow().get(i).cloned());
        let Some(found) = found else {
            // A path typed out to something there.
            let typed = expand(&self.entry.text(), &self.base);
            if let Some(path) = typed.filter(|p| p.exists() && (self.want == Want::Files) != p.is_dir()) {
                (self.on_pick)(path);
            }
            return;
        };
        if found.dir && self.want == Want::Files {
            self.entry.set_text(&tilde(&found.path, true));
            self.entry.set_position(-1);
            return;
        }
        (self.on_pick)(found.path);
    }
}

/// Whether `text` is a path typed out rather than letters to match.
fn is_typed_path(text: &str) -> bool {
    text.starts_with('/') || text.starts_with('~') || text.starts_with("./") || text.starts_with("../")
}

/// A path typed out, `~` for your home directory and `./` or `../` from
/// `base`, with its `..`s gone up and `.`s left out as a shell does.
fn expand(text: &str, base: &Path) -> Option<PathBuf> {
    let path = if text == "~" || text == "~/" {
        glib::home_dir()
    } else if let Some(rest) = text.strip_prefix("~/") {
        glib::home_dir().join(rest)
    } else if Path::new(text).is_absolute() {
        PathBuf::from(text)
    } else if text.starts_with("./") || text.starts_with("../") {
        base.join(text)
    } else {
        return None;
    };
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    Some(plain)
}

/// `path` with your home folder as `~`, and a slash after a folder.
pub fn tilde(path: &Path, dir: bool) -> String {
    let slash = if dir { "/" } else { "" };
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~/".into(),
        Ok(rest) => format!("~/{}{slash}", rest.display()),
        Err(_) => format!("{}{slash}", path.display()),
    }
}

/// `text` as Pango markup with the characters at `positions` bold.
fn highlighted(text: &str, positions: &[usize]) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        let escaped = glib::markup_escape_text(&c.to_string());
        if positions.contains(&i) {
            out.push_str(&format!("<b>{escaped}</b>"));
        } else {
            out.push_str(&escaped);
        }
    }
    out
}

/// Matches what `asked_for` asks for against `index`, answering with the
/// number each was asked with, the best `SHOWN` first. One that something
/// newer has been asked after, by the number in `asked`, is left. A query
/// that adds to the last one is matched only against what that one matched
/// and what has come into the index since.
fn matcher(
    base: &Path,
    index: &RwLock<Vec<Entry>>,
    asked_for: &mpsc::Receiver<(u64, String)>,
    asked: &AtomicU64,
    answers: &async_channel::Sender<(u64, Vec<Found>)>,
) {
    // The last query matched in full, what it matched, and how much of the
    // index there was then.
    let mut last: Option<(String, Vec<usize>, usize)> = None;
    let mut scratch = Scratch::default();
    while let Ok(mut request) = asked_for.recv() {
        while let Ok(newer) = asked_for.try_recv() {
            request = newer;
        }
        let (number, query) = request;
        let Ok(index) = index.read() else { return };
        let narrowed = last.as_ref().filter(|(was, ..)| query.starts_with(was.as_str()));
        let candidates: Box<dyn Iterator<Item = usize>> = match narrowed {
            Some((_, matched, length)) => Box::new(matched.iter().copied().chain(*length..index.len())),
            None => Box::new(0..index.len()),
        };
        let prepared = Query::new(&query);
        let mut scored = Vec::new();
        let mut left = false;
        for (n, i) in candidates.enumerate() {
            if n % 4096 == 0 && asked.load(Ordering::Relaxed) != number {
                left = true;
                break;
            }
            if let Some((score, _)) = score(&prepared, &index[i].path, false, &mut scratch) {
                scored.push((score, i));
            }
        }
        if left {
            continue;
        }
        last = Some((query.clone(), scored.iter().map(|(_, i)| *i).collect(), index.len()));
        let best = |a: &(i64, usize), b: &(i64, usize)| {
            b.0.cmp(&a.0).then_with(|| index[a.1].path.len().cmp(&index[b.1].path.len()))
        };
        if scored.len() > SHOWN {
            scored.select_nth_unstable_by(SHOWN, best);
            scored.truncate(SHOWN);
        }
        scored.sort_by(best);
        let found = scored
            .into_iter()
            .map(|(_, i)| {
                let e = &index[i];
                let positions = score(&prepared, &e.path, true, &mut scratch).map(|(_, p)| p).unwrap_or_default();
                Found { shown: e.path.clone(), path: base.join(&e.path), dir: e.dir, positions }
            })
            .collect();
        if answers.send_blocking((number, found)).is_err() {
            return;
        }
    }
}

/// Reads what's under `base` into `index`, nearest first, leaving out
/// hidden files and folders and those `skipped` names, saying so on `grew`
/// after each batch, until there's no one to tell.
fn walk(base: &Path, want: Want, skipped: &[String], index: &RwLock<Vec<Entry>>, grew: &async_channel::Sender<()>) {
    let send = |batch: Vec<Entry>| {
        let Ok(mut index) = index.write() else { return false };
        index.extend(batch);
        drop(index);
        grew.send_blocking(()).is_ok()
    };
    let mut queue = std::collections::VecDeque::from([(base.to_owned(), String::new(), 0usize)]);
    let mut batch = Vec::new();
    let mut count = 0;
    while let Some((dir, prefix, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            if name.starts_with('.') {
                continue;
            }
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            let path = format!("{prefix}{name}");
            if is_dir && depth < DEEPEST && !skipped.contains(&name) {
                queue.push_back((e.path(), format!("{path}/"), depth + 1));
            }
            if is_dir || want == Want::Files {
                batch.push(Entry { path, dir: is_dir });
                count += 1;
            }
        }
        if count >= MOST_ENTRIES {
            send(batch);
            return;
        }
        if batch.len() >= 2000 && !send(std::mem::take(&mut batch)) {
            return;
        }
    }
    send(batch);
}

/// How well `query` matches `text`, as fzf scores it, and with `keep`
/// which characters of `text` matched: each word of the query must match,
/// its characters in order, and the best way it can counts. Lowercase
/// matches either case; a capital letter only itself.
fn fuzzy(query: &str, text: &str, keep: bool) -> Option<(i64, Vec<usize>)> {
    score(&Query::new(query), text, keep, &mut Scratch::default())
}

/// A query ready to match: each of its words' characters, and whether the
/// word has a capital letter, when its letters match only themselves.
struct Query {
    words: Vec<(Vec<char>, bool)>,
}

impl Query {
    fn new(text: &str) -> Query {
        let words = text
            .split_whitespace()
            .map(|word| (word.chars().collect(), word.chars().any(char::is_uppercase)))
            .collect();
        Query { words }
    }
}

/// What `score` works in, kept from one path to the next.
#[derive(Default)]
struct Scratch {
    chars: Vec<char>,
    lower: Vec<char>,
    previous: Vec<i64>,
    current: Vec<i64>,
    from: Vec<usize>,
}

fn lower(c: char) -> char {
    if c.is_ascii() { c.to_ascii_lowercase() } else { c.to_lowercase().next().unwrap_or(c) }
}

/// `fuzzy`, for a query made ready, with `scratch` to work in.
fn score(query: &Query, text: &str, keep: bool, scratch: &mut Scratch) -> Option<(i64, Vec<usize>)> {
    // Most paths don't have the letters at all, which is quick to find.
    if !query.words.iter().all(|(word, smart)| in_order(word, *smart, text)) {
        return None;
    }
    let Scratch { chars, lower: lowered, previous, current, from } = scratch;
    chars.clear();
    chars.extend(text.chars());
    lowered.clear();
    lowered.extend(chars.iter().map(|c| lower(*c)));
    let mut total = 0;
    let mut positions = Vec::new();
    for (word, smart) in &query.words {
        let against = if *smart { &chars[..] } else { &lowered[..] };
        let (score, found) = align(word, against, chars, keep, previous, current, from)?;
        total += score;
        positions.extend(found);
    }
    positions.sort_unstable();
    positions.dedup();
    Some((total - chars.len() as i64 / 16, positions))
}

/// Whether `word`'s characters are all in `text` in order, as `align`
/// matches them.
fn in_order(word: &[char], smart: bool, text: &str) -> bool {
    let mut wanted = word.iter();
    let mut next = wanted.next();
    for c in text.chars() {
        let Some(&q) = next else { break };
        if q == if smart { c } else { lower(c) } {
            next = wanted.next();
        }
    }
    next.is_none()
}

/// The best score of `word`'s characters matched in order in `against`
/// (the path's characters, lowercased unless the word has a capital), and
/// with `keep` where they matched: each counts for itself and where it is
/// in `text`, more next to the one before, less the further from it.
fn align(
    word: &[char],
    against: &[char],
    text: &[char],
    keep: bool,
    previous: &mut Vec<i64>,
    current: &mut Vec<i64>,
    from: &mut Vec<usize>,
) -> Option<(i64, Vec<usize>)> {
    const NONE: i64 = i64::MIN / 4;
    let (m, n) = (word.len(), against.len());
    // The last part of a path is what people usually mean.
    let name_start = text.iter().rposition(|c| *c == '/').map_or(0, |i| i + 1);
    let worth = |j: usize| 16 + boundary_bonus(text, j) + if j >= name_start { 2 } else { 0 };
    previous.clear();
    previous.resize(n, NONE);
    current.clear();
    current.resize(n, NONE);
    // With `keep`, where the character before each match was.
    if keep {
        from.clear();
        from.resize(m * n, usize::MAX);
    }
    for (i, q) in word.iter().enumerate() {
        // The best of the row above up to two characters back, plus its
        // place, which makes the gap's cost one subtraction.
        let mut best_far: (i64, usize) = (NONE, usize::MAX);
        for j in 0..n {
            if j >= 2 && previous[j - 2] > NONE {
                let candidate = previous[j - 2] + (j - 2) as i64;
                if candidate > best_far.0 {
                    best_far = (candidate, j - 2);
                }
            }
            current[j] = NONE;
            if *q != against[j] {
                continue;
            }
            if i == 0 {
                current[j] = worth(j);
                continue;
            }
            let near = if j >= 1 && previous[j - 1] > NONE { previous[j - 1] + 8 } else { NONE };
            let far = if best_far.0 > NONE { best_far.0 - j as i64 - 1 } else { NONE };
            let (best, k) = if near >= far { (near, j.wrapping_sub(1)) } else { (far, best_far.1) };
            if best > NONE {
                current[j] = worth(j) + best;
                if keep {
                    from[i * n + j] = k;
                }
            }
        }
        std::mem::swap(previous, current);
    }
    let (end, score) = previous.iter().copied().enumerate().max_by_key(|(_, s)| *s).filter(|(_, s)| *s > NONE)?;
    let mut positions = Vec::new();
    if keep {
        let mut j = end;
        for i in (0..m).rev() {
            positions.push(j);
            if i > 0 {
                j = from[i * n + j];
            }
        }
        positions.reverse();
    }
    Some((score, positions))
}

/// How much a match at `i` counts for where it is: at the start of a word
/// or a part of a path more than in the middle of one.
fn boundary_bonus(text: &[char], i: usize) -> i64 {
    let Some(&before) = i.checked_sub(1).and_then(|b| text.get(b)) else { return 10 };
    match before {
        '/' => 10,
        '-' | '_' | '.' | ' ' => 8,
        b if b.is_lowercase() && text[i].is_uppercase() => 7,
        _ => 0,
    }
}

/// Opens a dialog over `parent`'s window that finds a file or folder under
/// `base` by typing, with a button for the desktop's file chooser, and
/// calls `on_pick` with what's picked.
pub fn pick(
    parent: &impl IsA<gtk::Widget>,
    title: Said,
    base: &Path,
    want: Want,
    filters: Option<&gio::ListStore>,
    skipped: Vec<String>,
    on_pick: impl Fn(PathBuf) + 'static,
) {
    let dialog = adw::Dialog::builder().content_width(560).content_height(520).build();
    let called = title.shown.clone();
    asking::titled(&dialog, title);
    let on_pick = Rc::new(on_pick);
    let picked = {
        let (dialog, on_pick) = (dialog.downgrade(), on_pick.clone());
        move |path: PathBuf| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
            on_pick(path);
        }
    };
    let finder = Finder::new(base, want, skipped, picked);
    // The dialog owns the finder; everything else holds weak references.
    keep(&dialog, "insulr-finder", finder.clone());
    let browse = gtk::Button::builder().label(gettext("Browse…")).build();
    let header = adw::HeaderBar::new();
    header.pack_start(&browse);
    let caption = gtk::Label::builder()
        // Translators: Which directory the files listed are in.
        .label(gettext!("In {directory}", directory = tilde(base, true)))
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    body.append(&caption);
    body.append(&finder.widget);
    // A path from / or ~ isn't in the directory it starts in.
    let (shown_base, from) = (tilde(base, true), base.to_owned());
    finder.entry.connect_changed(glib::clone!(
        #[weak]
        caption,
        move |entry| {
            let text = entry.text();
            let said = match text.rsplit_once('/') {
                Some((dir, _)) if text.starts_with('/') || text.starts_with('~') => {
                    let dir = if dir.is_empty() { "/" } else { dir };
                    let dir = expand(&format!("{dir}/"), &from).map_or_else(|| dir.to_string(), |d| tilde(&d, true));
                    gettext!("In {directory}", directory = dir)
                }
                _ => gettext!("In {directory}", directory = shown_base),
            };
            caption.set_label(&said);
        }
    ));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    dialog.set_child(Some(&view));
    let (base, title) = (base.to_owned(), called);
    let filters = filters.cloned();
    let weak = dialog.downgrade();
    browse.connect_clicked(move |button| {
        let window = button.root().and_downcast::<gtk::Window>();
        let chooser = gtk::FileDialog::builder().title(&title).initial_folder(&gio::File::for_path(&base)).build();
        if let Some(filters) = &filters {
            chooser.set_filters(Some(filters));
            chooser.set_default_filter(filters.item(0).and_downcast_ref::<gtk::FileFilter>());
        }
        let (on_pick, weak) = (on_pick.clone(), weak.clone());
        let done = move |result: Result<gio::File, glib::Error>| {
            let Some(path) = result.ok().and_then(|f| f.path()) else { return };
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
            on_pick(path);
        };
        match want {
            Want::Files => chooser.open(window.as_ref(), None::<&gio::Cancellable>, done),
            Want::Folders => chooser.select_folder(window.as_ref(), None::<&gio::Cancellable>, done),
        }
    });
    dialog.present(Some(parent));
    finder.entry.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, text: &str) -> Option<i64> {
        let ranked = fuzzy(query, text, false).map(|(s, _)| s);
        assert_eq!(ranked, fuzzy(query, text, true).map(|(s, _)| s));
        ranked
    }

    #[test]
    fn letters_in_order_match() {
        assert_eq!(fuzzy("rdm", "README.md", true).map(|(_, p)| p), Some(vec![0, 3, 4]));
        // the w of web, at the start of a part, rather than view's
        assert_eq!(fuzzy("vw", "src/view/web.rs", true).map(|(_, p)| p), Some(vec![4, 9]));
        assert!(score("mdr", "README.md").is_none());
        assert!(score("xyz", "README.md").is_none());
        // a capital letter matches only itself
        assert!(score("Rd", "readme").is_none());
        assert!(score("rd", "README").is_some());
    }

    #[test]
    fn better_matches_score_higher() {
        // the start of a part of the path beats the middle of a word
        assert!(score("vw", "src/viewer.rs") < score("vw", "src/view/web.rs"));
        // letters together beat letters apart
        assert!(score("read", "docs/rxexaxd.md") < score("read", "docs/README.md"));
        // a match in the file's own name beats one in its folders
        assert!(score("main", "main/lib.rs") < score("main", "src/main.rs"));
        // shorter paths win ties
        assert!(score("lib", "a/b/c/d/e/f/g/h/i/lib.rs") < score("lib", "lib.rs"));
    }

    #[test]
    fn the_matcher_answers_the_latest() {
        let paths = ["src/main.rs", "src/viewer.rs", "docs/README.md", "README.md"];
        let index = Arc::new(RwLock::new(paths.iter().map(|p| Entry { path: p.to_string(), dir: false }).collect()));
        let (requests, asked_for) = mpsc::channel();
        let (answers, answered) = async_channel::unbounded();
        let asked = Arc::new(AtomicU64::new(0));
        let (i, a) = (index.clone(), asked.clone());
        std::thread::spawn(move || matcher(Path::new("/base"), &i, &asked_for, &a, &answers));
        let ask = |number: u64, query: &str| {
            asked.store(number, Ordering::Relaxed);
            requests.send((number, query.to_string())).unwrap();
            answered.recv_blocking().unwrap()
        };
        let (number, found) = ask(1, "rea");
        assert_eq!(number, 1);
        assert_eq!(found.iter().map(|f| f.shown.as_str()).collect::<Vec<_>>(), ["README.md", "docs/README.md"]);
        assert_eq!(found[0].path, Path::new("/base/README.md"));
        // more letters: only what matched, and what came in since
        index.write().unwrap().push(Entry { path: "notes/readme-old.md".into(), dir: false });
        let (_, found) = ask(2, "readme");
        assert_eq!(found.len(), 3);
        let (_, found) = ask(3, "viewer");
        assert_eq!(found.iter().map(|f| f.shown.as_str()).collect::<Vec<_>>(), ["src/viewer.rs"]);
    }

    #[test]
    fn every_word_must_match() {
        assert!(score("src view", "crates/src/viewer.rs").is_some());
        assert!(score("src nope", "crates/src/viewer.rs").is_none());
    }

    #[test]
    fn typed_paths() {
        assert!(is_typed_path("~/src") && is_typed_path("/etc") && is_typed_path("./a") && is_typed_path("../a"));
        assert!(!is_typed_path("src/main"));
        let base = Path::new("/home/me/app/docs");
        assert_eq!(expand("~/notes", base), Some(glib::home_dir().join("notes")));
        assert_eq!(expand("/etc/", base), Some(PathBuf::from("/etc/")));
        assert_eq!(expand("relative", base), None);
        assert_eq!(expand("./", base), Some(base.to_owned()));
        assert_eq!(expand("./guide.md", base), Some(base.join("guide.md")));
        assert_eq!(expand("../file.txt", base), Some(PathBuf::from("/home/me/app/file.txt")));
        assert_eq!(expand("../../", base), Some(PathBuf::from("/home/me")));
        assert_eq!(expand("/a/./b/../c", base), Some(PathBuf::from("/a/c")));
        assert_eq!(tilde(&glib::home_dir().join("src"), true), "~/src/");
        assert_eq!(highlighted("a<b", &[1]), "a<b>&lt;</b>b");
    }
}
