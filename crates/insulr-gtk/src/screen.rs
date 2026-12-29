//! A picture of what a terminal insulrd keeps shows now, drawn from the
//! text and colors insulrd has of its screen (`Request::Read` with
//! `colored`), for the lists that show panes out of sight: Go To's
//! preview and the expo. Of a pane out of sight GTK has only the picture
//! taken as it went, which for an agent at work elsewhere is long out of
//! date.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene, pango};
use insulr_core::api::{Reply, Request};
use insulr_core::terminals::Size;
use unicode_width::UnicodeWidthChar;

use crate::data::Key;
use crate::{daemon, schemes, terminal};

/// How a run of a row looks, as the SGR sequences insulrd gives say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Look {
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
    fg: Color,
    bg: Color,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Color {
    /// The scheme's foreground or background.
    #[default]
    Default,
    /// One of the 256: the scheme's first 16, then xterm's.
    Index(u8),
    Rgb(u8, u8, u8),
}

impl Look {
    /// Takes in what an SGR sequence's parameters, `params`, set.
    fn apply(&mut self, params: &[u16]) {
        let mut i = 0;
        // What `38` and `48` take: `5;n` or `2;r;g;b`.
        let extended = |i: &mut usize| -> Color {
            let at = |n: usize| params.get(*i + n).copied().unwrap_or(0).min(255) as u8;
            match params.get(*i + 1) {
                Some(5) => {
                    let color = Color::Index(at(2));
                    *i += 2;
                    color
                }
                Some(2) => {
                    let color = Color::Rgb(at(2), at(3), at(4));
                    *i += 4;
                    color
                }
                _ => Color::Default,
            }
        };
        if params.is_empty() {
            *self = Look::default();
        }
        while let Some(&param) = params.get(i) {
            match param {
                0 => *self = Look::default(),
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.underline = true,
                7 => self.inverse = true,
                22 => (self.bold, self.dim) = (false, false),
                23 => self.italic = false,
                24 => self.underline = false,
                27 => self.inverse = false,
                30..=37 => self.fg = Color::Index((param - 30) as u8),
                38 => self.fg = extended(&mut i),
                39 => self.fg = Color::Default,
                40..=47 => self.bg = Color::Index((param - 40) as u8),
                48 => self.bg = extended(&mut i),
                49 => self.bg = Color::Default,
                90..=97 => self.fg = Color::Index((param - 90 + 8) as u8),
                100..=107 => self.bg = Color::Index((param - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }
}

/// A row's runs of text, each in one look, and the look it ends in, which
/// the next row starts with.
fn runs(row: &str, mut look: Look) -> (Vec<(Look, String)>, Look) {
    let mut runs: Vec<(Look, String)> = Vec::new();
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.next_if_eq(&'[').is_none() {
                continue;
            }
            let mut sequence = String::new();
            let mut last = None;
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    last = Some(c);
                    break;
                }
                sequence.push(c);
            }
            if last == Some('m') {
                let params: Vec<u16> = sequence.split(';').map(|p| p.parse().unwrap_or(0)).collect();
                look.apply(if sequence.is_empty() { &[] } else { &params });
            }
            continue;
        }
        if c.is_control() {
            continue;
        }
        match runs.last_mut() {
            Some((same, text)) if *same == look => text.push(c),
            _ => runs.push((look, c.to_string())),
        }
    }
    (runs, look)
}

/// How many of the terminal's cells `text` takes.
fn cells(text: &str) -> usize {
    text.chars().filter_map(|c| c.width()).sum()
}

/// The pieces that a row of `text` is drawn in, each with its column. A wide character is a piece of its own, as the font
/// that has it seldom makes it just two cells wide, and what follows goes
/// where the terminal has it.
fn pieces(text: &str) -> Vec<(usize, String)> {
    let mut pieces: Vec<(usize, String)> = Vec::new();
    let (mut col, mut after_wide) = (0, true);
    for c in text.chars() {
        let width = c.width().unwrap_or(0);
        match pieces.last_mut() {
            // A mark goes with the character it's on.
            Some((_, piece)) if width == 0 || (width == 1 && !after_wide) => piece.push(c),
            _ => pieces.push((col, c.to_string())),
        }
        if width > 0 {
            after_wide = width > 1;
        }
        col += width;
    }
    pieces
}

/// The colors a terminal draws with, as a picture of it needs them.
struct Colors {
    foreground: gdk::RGBA,
    background: gdk::RGBA,
    palette: Vec<gdk::RGBA>,
}

impl Colors {
    fn of(variant: &schemes::Variant) -> Colors {
        let rgba = |s: &str| gdk::RGBA::parse(s).unwrap_or(gdk::RGBA::BLACK);
        Colors {
            foreground: rgba(&variant.foreground),
            background: rgba(&variant.background),
            palette: variant.palette.iter().map(|c| rgba(c)).collect(),
        }
    }

