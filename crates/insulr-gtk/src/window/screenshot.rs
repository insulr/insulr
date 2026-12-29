//! `insulr pane screenshot` and `insulr tab screenshot`: a PNG of panes, or
//! of a tab, as the window draws them, for an agent in one of the
//! workspace's terminals to look at. It renders what GTK drew for them
//! last with the window's own renderer, at the window's scale. A built-in
//! browser pane whose page that leaves out has WebKit's own picture of it
//! in its place. A browser or application pane needs the person's leave
//! (see `access`): a pane shot of one without it fails, and a tab shot
//! shows it blank, with its title. Windows aren't shot: a dialog waiting
//! for a person reaches an agent through the command that opened it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gtk::{graphene, gsk};
use webkit::prelude::WebViewExt;

use super::access;
use super::*;

/// How long panes brought forward have to be drawn.
const SHOWN_WITHIN: Duration = Duration::from_secs(3);
/// How often that's looked at.
const LOOK_EVERY: Duration = Duration::from_millis(25);

/// What `widget` draws, as a node: what it drew last, as the window drew
/// it.
pub(super) fn drawn(widget: &gtk::Widget) -> Result<gsk::RenderNode, String> {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(widget.width()), f64::from(widget.height()));
    snapshot.to_node().ok_or(format!("a {} drew nothing", widget.type_().name()))
}

/// Does what `insulr pane screenshot` or, with `asked.tab`, `insulr tab
/// screenshot` asks, from `from`, and answers with where the picture went:
/// `asked.file`, from `cwd`, else a new file in Insulr's runtime
/// directory.
pub fn screenshot(from: &From, asked: cli::Screenshot, cwd: &Path, answer: opening::Answer) -> Result<(), String> {
    let what = if asked.tab { "insulr tab screenshot" } else { "insulr pane screenshot" };
    let (app, caller, leaves) = access::workspace_of(from, what)?;
    let mut shown: Vec<gtk::Widget> = Vec::new();
    for target in &asked.panes {
        let leaf = access::named(&leaves, target)?;
        if !shown.contains(&leaf) {
            shown.push(leaf);
        }
    }
    if shown.is_empty() {
        shown.push(caller);
    }
    let file = asked.file.map(|file| cwd.join(file));
    if asked.tab {
        let leaf = shown.swap_remove(0);
        let root = panes::root_of(&leaf).ok_or_else(|| format!("pane {} is in no tab", access::number(&leaf)))?;
        if !asked.show && !root.is_drawable() {
            return Err(format!(
                "the tab of pane {} isn't shown; --show brings it forward first",
                access::number(&leaf)
            ));
        }
        glib::spawn_future_local(async move {
            answer(tab_shot(&app, &leaf, &root, asked.show, file).await);
        });
        return Ok(());
    }
    for leaf in &shown {
        if !access::agents_may_see(leaf) {
            let n = access::number(leaf);
            return Err(format!(
                "pane {n} doesn't let agents in; insulr pane request-access --pane {n} asks the person to let them"
            ));
        }
    }
    let root = match shown.as_slice() {
        [leaf] => panes::root_of(leaf).unwrap_or_else(|| leaf.clone()),
        [first, rest @ ..] => {
            let root = panes::root_of(first);
            if let Some(other) = rest.iter().find(|leaf| root.is_none() || panes::root_of(leaf) != root) {
                return Err(format!(
                    "panes {} and {} aren't in one tab; a screenshot of several panes takes them from one",
                    access::number(first),
                    access::number(other)
                ));
            }
            root.ok_or("that pane is in no tab")?
        }
        [] => return Err("there's no pane to take".into()),
    };
    if !asked.show
        && let Some(hidden) = shown.iter().find(|leaf| !leaf.is_drawable())
    {
        return Err(format!(
            "pane {} isn't drawn, as it's behind another in a stack, or in a tab or workspace not shown; --show \
             brings it forward first",
            access::number(hidden)
        ));
    }
    glib::spawn_future_local(async move {
        answer(panes_shot(&app, &shown, &root, asked.show, file).await);
    });
    Ok(())
}

