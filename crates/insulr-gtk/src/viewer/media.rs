//! Pages for images, video and audio: the file, as large as fits the pane,
//! above a caption with its name and size and links to the folder's other
//! images, video and audio. `page.js` adds what needs the file loaded:
//! zooming images, their size, and the length of video and audio.

use std::fs::Metadata;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use gtk::{gio, glib};

use super::render::{self, escape};
use super::server;
use crate::i18n::{gettext, pgettext};

/// The kinds of image WebKit shows.
const IMAGES: &[&str] = &[
    "image/apng",
    "image/avif",
    "image/bmp",
    "image/gif",
    "image/jpeg",
    "image/jxl",
    "image/png",
    "image/svg+xml",
    "image/vnd.microsoft.icon",
    "image/webp",
    "image/x-bmp",
    "image/x-icon",
];

// Octicons 19.44.0 (MIT, GitHub Inc.).
const PREVIOUS_ICON: &str = "<svg class=\"octicon\" viewBox=\"0 0 16 16\" width=\"16\" height=\"16\" aria-hidden=\"true\"><path d=\"M9.78 12.78a.75.75 0 0 1-1.06 0L4.47 8.53a.75.75 0 0 1 0-1.06l4.25-4.25a.751.751 0 0 1 1.042.018.751.751 0 0 1 .018 1.042L6.06 8l3.72 3.72a.75.75 0 0 1 0 1.06Z\"/></svg>";
const NEXT_ICON: &str = "<svg class=\"octicon\" viewBox=\"0 0 16 16\" width=\"16\" height=\"16\" aria-hidden=\"true\"><path d=\"M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.751.751 0 0 1-1.042-.018.751.751 0 0 1-.018-1.042L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z\"/></svg>";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Image,
    Video,
    Audio,
}

impl Media {
    /// What a file of type `mime` is, if it's one of these.
    pub fn of(mime: &str) -> Option<Media> {
        if IMAGES.contains(&mime) {
            Some(Media::Image)
        } else if mime.starts_with("video/") {
            Some(Media::Video)
        } else if mime.starts_with("audio/") {
            Some(Media::Audio)
        } else {
            None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Media::Image => "image",
            Media::Video => "video",
            Media::Audio => "audio",
        }
    }
}

/// `path`'s type, from its name, or from its first bytes when the name
/// could be something else: `go.mod` could be a module of music.
pub fn mime(path: &Path) -> String {
    let (guess, uncertain) = gio::content_type_guess(Some(path), None);
    let guess = match uncertain.then(|| sniff(path)).flatten() {
        Some(sniffed) => sniffed,
        None => guess,
    };
    gio::content_type_get_mime_type(&guess).map_or_else(|| "application/octet-stream".into(), String::from)
}

/// `path`'s type from its first bytes and its name, or from its bytes alone
/// when they don't settle which of the types its name could be it is.
fn sniff(path: &Path) -> Option<glib::GString> {
    let mut head = Vec::with_capacity(4096);
    std::fs::File::open(path).ok()?.take(4096).read_to_end(&mut head).ok()?;
    match gio::content_type_guess(Some(path), Some(head.as_slice())) {
        (guess, false) => Some(guess),
        (_, true) => Some(gio::content_type_guess(None::<&Path>, Some(head.as_slice())).0),
    }
}

/// The type of the image that `bytes` are, of those WebKit shows, from what
/// they hold alone.
pub fn image_of(bytes: &[u8]) -> Option<String> {
    const SVG: &str = "image/svg+xml";
    if is_svg(bytes) {
        return Some(SVG.into());
    }
    let (guess, _) = gio::content_type_guess(None::<&Path>, Some(&bytes[..bytes.len().min(4096)]));
    let mime = gio::content_type_get_mime_type(&guess)?;
    // It takes any text for an SVG that has the start of one near its own.
    (mime != SVG && IMAGES.contains(&mime.as_str())).then(|| mime.into())
}