    /// `color`, or `default` for the scheme's own.
    fn get(&self, color: Color, default: gdk::RGBA) -> gdk::RGBA {
        let byte = |v: u8| f32::from(v) / 255.0;
        match color {
            Color::Default => default,
            Color::Index(i) if i < 16 => self.palette.get(usize::from(i)).copied().unwrap_or(default),
            // xterm's 6×6×6 cube, then its grays.
            Color::Index(i) if i < 232 => {
                let level = |v: u8| if v == 0 { 0.0 } else { byte(55 + 40 * v) };
                let i = i - 16;
                gdk::RGBA::new(level(i / 36), level((i / 6) % 6), level(i % 6), 1.0)
            }
            Color::Index(i) => {
                let gray = byte(8 + 10 * (i - 232));
                gdk::RGBA::new(gray, gray, gray, 1.0)
            }
            Color::Rgb(r, g, b) => gdk::RGBA::new(byte(r), byte(g), byte(b), 1.0),
        }
    }

    /// The text's color and what's behind it, for `look`.
    fn of_look(&self, look: &Look) -> (gdk::RGBA, gdk::RGBA) {
        let (fg, bg) = (self.get(look.fg, self.foreground), self.get(look.bg, self.background));
        if look.inverse { (bg, fg) } else { (fg, bg) }
    }
}

/// How wide and tall a character cell is in `font`, in pixels.
pub fn cell_size(context: &pango::Context, font: &pango::FontDescription) -> (f64, f64) {
    const SAMPLE: &str = "MMMMMMMMMM";
    let layout = pango::Layout::new(context);
    layout.set_font_description(Some(font));
    layout.set_text(SAMPLE);
    let (_, logical) = layout.pixel_extents();
    (f64::from(logical.width()) / SAMPLE.len() as f64, f64::from(logical.height()))
}

/// Draws `text`, a terminal's screen of `size` as insulrd's `colored`
/// gives it, in `font` and the colors of `variant`.
pub fn draw(
    text: &str,
    size: Size,
    context: &pango::Context,
    font: &pango::FontDescription,
    variant: &schemes::Variant,
) -> Option<gdk::Paintable> {
    let colors = Colors::of(variant);
    let (cw, ch) = cell_size(context, font);
    let (cw, ch) = (cw as f32, ch as f32);
    let (width, height) = (f32::from(size.cols.max(1)) * cw, f32::from(size.rows.max(1)) * ch);
    let snapshot = gtk::Snapshot::new();
    snapshot.append_color(&colors.background, &graphene::Rect::new(0.0, 0.0, width, height));
    let mut look = Look::default();
    for (r, row) in text.split('\n').take(usize::from(size.rows)).enumerate() {
        let y = r as f32 * ch;
        let (row_runs, ends) = runs(row, look);
        look = ends;
        let (mut parts, mut shown, mut col) = (Vec::new(), String::new(), 0usize);
        for (look, run) in &row_runs {
            let (fg, bg) = colors.of_look(look);
            let n = cells(run);
            if bg != colors.background {
                snapshot.append_color(&bg, &graphene::Rect::new(col as f32 * cw, y, n as f32 * cw, ch));
            }
            let within = shown.len()..shown.len() + run.len();
            shown.push_str(run);
            col += n;
            let channel = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
            let mut part = |attr: pango::Attribute| parts.push((within.clone(), attr));
            part(pango::AttrColor::new_foreground(channel(fg.red()), channel(fg.green()), channel(fg.blue())).into());
            if look.bold {
                part(pango::AttrInt::new_weight(pango::Weight::Bold).into());
            }
            if look.dim {
                part(pango::AttrInt::new_foreground_alpha(u16::MAX / 2).into());
            }
            if look.italic {
                part(pango::AttrInt::new_style(pango::Style::Italic).into());
            }
            if look.underline {
                part(pango::AttrInt::new_underline(pango::Underline::Single).into());
            }
        }
        let mut start = 0;
        for (col, piece) in pieces(&shown) {
            let within = start..start + piece.len();
            start = within.end;
            if piece.trim().is_empty() {
                continue;
            }
            let attrs = pango::AttrList::new();
            for (over, attr) in &parts {
                let (from, to) = (over.start.max(within.start), over.end.min(within.end));
                if from < to {
                    let mut attr = attr.clone();
                    attr.set_start_index((from - within.start) as u32);
                    attr.set_end_index((to - within.start) as u32);
                    attrs.insert(attr);
                }
            }
            let layout = pango::Layout::new(context);
            layout.set_font_description(Some(font));
            layout.set_text(&piece);
            layout.set_attributes(Some(&attrs));
            snapshot.save();
            snapshot.translate(&graphene::Point::new(col as f32 * cw, y));
            snapshot.append_layout(&layout, &colors.foreground);
            snapshot.restore();
        }
    }
    snapshot.to_paintable(Some(&graphene::Size::new(width, height)))
}

/// What a picture was last asked to show, to tell a reply for what it
/// showed before from the one it waits for.
const ASKED: Key<u64> = Key::new("insulr-screen-asked");

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