/// A picture of `leaves`, of one tab whose root is `root`, as they sit in
/// it, with nothing between them, brought forward first with `show`,
/// saved in `file` or a new file: where it went.
async fn panes_shot(
    app: &Rc<App>,
    leaves: &[gtk::Widget],
    root: &gtk::Widget,
    show: bool,
    file: Option<PathBuf>,
) -> Result<String, String> {
    if show {
        for leaf in leaves {
            app.show_pane(leaf);
        }
        for leaf in leaves {
            if !drawn_soon(leaf).await {
                return Err(format!(
                    "pane {} isn't drawn even brought forward: the panes of one stack show one at a time",
                    access::number(leaf)
                ));
            }
        }
    }
    let mut places = Vec::new();
    for leaf in leaves {
        places.push(leaf.compute_bounds(root).ok_or_else(|| format!("pane {} isn't placed", access::number(leaf)))?);
    }
    let area = places.iter().skip(1).fold(places[0], |area, place| area.union(place));
    let snapshot = gtk::Snapshot::new();
    let scale = scale_of(app);
    snapshot.scale(scale as f32, scale as f32);
    snapshot.translate(&graphene::Point::new(-area.x(), -area.y()));
    background(app, &snapshot, &area);
    for (leaf, place) in leaves.iter().zip(&places) {
        snapshot.save();
        snapshot.translate(&graphene::Point::new(place.x(), place.y()));
        snapshot.append_node(drawn(leaf)?);
        snapshot.restore();
    }
    for leaf in leaves {
        page_drawn(&snapshot, leaf, root).await;
    }
    save(app, snapshot, &area, scale, file)
}

/// A picture of the tab whose root is `root`, as it shows, brought forward
/// first with `show` from `leaf`, a pane of it, saved in `file` or a new
/// file: where it went. Browser and application panes that don't let
/// agents in are blank, with their titles.
async fn tab_shot(
    app: &Rc<App>,
    leaf: &gtk::Widget,
    root: &gtk::Widget,
    show: bool,
    file: Option<PathBuf>,
) -> Result<String, String> {
    if show && !root.is_drawable() {
        app.show_pane(leaf);
        if !drawn_soon(root).await {
            return Err(format!("the tab of pane {} isn't shown even brought forward", access::number(leaf)));
        }
    }
    let area = graphene::Rect::new(0.0, 0.0, root.width() as f32, root.height() as f32);
    let snapshot = gtk::Snapshot::new();
    let scale = scale_of(app);
    snapshot.scale(scale as f32, scale as f32);
    background(app, &snapshot, &area);
    snapshot.append_node(drawn(root)?);
    for leaf in panes::every(root).iter().filter(|leaf| leaf.is_drawable()) {
        match access::agents_may_see(leaf) {
            true => page_drawn(&snapshot, leaf, root).await,
            false => blank(app, &snapshot, leaf, root),
        }
    }
    save(app, snapshot, &area, scale, file)
}

/// Waits for `widget` to be drawn, as once it's brought forward: whether
/// it is within `SHOWN_WITHIN`.
async fn drawn_soon(widget: &gtk::Widget) -> bool {
    let mut waited = Duration::ZERO;
    while waited < SHOWN_WITHIN {
        if widget.is_drawable() && drawn(widget).is_ok() {
            // A frame more, drawn as it is now.
            glib::timeout_future(Duration::from_millis(100)).await;
            return widget.is_drawable();
        }
        glib::timeout_future(LOOK_EVERY).await;
        waited += LOOK_EVERY;
    }
    false
}

