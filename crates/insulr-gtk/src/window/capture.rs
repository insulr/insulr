//! Capture mode, for the screencast `scripts/screencast` records. With
//! `INSULR_CAPTURE` naming a directory, the app takes commands on the
//! socket `control.sock` there, a line each, and answers each with a line
//! starting `ok` or `err`:
//!
//! - `mark` notes how often the window has drawn, before a key is pressed.
//! - `shot NAME` waits for the window to draw, when there's a mark since
//!   the last shot, and then for its panes to be in their places and for
//!   it to stop drawing. It saves what the window shows, its popovers
//!   included, as GTK's render nodes in `NAME.node`,
//!   with where any tab that scrolls sideways has its columns, and where
//!   each widget with a tooltip is and its text, in `NAME.json`, and
//!   answers with its size.
//! - `snap NAME` saves the same as soon as the window has drawn after the
//!   mark, such as the first frame of a scroll.
//! - `roll SECONDS` keeps the frames the window draws from now on, that far
//!   apart at least, and `cut SECONDS NAME` stops that long after the first.
//!   It saves each as `NAME-0`, `NAME-1` and so on, and answers with their
//!   size and when each was drawn, in seconds after the first. The time a
//!   frame took counts as what the panes moved on by in it (see
//!   `glide::LONGEST_STEP`), so they move as evenly on a busy computer.
//! - `find TEXT` answers with where the label or text field showing TEXT
//!   is, popovers included, as `x y width height` from the top left of
//!   what a shot shows.
//! - `find-text TEXT` answers the same for TEXT in a terminal.
//! - `page-at X Y` answers with where the web page under that point is,
//!   and how far down it's scrolled, as `x y width height scrolled`.
//! - `focus` answers with the widget that has the keyboard focus and those
//!   it's in, innermost first.
//! - `origin` answers with where a shot's top left is in the window's
//!   surface.
//!
//! Only built with the `capture` feature.

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gtk::{graphene, gsk};
use insulr_core::fds;
use vte::prelude::TerminalExt;
use webkit::prelude::WebViewExt;

use super::screenshot::drawn;
use super::*;

/// How long the window goes without drawing before a shot is taken, and the
/// longest a shot waits for that, as an agent's mark turns for as long as it
/// works; the longest it waits for the window to draw after a mark; the
/// longest a shot or the end of a film waits for panes on their way.
const QUIET: Duration = Duration::from_millis(150);
const LONGEST: Duration = Duration::from_secs(1);
const CHANGE: Duration = Duration::from_secs(3);
const ARRIVE: Duration = Duration::from_secs(15);

/// When the window drew last, how often it has, and how often it had at
/// the last mark; the shot a `snap` waits for, once it's taken; how far apart
/// a `roll` keeps the frames, and those it has, with when they were drawn.
#[derive(Default)]
struct Paints {
    last: Cell<Option<Instant>>,
    count: Cell<u64>,
    marked: Cell<Option<u64>>,
    snapping: Cell<bool>,
    snapped: RefCell<Option<Shot>>,
    rolled: RefCell<Option<Roll>>,
}

/// What the window showed, its size, and its tooltips.
type Shot = (gsk::RenderNode, i32, i32, serde_json::Value);

/// What a `roll` has: how far apart it keeps frames, the frame clock's time
/// of the last one drawn, how long it has gone on for, and those it kept,
/// with how far in each was.
struct Roll {
    apart: Duration,
    drawn: Option<i64>,
    gone: Duration,
    kept: Vec<(Duration, Shot)>,
}

impl Roll {
    /// Goes on to the frame drawn at `time` by the frame clock. Whether to
    /// keep it.
    fn on_to(&mut self, time: i64) -> bool {
        let step = self.drawn.replace(time).map_or(0, |drawn| (time - drawn).clamp(0, glide::LONGEST_STEP));
        self.gone += Duration::from_micros(step as u64);
        self.kept.last().is_none_or(|(at, _)| self.gone - *at >= self.apart)
    }
}

type Command = (String, mpsc::Sender<String>);