/// Shows in `picture` what the pane `leaf` shows now, once insulrd says,
/// when it's out of sight and its terminal is one insulrd keeps, and then
/// runs `drawn`. It's drawn in the look of the pane's profile, or of
/// `look` when the pane has none of Insulr's own. A picture asked to show
/// something else meanwhile, with `None` for nothing in particular, is
/// left be.
pub fn freshen(
    picture: &gtk::Picture,
    leaf: Option<&gtk::Widget>,
    look: &Rc<terminal::Shared>,
    drawn: impl FnOnce() + 'static,
) {
    let asked = NEXT.with(|n| n.replace(n.get() + 1));
    ASKED.set(picture, asked);
    let Some(leaf) = leaf.filter(|leaf| !crate::panes::in_sight(leaf)) else { return };
    let Some(id) = crate::events::terminal_of(leaf) else { return };
    let shared = terminal::shared_of(leaf).unwrap_or_else(|| look.clone());
    let picture = picture.downgrade();
    glib::spawn_future_local(async move {
        let request = Request::Read { id, history: 0, last_command: false, after: None, wait_ms: 0, colored: true };
        let Ok(Reply::Screen { text, size: Some(size), .. }) = daemon::call(request).await else { return };
        let Some(picture) = picture.upgrade().filter(|picture| ASKED.get(picture) == Some(asked)) else { return };
        let (font, variant) = {
            let settings = shared.settings.borrow();
            let dark = adw::StyleManager::default().is_dark();
            let variant = settings.terminal_colors(dark);
            (pango::FontDescription::from_string(&settings.terminal_font()), variant)
        };
        if let Some(image) = draw(&text, size, &picture.pango_context(), &font, &variant) {
            picture.set_paintable(Some(&image));
            drawn();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_looks_insulrd_gives() {
        let (row, ends) = runs("plain \x1b[0;1;38;5;1mred\x1b[0m \x1b[0;38;2;1;2;3;48;5;4mrgb", Look::default());
        let texts: Vec<&str> = row.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(texts, ["plain ", "red", " ", "rgb"]);
        assert_eq!(row[1].0, Look { bold: true, fg: Color::Index(1), ..Look::default() });
        assert_eq!(row[3].0, Look { fg: Color::Rgb(1, 2, 3), bg: Color::Index(4), ..Look::default() });
        // the next row starts as this one ends
        assert_eq!(ends, row[3].0);
        assert_eq!(runs("x", ends).0[0].0, ends);
    }

    #[test]
    fn reads_the_shorter_sequences_too() {
        let mut look = Look::default();
        look.apply(&[1, 31, 44]);
        assert_eq!(look, Look { bold: true, fg: Color::Index(1), bg: Color::Index(4), ..Look::default() });
        look.apply(&[22, 92, 49]);
        assert_eq!(look, Look { fg: Color::Index(10), ..Look::default() });
        look.apply(&[7]);
        look.apply(&[]);
        assert_eq!(look, Look::default());
        // what isn't SGR, and controls, are dropped
        let (row, _) = runs("a\x1b[2Kb\x07c", Look::default());
        assert_eq!(row, [(Look::default(), "abc".to_string())]);
    }

    #[test]
    fn text_takes_the_cells_a_terminal_gives_it() {
        assert_eq!(cells("plain é"), 7);
        assert_eq!(cells("漢字 😀"), 7);
        // marks go on what's before them
        assert_eq!(cells("e\u{301}te\u{301}"), 3);
    }

    #[test]
    fn wide_characters_are_drawn_in_their_own_cells() {
        let of = |text: &str| pieces(text).into_iter().collect::<Vec<_>>();
        let expect = |pieces: &[(usize, &str)]| pieces.iter().map(|(n, s)| (*n, s.to_string())).collect::<Vec<_>>();
        assert_eq!(of("plain e\u{301}t"), expect(&[(0, "plain e\u{301}t")]));
        assert_eq!(of("a漢字b c"), expect(&[(0, "a"), (1, "漢"), (3, "字"), (5, "b c")]));
        assert_eq!(of("漢\u{301}a"), expect(&[(0, "漢\u{301}"), (2, "a")]));
        assert_eq!(of(""), []);
    }

    #[test]
    fn colors_come_from_the_scheme_then_xterms_256() {
        let variant = schemes::Variant {
            foreground: "#ffffff".into(),
            background: "#000000".into(),
            palette: (0..16).map(|i| format!("#{i:02x}0000")).collect(),
        };
        let colors = Colors::of(&variant);
        let hex = |c: gdk::RGBA| {
            format!(
                "{:02x}{:02x}{:02x}",
                (c.red() * 255.0).round() as u8,
                (c.green() * 255.0).round() as u8,
                (c.blue() * 255.0).round() as u8
            )
        };
        assert_eq!(hex(colors.get(Color::Index(3), colors.foreground)), "030000");
        assert_eq!(hex(colors.get(Color::Index(16), colors.foreground)), "000000");
        assert_eq!(hex(colors.get(Color::Index(196), colors.foreground)), "ff0000");
        assert_eq!(hex(colors.get(Color::Index(232), colors.foreground)), "080808");
        assert_eq!(hex(colors.get(Color::Default, colors.background)), "000000");
        // inverse swaps them
        let (fg, bg) = colors.of_look(&Look { inverse: true, ..Look::default() });
        assert_eq!((hex(fg), hex(bg)), ("000000".into(), "ffffff".into()));
    }
}