/// Whether `bytes` are XML whose first element is an `svg`.
fn is_svg(bytes: &[u8]) -> bool {
    let mut rest = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    loop {
        rest = rest.trim_ascii_start();
        let end: &[u8] = match rest {
            [b'<', b'?', ..] => b"?>",
            [b'<', b'!', b'-', b'-', ..] => b"-->",
            // A document type may have declarations of its own in brackets.
            [b'<', b'!', ..] => match rest.iter().position(|b| matches!(b, b'[' | b'>')) {
                Some(at) if rest[at] == b'[' => b"]>",
                _ => b">",
            },
            _ => break,
        };
        let Some(at) = rest.windows(end.len()).position(|w| w == end) else { return false };
        rest = &rest[at + end.len()..];
    }
    let Some(element) = rest.strip_prefix(b"<") else { return false };
    let name = element.split(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/')).next().unwrap_or_default();
    name == b"svg" || name.ends_with(b":svg")
}

/// The page for `path`, a file of type `mime`, which is `media`.
pub fn body(path: &Path, media: Media, mime: &str, meta: &Metadata) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // A new address each time the file changes, so the view shows it again.
    let version = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let version = format!("{version:x}-{:x}", meta.len());
    let shown = match media {
        Media::Image => format!("<img src=\"{}?v={version}\" alt=\"\">", escape(&href(&name))),
        Media::Video | Media::Audio => match server::url(path, mime) {
            // WebKit copies a file it preloads into memory, so video loads
            // only its length and size until it plays. GStreamer finds an
            // Ogg file's length only by reading it to the end.
            Ok(url) => format!(
                "<{tag} src=\"{}?v={version}\" controls preload=\"{}\"></{tag}>",
                escape(&url),
                if media == Media::Video && !mime.contains("ogg") { "metadata" } else { "auto" },
                tag = media.name()
            ),
            Err(e) => render::notice(&gettext!(
                "Insulr couldn't start the server it plays video and audio from: {error}",
                error = e
            )),
        },
    };
    let mut body = format!(
        "<div class=\"insulr-stage\" data-media=\"{}\">{shown}</div><div class=\"insulr-caption\">\
         <span class=\"insulr-name\" title=\"{name}\">{name}</span><span class=\"insulr-facts\"><span>{}</span></span>",
        media.name(),
        glib::format_size(meta.len()),
        name = escape(&name)
    );
    let siblings = siblings(path);
    if siblings.len() > 1
        && let Some(i) = siblings.iter().position(|p| p == path)
    {
        let (previous, next) = (pgettext("a file", "Previous"), pgettext("a file", "Next"));
        // Translators: Which of the files here it is, such as 3 of 12.
        let count = gettext!("{n} of {total}", n = i + 1, total = siblings.len());
        body.push_str("<span class=\"insulr-steps\">");
        body.push_str(&step(i.checked_sub(1).and_then(|i| siblings.get(i)), "prev", &previous, PREVIOUS_ICON));
        body.push_str(&format!("<span class=\"insulr-count\">{}</span>", escape(&count)));
        body.push_str(&step(siblings.get(i + 1), "next", &next, NEXT_ICON));
        body.push_str("</span>");
    }
    body.push_str("</div>");
    body
}

/// A file's name as a link to it from its folder.
fn href(name: &str) -> String {
    glib::Uri::escape_string(name, None, true).into()
}

/// A link to the page of `to`, or an empty place for one.
fn step(to: Option<&PathBuf>, rel: &str, label: &str, icon: &str) -> String {
    let name = to.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    match name {
        Some(name) => format!(
            "<a class=\"insulr-step\" rel=\"{rel}\" href=\"{}?view\" title=\"{}: {}\">{icon}</a>",
            escape(&href(&name)),
            escape(label),
            escape(&name)
        ),
        None => format!("<span class=\"insulr-step\">{icon}</span>"),
    }
}

/// The images, video and audio in `path`'s folder, in the order the
/// folder lists them.
fn siblings(path: &Path) -> Vec<PathBuf> {
    let Some(dir) = path.parent() else { return Vec::new() };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && Media::of(&mime(p)).is_some()).collect()
        })
        .unwrap_or_default();
    let key = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    files.sort_by_cached_key(key);
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_told_by_their_bytes() {
        for svg in [
            "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            "<svg:svg xmlns:svg=\"http://www.w3.org/2000/svg\"/>",
            "\u{feff}<?xml version=\"1.0\"?>\n<!-- <p> -->\n<!DOCTYPE svg [<!ENTITY a \"b\">]>\n<svg>",
        ] {
            assert_eq!(image_of(svg.as_bytes()).as_deref(), Some("image/svg+xml"), "{svg}");
        }
        assert_eq!(image_of(b"\x89PNG\r\n\x1a\n").as_deref(), Some("image/png"));
        assert_eq!(image_of(b"\xff\xd8\xff\xe0\0\x10JFIF\0").as_deref(), Some("image/jpeg"));
        assert_eq!(image_of(b"GIF89a\x01\0\x01\0").as_deref(), Some("image/gif"));
        for other in ["", "<", "<!--", "<?xml version=\"1.0\"?><config><svg/></config>", "key = \"<svg>\"", "BM=1\n"] {
            assert_eq!(image_of(other.as_bytes()), None, "{other}");
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(Media::of("image/png"), Some(Media::Image));
        assert_eq!(Media::of("image/svg+xml"), Some(Media::Image));
        // WebKit can't show these.
        assert_eq!(Media::of("image/tiff"), None);
        assert_eq!(Media::of("image/heif"), None);
        assert_eq!(Media::of("video/webm"), Some(Media::Video));
        assert_eq!(Media::of("audio/ogg"), Some(Media::Audio));
        assert_eq!(Media::of("application/pdf"), None);
    }

    #[test]
    fn names_that_could_be_text_are_sniffed() {
        let dir = std::env::temp_dir().join(format!("insulr-viewer-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let module = dir.join("go.mod");
        std::fs::write(&module, "module example.com/app\n\ngo 1.24\n").unwrap();
        assert_eq!(Media::of(&mime(&module)), None);
        let music = dir.join("song.ogg");
        std::fs::write(&music, b"OggS\0\x02\0\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\x01\x1e\x01vorbis").unwrap();
        assert_eq!(Media::of(&mime(&music)), Some(Media::Audio));
        std::fs::remove_file(&music).unwrap();
        assert_eq!(mime(Path::new("/nowhere/shot.png")), "image/png");
        std::fs::remove_file(&module).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