pub fn start() {
    let Some(dir) = std::env::var_os("INSULR_CAPTURE").map(PathBuf::from) else { return };
    let path = dir.join("control.sock");
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("capture: {}: {e}", path.display());
            return;
        }
    };
    // The same frames every time: no cursor caught halfway through a blink.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_cursor_blink(false);
    }
    let (commands, received) = async_channel::unbounded::<Command>();
    std::thread::spawn(move || {
        for stream in fds::connections(listener.incoming()) {
            let commands = commands.clone();
            std::thread::spawn(move || {
                let Ok(mut out) = stream.try_clone() else { return };
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let (reply, answer) = mpsc::channel();
                    if commands.send_blocking((line, reply)).is_err() {
                        return;
                    }
                    let answer = answer.recv().unwrap_or_else(|_| "err the app has gone".into());
                    if writeln!(out, "{answer}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    glib::spawn_future_local(async move {
        let paints = Rc::new(Paints::default());
        let mut watched: Option<gdk::FrameClock> = None;
        while let Ok((line, reply)) = received.recv().await {
            let answer = match command(&dir, &line, &paints, &mut watched).await {
                Ok(answer) => format!("ok {answer}"),
                Err(e) => format!("err {e}"),
            };
            let _ = reply.send(answer);
        }
    });
}

async fn command(
    dir: &Path,
    line: &str,
    paints: &Rc<Paints>,
    watched: &mut Option<gdk::FrameClock>,
) -> Result<String, String> {
    let app = Shared::get().windows().into_iter().next().ok_or("no window")?;
    let window = app.window.clone();
    let clock = window.frame_clock().ok_or("the window isn't shown")?;
    if watched.as_ref() != Some(&clock) {
        let paints = paints.clone();
        let drawing = window.downgrade();
        clock.connect_after_paint(move |clock| {
            paints.last.set(Some(Instant::now()));
            paints.count.set(paints.count.get() + 1);
            // As it was drawn, before the next frame moves anything on.
            if paints.snapping.get()
                && let Some(window) = drawing.upgrade()
                && let Ok(shot) = compose(&window)
            {
                paints.snapping.set(false);
                *paints.snapped.borrow_mut() = Some(shot);
            }
            if let Some(roll) = paints.rolled.borrow_mut().as_mut()
                && roll.on_to(clock.frame_time())
                && let Some(window) = drawing.upgrade()
                && let Ok(shot) = compose(&window)
            {
                roll.kept.push((roll.gone, shot));
            }
        });
        *watched = Some(clock);
    }
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    match verb {
        "mark" => {
            paints.marked.set(Some(paints.count.get()));
            Ok(String::new())
        }
        "shot" if !rest.is_empty() => {
            let began = Instant::now();
            if let Some(marked) = paints.marked.take() {
                while paints.count.get() <= marked && began.elapsed() < CHANGE {
                    glib::timeout_future(Duration::from_millis(10)).await;
                }
            }
            arrived(&window).await;
            let since = || paints.last.get().map_or(Duration::MAX, |last| last.elapsed());
            let began = Instant::now();
            while since() < QUIET && began.elapsed() < LONGEST {
                glib::timeout_future(QUIET.saturating_sub(since()).max(Duration::from_millis(10))).await;
            }
            // They may have set off since.
            arrived(&window).await;
            save(dir, rest, shot(&window).await?)
        }
        "roll" => {
            let roll = Roll { apart: seconds(rest)?, drawn: None, gone: Duration::ZERO, kept: Vec::new() };
            *paints.rolled.borrow_mut() = Some(roll);
            Ok(String::new())
        }
        "cut" => {
            let (length, name) = rest.split_once(' ').ok_or("cut takes a time and a name")?;
            let length = seconds(length)?;
            let began = Instant::now();
            // The window draws no more once the panes are in their places,
            // unless something else in it moves.
            let on = || {
                let quiet = paints.last.get().is_none_or(|last| last.elapsed() >= QUIET) && !glide::moving(&window);
                match paints.rolled.borrow().as_ref() {
                    Some(roll) if roll.kept.is_empty() => began.elapsed() < CHANGE,
                    Some(roll) => {
                        roll.gone < length && began.elapsed() < ARRIVE && !(quiet && began.elapsed() >= length)
                    }
                    None => false,
                }
            };
            while on() {
                glib::timeout_future(Duration::from_millis(10)).await;
            }
            let mut kept = paints.rolled.take().map(|roll| roll.kept).unwrap_or_default();
            kept.retain(|(at, _)| *at < length);
            if kept.is_empty() {
                return Err("the window didn't draw".into());
            }
            let (mut size, mut times) = (String::new(), String::new());
            for (n, (at, drew)) in kept.into_iter().enumerate() {
                size = save(dir, &format!("{name}-{n}"), drew)?;
                times.push_str(&format!(" {:.3}", at.as_secs_f64()));
            }
            Ok(size + &times)
        }
        "snap" if !rest.is_empty() => {
            paints.marked.take();
            paints.snapped.take();
            paints.snapping.set(true);
            window.queue_draw();
            let began = Instant::now();
            while paints.snapping.get() && began.elapsed() < CHANGE {
                glib::timeout_future(Duration::from_millis(1)).await;
            }
            paints.snapping.set(false);
            let snapped = paints.snapped.take().ok_or("the window didn't draw")?;
            save(dir, rest, snapped)
        }
        "find" if !rest.is_empty() => {
            let found = descendants(window.upcast_ref())
                .into_iter()
                .filter(|w| w.is_drawable())
                .find(|w| shows(w, rest))
                .ok_or(format!("nothing shows {rest}"))?;
            let (x, y, width, height) = place(&window, &found).ok_or("it isn't placed")?;
            Ok(format!("{x} {y} {width} {height}"))
        }
        "find-text" if !rest.is_empty() => {
            let (x, y, width, height) = descendants(window.upcast_ref())
                .into_iter()
                .filter(|w| w.is_drawable())
                .filter_map(|w| w.downcast::<vte::Terminal>().ok())
                .find_map(|term| text_at(&window, &term, rest))
                .ok_or(format!("no terminal shows {rest}"))?;
            Ok(format!("{x} {y} {width} {height}"))
        }
        "page-at" => {
            let at: Vec<f64> = rest.split(' ').filter_map(|v| v.parse().ok()).collect();
            let &[px, py] = at.as_slice() else { return Err("page-at takes x and y".into()) };
            let (view, (x, y, width, height)) = descendants(window.upcast_ref())
                .into_iter()
                .filter(|w| w.is_drawable())
                .filter_map(|w| w.downcast::<webkit::WebView>().ok())
                .find_map(|view| {
                    let b = place(&window, view.upcast_ref())?;
                    (px >= b.0 && px < b.0 + b.2 && py >= b.1 && py < b.1 + b.3).then_some((view, b))
                })
                .ok_or("no page there")?;
            let scrolled = view
                .evaluate_javascript_future("window.scrollY", None, None)
                .await
                .map_err(|e| e.message().to_string())?
                .to_double();
            Ok(format!("{x} {y} {width} {height} {scrolled}"))
        }
        "focus" => {
            let focus = gtk::prelude::RootExt::focus(&window);
            let chain: Vec<&str> = std::iter::successors(focus, |w| w.parent()).map(|w| w.type_().name()).collect();
            Ok(chain.join(" < "))
        }
        "origin" => {
            let (x, y) = origin(&window)?;
            Ok(format!("{x} {y}"))
        }
        _ => Err(format!("what's {line}?")),
    }
}

fn seconds(text: &str) -> Result<Duration, String> {
    text.parse().ok().and_then(|s| Duration::try_from_secs_f64(s).ok()).ok_or(format!("{text} isn't a time in seconds"))
}

/// Where the window's child, which a shot shows, is in its surface.
fn origin(window: &adw::ApplicationWindow) -> Result<(f64, f64), String> {
    let root = window.child().ok_or("the window is empty")?;
    let at = root.compute_point(window, &graphene::Point::new(0.0, 0.0)).ok_or("the window's child isn't placed")?;
    let (sx, sy) = window.surface_transform();
    Ok((sx + f64::from(at.x()), sy + f64::from(at.y())))
}

/// Writes `shot` as NAME.node and NAME.json, and answers with its size.
fn save(dir: &Path, name: &str, (node, width, height, tooltips): Shot) -> Result<String, String> {
    node.write_to_file(dir.join(format!("{name}.node"))).map_err(|e| e.to_string())?;
    let json = serde_json::json!({ "width": width, "height": height, "tooltips": tooltips });
    std::fs::write(dir.join(format!("{name}.json")), json.to_string()).map_err(|e| e.to_string())?;
    Ok(format!("{width} {height}"))
}

/// Waits for the window's panes to be in their places.
async fn arrived(window: &adw::ApplicationWindow) {
    let began = Instant::now();
    while glide::moving(window) && began.elapsed() < ARRIVE {
        glib::timeout_future(Duration::from_millis(10)).await;
    }
}

/// What the window shows, once it can be drawn: a paintable that's just
/// been made can have nothing to give for a frame or two, which take a while
/// as a browser starts beside it.
async fn shot(window: &adw::ApplicationWindow) -> Result<Shot, String> {
    let mut tries = 0;
    loop {
        match compose(window) {
            Ok(shot) => return Ok(shot),
            Err(e) if tries == 200 => return Err(e),
            Err(_) => tries += 1,
        }
        glib::timeout_future(Duration::from_millis(25)).await;
    }
}

/// What the window shows, with its popovers over it where they are.
fn compose(window: &adw::ApplicationWindow) -> Result<Shot, String> {
    let root = window.child().ok_or("the window is empty")?;
    let (width, height) = (root.width(), root.height());
    let snapshot = gtk::Snapshot::new();
    // The window draws the background its header bars show through.
    #[allow(deprecated)]
    if let Some(color) = window.style_context().lookup_color("window_bg_color") {
        snapshot.append_color(&color, &graphene::Rect::new(0.0, 0.0, width as f32, height as f32));
    }
    snapshot.append_node(drawn(&root)?);
    let (ox, oy) = origin(window)?;
    for popover in descendants(window.upcast_ref()).into_iter().filter_map(|w| w.downcast::<gtk::Popover>().ok()) {
        if !popover.is_mapped() {
            continue;
        }
        let Some(content) = popover.first_child() else { continue };
        let Some((px, py)) = surface_at(popover.upcast_ref()) else { continue };
        let (tx, ty) = popover.surface_transform();
        let Some(at) = content.compute_point(&popover, &graphene::Point::new(0.0, 0.0)) else { continue };
        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            (px + tx + f64::from(at.x()) - ox) as f32,
            (py + ty + f64::from(at.y()) - oy) as f32,
        ));
        snapshot.append_node(drawn(&content)?);
        snapshot.restore();
    }
    let node = snapshot.to_node().ok_or("nothing was drawn")?;
    Ok((node, width, height, tooltips(window, &root)))
}

/// Where something is in a shot: x, y, width and height.
type Area = (f64, f64, f64, f64);

/// Each widget a shot shows with a tooltip, popovers included, as where it
/// is and the tooltip's text: what pointing at it there would show. A
/// widget counts when what's under its middle is it or in it, not
/// something over it, such as a dialog or a popover.
fn tooltips(window: &adw::ApplicationWindow, root: &gtk::Widget) -> serde_json::Value {
    let (width, height) = (f64::from(root.width()), f64::from(root.height()));
    let mut tips = Vec::new();
    let mut tip = |widget: &gtk::Widget, (x, y, w, h): (f64, f64, f64, f64)| {
        let Some(text) = tooltip_of(widget) else { return };
        // Only the part in the shot.
        let (left, top) = (x.max(0.0), y.max(0.0));
        let (right, bottom) = ((x + w).min(width), (y + h).min(height));
        if right > left && bottom > top {
            tips.push(serde_json::json!({
                "x": left, "y": top, "width": right - left, "height": bottom - top, "text": text.as_str(),
            }));
        }
    };
    let under = |within: &gtk::Widget, widget: &gtk::Widget, b: &graphene::Rect| {
        let (x, y) = (f64::from(b.x() + b.width() / 2.0), f64::from(b.y() + b.height() / 2.0));
        within.pick(x, y, gtk::PickFlags::INSENSITIVE).is_some_and(|w| w == *widget || w.is_ancestor(widget))
    };
    let popovers: Vec<(gtk::Popover, gtk::Widget, Area)> = descendants(window.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Popover>().ok())
        .filter(|p| p.is_mapped())
        .filter_map(|p| {
            let content = p.first_child()?;
            let at = place(window, &content)?;
            Some((p, content, at))
        })
        .collect();
    let hidden = |(x, y, w, h): (f64, f64, f64, f64)| {
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        popovers.iter().any(|(.., (px, py, pw, ph))| cx >= *px && cx < px + pw && cy >= *py && cy < py + ph)
    };
    let in_popover = |widget: &gtk::Widget| widget.ancestor(gtk::Popover::static_type()).and_downcast::<gtk::Popover>();
    for widget in descendants(root) {
        if !widget.is_drawable() || !widget.has_tooltip() || in_popover(&widget).is_some() {
            continue;
        }
        let Some(b) = widget.compute_bounds(root) else { continue };
        let at = (f64::from(b.x()), f64::from(b.y()), f64::from(b.width()), f64::from(b.height()));
        if under(root, &widget, &b) && !hidden(at) {
            tip(&widget, at);
        }
    }
    for (popover, content, _) in &popovers {
        for widget in std::iter::once(content.clone()).chain(descendants(content)) {
            if !widget.is_drawable() || !widget.has_tooltip() || in_popover(&widget).as_ref() != Some(popover) {
                continue;
            }
            let Some(b) = widget.compute_bounds(popover) else { continue };
            if let Some(at) = place(window, &widget)
                && under(popover.upcast_ref(), &widget, &b)
            {
                tip(&widget, at);
            }
        }
    }
    serde_json::Value::Array(tips)
}

/// The text of `widget`'s tooltip: the one it was given, or else what its
/// query-tooltip handler says when asked about its middle, as GTK asks
/// when the pointer rests there.
fn tooltip_of(widget: &gtk::Widget) -> Option<String> {
    if let Some(text) = widget.tooltip_text() {
        return Some(text.to_string()).filter(|t| !t.is_empty());
    }
    let tooltip = glib::Object::new::<gtk::Tooltip>();
    let (x, y) = (widget.width() / 2, widget.height() / 2);
    if !widget.emit_by_name::<bool>("query-tooltip", &[&x, &y, &false, &tooltip]) {
        return None;
    }
    // GtkTooltip has no getter for its text. In GTK 4 its first field is
    // the window it shows in, whose box has the label the text went to: a
    // custom tooltip leaves that empty.
    // SAFETY: a GtkTooltip is a GObject and then its fields, the first of
    // them a pointer, null or to a widget, which is checked before use.
    let window = unsafe {
        use glib::translate::{FromGlibPtrNone, IntoGlib};
        let first = tooltip.as_ptr().cast::<u8>().add(std::mem::size_of::<glib::gobject_ffi::GObject>());
        let window = *first.cast::<*mut gtk::ffi::GtkWidget>();
        let widget_type = gtk::Widget::static_type().into_glib();
        if window.is_null() || glib::gobject_ffi::g_type_check_instance_is_a(window.cast(), widget_type) == 0 {
            return None;
        }
        gtk::Widget::from_glib_none(window)
    };
    let shown = window.first_child()?;
    std::iter::successors(shown.first_child(), |w| w.next_sibling())
        .filter_map(|w| w.downcast::<gtk::Label>().ok())
        .map(|label| label.text().to_string())
        .find(|text| !text.is_empty())
}

/// Where `text` is on `term`'s screen, in what a shot shows.
fn text_at(window: &adw::ApplicationWindow, term: &vte::Terminal, text: &str) -> Option<(f64, f64, f64, f64)> {
    let shown = term.text_format(vte::Format::Text)?;
    let (row, line) = shown.lines().enumerate().find(|(_, line)| line.contains(text))?;
    let column = line[..line.find(text)?].chars().count();
    let (cell_w, cell_h) = (term.char_width() as f64, term.char_height() as f64);
    let (x, y, ..) = place(window, term.upcast_ref())?;
    #[allow(deprecated)]
    let padding = term.style_context().padding();
    Some((
        x + f64::from(padding.left()) + column as f64 * cell_w,
        y + f64::from(padding.top()) + row as f64 * cell_h,
        text.chars().count() as f64 * cell_w,
        cell_h,
    ))
}

/// Whether `widget` is a label or a text field showing `text`.
fn shows(widget: &gtk::Widget, text: &str) -> bool {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        return label.label() == text;
    }
    widget.downcast_ref::<gtk::Text>().is_some_and(|t| t.text() == text)
}

