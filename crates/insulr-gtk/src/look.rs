//! What a window's profile has its panes look like and how they move,
//! beyond its CSS (see `window::look_css`): the focused pane's border and
//! glow, which a tab's root draws (see `glide`), what animates and how
//! fast. The window keeps it (see `set`), and its panes, strips, stacks
//! and transitions read it from there.

use gtk::gdk;
use gtk::prelude::*;

use crate::data::Key;
use crate::settings::{BorderMotion, Layout};

/// On a window: its `Look`.
const KEY: Key<Look> = Key::new("insulr-look");

/// The most each length takes, in pixels.
pub const MAX_GAPS: u32 = 48;
pub const MAX_CORNERS: u32 = 32;
pub const MAX_PADDING: u32 = 32;
pub const MAX_BORDER: u32 = 8;
/// How wide the focused pane's border is unless a layout says otherwise,
/// as style.css draws it.
pub const BORDER: u32 = 2;
pub const MAX_GLOW: u32 = 32;
/// The most an unfocused pane is dimmed or faded, in percent, as one
/// dimmed or faded all the way shows nothing at all.
pub const MAX_DIM: u32 = 90;
pub const MAX_FADE: u32 = 90;
/// The slowest and fastest animations run, in percent of their speed.
pub const SLOWEST: u32 = 25;
pub const FASTEST: u32 = 400;

#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// The focused pane's border, its width, the colors it runs between
    /// while it's a gradient, and how far it glows.
    pub border: u32,
    pub gradient: Option<(gdk::RGBA, gdk::RGBA)>,
    pub glow: u32,
    pub glow_color: gdk::RGBA,
    /// The accent color, which marks where a dragged pane would land.
    pub accent: gdk::RGBA,
    /// The gap around and between panes, and how round their corners are.
    pub gaps: u32,
    pub corners: u32,
    /// How the border goes to the pane the focus moves to.
    pub motion: BorderMotion,
    /// In percent of the animations' speed.
    pub speed: u32,
    /// A tab's root glides its panes to where a change puts them (see
    /// `glide`), and a stack slides the pane coming in front.
    pub panes: bool,
    pub stacks: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            border: BORDER,
            gradient: None,
            glow: 0,
            glow_color: gdk::RGBA::new(0.21, 0.52, 0.89, 1.0),
            accent: gdk::RGBA::new(0.21, 0.52, 0.89, 1.0),
            gaps: 0,
            corners: 0,
            motion: BorderMotion::Jumps,
            speed: 100,
            panes: false,
            stacks: false,
        }
    }
}

impl Look {
    /// The look `layout` gives a window whose accent color is `accent`.
    pub fn of(layout: &Layout, accent: gdk::RGBA) -> Self {
        let mut ring = accent;
        ring.set_alpha(0.92);
        let gradient = crate::profiles::color(layout.border_gradient.trim()).map(|mut end| {
            end.set_alpha(0.92);
            (ring, end)
        });
        let mut glow_color = accent;
        glow_color.set_alpha(0.55);
        Look {
            border: layout.border.min(MAX_BORDER),
            gradient,
            glow: glow(layout),
            glow_color,
            accent,
            gaps: layout.gaps.min(MAX_GAPS),
            corners: corners(layout),
            motion: layout.border_motion,
            speed: layout.animation_speed.clamp(SLOWEST, FASTEST),
            panes: layout.animate_panes,
            stacks: layout.animate_stacks,
        }
    }

    /// Whether a tab's root draws anything of its own around the focused
    /// pane.
    pub fn rings(&self) -> bool {
        self.glow > 0 || self.draws_border()
    }

    /// Whether a tab's root draws the focused pane's border, in place of
    /// the pane's own (see `window::look_css`): to run it between colors,
    /// or to move it to the pane the focus moves to.
    pub fn draws_border(&self) -> bool {
        self.border > 0 && (self.gradient.is_some() || self.motion != BorderMotion::Jumps)
    }

    /// How long an animation of `ms` at full speed takes at this speed.
    pub fn duration(&self, ms: u32) -> u32 {
        (ms * 100 / self.speed.clamp(SLOWEST, FASTEST)).max(1)
    }
}

/// Gives `window`'s panes `look`.
pub fn set(window: &impl IsA<gtk::Window>, look: Look) {
    KEY.set(window.upcast_ref::<gtk::Window>(), look);
}

/// How round `layout` has panes' corners: not at all without gaps between
/// them, where round corners would leave notches.
pub fn corners(layout: &Layout) -> u32 {
    if layout.gaps == 0 { 0 } else { layout.corners.min(MAX_CORNERS) }
}

/// How far `layout` has the focused pane glow: not at all without a gap
/// around it to glow into.
pub fn glow(layout: &Layout) -> u32 {
    if layout.gaps == 0 { 0 } else { layout.glow.min(MAX_GLOW) }
}

/// The look of `widget`'s window, or the default's while it's in none.
pub fn of(widget: &impl IsA<gtk::Widget>) -> Look {
    let root = widget.as_ref().root();
    root.and_then(|root| KEY.get(&root)).unwrap_or_default()
}

/// How long an animation of `ms` at full speed takes in `widget`'s window.
pub fn duration(widget: &impl IsA<gtk::Widget>, ms: u32) -> u32 {
    of(widget).duration(ms)
}

/// An animation on `widget` that gives `target` the values from `from` to
/// `to` over `ms`, slower as it ends. `TimedAnimation::new` would leave one
/// behind each time: libadwaita says it keeps what that returns, which it
/// doesn't, so the binding takes a reference that nothing lets go of.
pub fn animation(
    widget: &impl IsA<gtk::Widget>,
    from: f64,
    to: f64,
    ms: u32,
    target: &adw::CallbackAnimationTarget,
) -> adw::TimedAnimation {
    adw::TimedAnimation::builder()
        .widget(widget)
        .value_from(from)
        .value_to(to)
        .duration(ms)
        .target(target)
        .easing(adw::Easing::EaseOutCubic)
        .build()
}

/// Whether `widget` animates: GTK's animations are on.
pub fn animates(widget: &impl IsA<gtk::Widget>) -> bool {
    widget.as_ref().settings().is_gtk_enable_animations()
}

/// Whether GTK asks the desktop to blur what shows through a window whose
/// CSS has a `backdrop-filter`, as GTK 4.24 does.
pub fn gtk_blurs() -> bool {
    gtk::check_version(4, 24, 0).is_none()
}

/// Whether the desktop can blur what shows through Insulr's windows.
pub fn desktop_blurs() -> bool {
    gtk_blurs() && insulr_compositor::blurs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_follow_the_speed() {
        let look = Look { speed: 200, ..Look::default() };
        assert_eq!(look.duration(240), 120);
        assert_eq!(Look { speed: 1000, ..Look::default() }.duration(240), 60);
    }
}