/// Puts WebKit's own picture of the page that the built-in browser pane
/// at `leaf` shows in place of what the window drew of it, when it drew
/// nothing there: a page drawn in another process can be left out.
async fn page_drawn(snapshot: &gtk::Snapshot, leaf: &gtk::Widget, root: &gtk::Widget) {
    let Some(view) = browser::page_view(leaf).filter(|view| view.is_drawable()) else { return };
    if drawn(view.upcast_ref()).is_ok() {
        return;
    }
    let Some(place) = view.compute_bounds(root) else { return };
    let Ok(texture) = view.snapshot_future(webkit::SnapshotRegion::Visible, webkit::SnapshotOptions::NONE).await else {
        return;
    };
    snapshot.append_texture(&texture, &place);
}

/// Covers what the pane at `leaf` shows, under its header, with the
/// window's background and its title.
fn blank(app: &App, snapshot: &gtk::Snapshot, leaf: &gtk::Widget, root: &gtk::Widget) {
    let content = panes::content_of(leaf).map_or_else(|| leaf.clone(), |content| content.upcast());
    let Some(place) = content.compute_bounds(root) else { return };
    // A pixel over, so nothing of it shows at the edges once scaled.
    let place = place.inset_r(-1.0, -1.0);
    background(app, snapshot, &place);
    let title = panes::title(leaf).english;
    // Not translated: agents read it, as they do what `insulr` prints.
    let (untitled, why) = ("Pane", "Not shown to agents");
    let title = glib::markup_escape_text(if title.is_empty() { untitled } else { &title });
    let layout = root.create_pango_layout(None);
    layout.set_markup(&format!("{title}\n<small>{why}</small>"));
    layout.set_alignment(gtk::pango::Alignment::Center);
    layout.set_ellipsize(gtk::pango::EllipsizeMode::End);
    // Centered across the width it's given, a margin in from each side.
    let margin = 12.0;
    layout.set_width(((place.width() - 2.0 * margin).max(1.0) * gtk::pango::SCALE as f32) as i32);
    let (_, height) = layout.pixel_size();
    snapshot.save();
    snapshot.translate(&graphene::Point::new(place.x() + margin, place.y() + (place.height() - height as f32) / 2.0));
    snapshot.append_layout(&layout, &root.color());
    snapshot.restore();
}

/// Fills `area` with the window's background, which shows between panes
/// and where they're blank.
fn background(app: &App, snapshot: &gtk::Snapshot, area: &graphene::Rect) {
    #[allow(deprecated)]
    let color = app.window.style_context().lookup_color("window_bg_color");
    snapshot.append_color(&color.unwrap_or(gdk::RGBA::BLACK), area);
}

/// The scale the window draws at: 2 on a screen at 200%.
fn scale_of(app: &App) -> f64 {
    app.window.surface().map_or_else(|| f64::from(app.window.scale_factor()), |surface| surface.scale())
}

/// Renders `snapshot`, whose `area` is what's wanted, at `scale`, with the
/// window's renderer, and saves it in `file` or a new file: where it went.
fn save(
    app: &App,
    snapshot: gtk::Snapshot,
    area: &graphene::Rect,
    scale: f64,
    file: Option<PathBuf>,
) -> Result<String, String> {
    let node = snapshot.to_node().ok_or("nothing was drawn")?;
    let renderer = app.window.renderer().ok_or("the window isn't drawn")?;
    let scale = scale as f32;
    // What's wanted starts at the top left, as `snapshot` was moved there.
    let viewport = graphene::Rect::new(
        0.0,
        0.0,
        (area.width() * scale).round().max(1.0),
        (area.height() * scale).round().max(1.0),
    );
    let texture = renderer.render_texture(node, Some(&viewport));
    let path = match file {
        Some(file) => file,
        None => crate::browser_agents::screenshot_path().ok_or("there's nowhere to save a screenshot")?,
    };
    texture.save_to_png(&path).map_err(|e| format!("couldn't save {}: {e}", path.display()))?;
    Ok(format!("{}\n", path.display()))
}