/// Where `widget` is in what a shot shows, in a popover or not.
fn place(window: &adw::ApplicationWindow, widget: &gtk::Widget) -> Option<(f64, f64, f64, f64)> {
    let root = window.child()?;
    let Some(popover) = widget.ancestor(gtk::Popover::static_type()).and_downcast::<gtk::Popover>() else {
        let b = widget.compute_bounds(&root)?;
        return Some((b.x().into(), b.y().into(), b.width().into(), b.height().into()));
    };
    let (px, py) = surface_at(popover.upcast_ref())?;
    let (tx, ty) = popover.surface_transform();
    let (ox, oy) = origin(window).ok()?;
    let b = widget.compute_bounds(&popover)?;
    Some((px + tx + f64::from(b.x()) - ox, py + ty + f64::from(b.y()) - oy, b.width().into(), b.height().into()))
}

/// Where a popover's surface is in its toplevel's, through any popovers
/// it's in.
fn surface_at(widget: &gtk::Widget) -> Option<(f64, f64)> {
    let native = widget.native()?;
    let popup = native.surface()?.downcast::<gdk::Popup>().ok()?;
    let (x, y) = (f64::from(popup.position_x()), f64::from(popup.position_y()));
    let parent = native.upcast_ref::<gtk::Widget>().parent()?;
    match parent.native()?.surface()?.downcast_ref::<gdk::Popup>() {
        Some(_) => surface_at(&parent).map(|(px, py)| (px + x, py + y)),
        None => Some((x, y)),
    }
}

fn descendants(widget: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut all = Vec::new();
    let mut child = widget.first_child();
    while let Some(c) = child {
        all.push(c.clone());
        all.extend(descendants(&c));
        child = c.next_sibling();
    }
    all
}
