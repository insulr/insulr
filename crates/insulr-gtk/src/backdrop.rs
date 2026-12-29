//! Background images as terminals and windows show them: the picture
//! itself, or a blurred copy of it. Each copy is made once, in a thread of
//! its own, and kept in `~/.cache/insulr/backgrounds` under a name that
//! changes with the picture's file and how far it's blurred.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk::{gdk, glib};

/// The widest a blurred copy is, in pixels, as blurring needs no more. Its
/// blur is in its own pixels.
pub const BLURRED_SIZE: u32 = 1920;
/// The most a picture is blurred.
pub const MAX_BLUR: u32 = 64;

/// What's blurring a picture, by the picture's path: whether a copy is
/// being made, the one wanted after it, and what to call once it's made.
#[derive(Default)]
struct Blurring {
    running: bool,
    next: Option<(u32, PathBuf)>,
    waiting: Vec<Box<dyn FnOnce()>>,
}

thread_local! {
    static BLURRING: RefCell<HashMap<PathBuf, Blurring>> = RefCell::default();
    /// The copies that couldn't be made, as of a file that's no picture.
    static FAILED: RefCell<HashSet<PathBuf>> = RefCell::default();
}

/// The picture at `path` blurred `radius` pixels, as a file to show now:
/// the copy once it's made, and the picture itself until then, `done`
/// being called once the copy is there.
pub fn shown(path: &str, radius: u32, done: impl FnOnce() + 'static) -> PathBuf {
    let source = PathBuf::from(path.trim());
    let radius = radius.min(MAX_BLUR);
    if radius == 0 {
        return source;
    }
    let Some(copy) = copy_of(&source, radius) else { return source };
    if copy.exists() {
        return copy;
    }
    if FAILED.with_borrow(|failed| failed.contains(&copy)) {
        return source;
    }
    let start = BLURRING.with_borrow_mut(|all| {
        let blurring = all.entry(source.clone()).or_default();
        blurring.waiting.push(Box::new(done));
        if blurring.running {
            blurring.next = Some((radius, copy.clone()));
            return false;
        }
        blurring.running = true;
        true
    });
    if start {
        blur_in_thread(source.clone(), radius, copy);
    }
    source
}

/// Where the copy of the picture at `source` blurred `radius` goes: named
/// for its path, size and when it was changed, so a new picture there is
/// blurred again. None for a picture that isn't there.
fn copy_of(source: &Path, radius: u32) -> Option<PathBuf> {
    let meta = std::fs::metadata(source).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    meta.modified().ok().hash(&mut hasher);
    Some(dir().join(format!("{:016x}-{radius}.png", hasher.finish())))
}

fn dir() -> PathBuf {
    insulr_core::paths::cache_dir().join("backgrounds")
}

fn blur_in_thread(source: PathBuf, radius: u32, copy: PathBuf) {
    std::thread::spawn(move || {
        let failed = blur_file(&source, radius, &copy).err().map(|e| {
            eprintln!("insulr: can't blur {}: {e}", source.display());
            copy
        });
        glib::MainContext::default().invoke(move || {
            FAILED.with_borrow_mut(|all| all.extend(failed));
            made(source);
        });
    });
}

/// A copy of `source` was made, or couldn't be: what waited for it is
/// told, and the copy wanted next is made.
fn made(source: PathBuf) {
    let (waiting, next) = BLURRING.with_borrow_mut(|all| {
        let Some(blurring) = all.get_mut(&source) else { return (Vec::new(), None) };
        blurring.running = false;
        let next = blurring.next.take().filter(|(_, copy)| !copy.exists());
        blurring.running = next.is_some();
        let waiting = std::mem::take(&mut blurring.waiting);
        if !blurring.running {
            all.remove(&source);
        }
        (waiting, next)
    });
    if let Some((radius, copy)) = next {
        blur_in_thread(source, radius, copy);
    }
    for done in waiting {
        done();
    }
}

/// Writes `source` blurred `radius` pixels, no wider or taller than
/// `BLURRED_SIZE`, to `copy`, leaving out the copies of it blurred by
/// other amounts.
fn blur_file(source: &Path, radius: u32, copy: &Path) -> Result<(), String> {
    let texture = gdk::Texture::from_filename(source).map_err(|e| e.to_string())?;
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    let (bytes, stride) = downloader.download_bytes();
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let (mut pixels, width, height) = shrink(&bytes, stride, width, height, BLURRED_SIZE as usize);
    blur(&mut pixels, width, height, radius as f64);
    let blurred = gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::R8g8b8a8Premultiplied,
        &glib::Bytes::from_owned(pixels),
        width * 4,
    );
    let dir = copy.parent().ok_or("no directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let partial = copy.with_extension("png.part");
    blurred.save_to_png(&partial).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, copy).map_err(|e| e.to_string())?;
    // The same picture blurred otherwise, as a slider passes through.
    let name = copy.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let stem = name.split_once('-').map(|(stem, _)| format!("{stem}-")).unwrap_or_default();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let other = entry.file_name();
            let other = other.to_string_lossy();
            if other != name && other.starts_with(&stem) && other.ends_with(".png") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// The RGBA pixels of a picture `width` by `height`, rows `stride` bytes
/// apart, made smaller by a whole factor until neither side is over
/// `most`, each pixel the mean of those it stands for.
fn shrink(bytes: &[u8], stride: usize, width: usize, height: usize, most: usize) -> (Vec<u8>, usize, usize) {
    let factor = width.max(height).div_ceil(most).max(1);
    let (w, h) = ((width / factor).max(1), (height / factor).max(1));
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for sy in y * factor..((y + 1) * factor).min(height) {
                for sx in x * factor..((x + 1) * factor).min(width) {
                    let at = sy * stride + sx * 4;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += u32::from(bytes[at + c]);
                    }
                    count += 1;
                }
            }
            let at = (y * w + x) * 4;
            for c in 0..4 {
                out[at + c] = (sum[c] / count.max(1)) as u8;
            }
        }
    }
    (out, w, h)
}

/// Blurs RGBA `pixels`, `width` by `height`, as a Gaussian blur of
/// standard deviation `sigma` would, with three box blurs each way, the
/// edges carried on outwards.
fn blur(pixels: &mut [u8], width: usize, height: usize, sigma: f64) {
    if sigma <= 0.0 || width == 0 || height == 0 {
        return;
    }
    let mut scratch = vec![0u8; pixels.len()];
    for radius in boxes(sigma) {
        box_pass(pixels, &mut scratch, width, height, radius, true);
        box_pass(&scratch, pixels, width, height, radius, false);
    }
}

/// The radii of three box blurs that come out as a Gaussian of `sigma`.
fn boxes(sigma: f64) -> [usize; 3] {
    let n = 3.0;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut lower = ideal.floor() as i64;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let upper = lower + 2;
    let lower_f = lower as f64;
    let m = ((12.0 * sigma * sigma - n * lower_f * lower_f - 4.0 * n * lower_f - 3.0 * n) / (-4.0 * lower_f - 4.0))
        .round() as i64;
    let mut out = [0usize; 3];
    for (i, radius) in out.iter_mut().enumerate() {
        let size = if (i as i64) < m { lower } else { upper };
        *radius = ((size.max(1) - 1) / 2) as usize;
    }
    out
}

/// One box blur of `radius`, from `from` into `to`, along rows or down
/// columns.
fn box_pass(from: &[u8], to: &mut [u8], width: usize, height: usize, radius: usize, rows: bool) {
    let (lines, length) = if rows { (height, width) } else { (width, height) };
    let at = |line: usize, i: usize| if rows { (line * width + i) * 4 } else { (i * width + line) * 4 };
    let span = (2 * radius + 1) as u32;
    for line in 0..lines {
        for c in 0..4 {
            let get = |i: isize| u32::from(from[at(line, i.clamp(0, length as isize - 1) as usize) + c]);
            let mut sum: u32 = (-(radius as isize)..=radius as isize).map(get).sum();
            for i in 0..length {
                to[at(line, i) + c] = ((sum + span / 2) / span) as u8;
                sum += get(i as isize + radius as isize + 1);
                sum -= get(i as isize - radius as isize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_by_a_whole_factor() {
        let bytes = vec![200u8; 10 * 6 * 4];
        let (out, w, h) = shrink(&bytes, 40, 10, 6, 4);
        assert_eq!((w, h), (3, 2));
        assert!(out.iter().all(|b| *b == 200));
    }

    #[test]
    fn a_blur_keeps_a_flat_picture_flat_and_spreads_a_spot() {
        let mut flat = vec![90u8; 8 * 8 * 4];
        blur(&mut flat, 8, 8, 3.0);
        assert!(flat.iter().all(|b| *b == 90));
        let mut spot = vec![0u8; 9 * 9 * 4];
        let middle = (4 * 9 + 4) * 4;
        spot[middle..middle + 4].copy_from_slice(&[255; 4]);
        blur(&mut spot, 9, 9, 1.5);
        assert!(spot[middle] < 255 && spot[middle] > 0);
        assert!(spot[(4 * 9 + 6) * 4] > 0);
    }

    #[test]
    fn three_boxes_stand_for_a_gaussian() {
        assert_eq!(boxes(0.5), [0, 0, 0]);
        let [a, b, c] = boxes(10.0);
        assert!(a <= b && b <= c && c - a <= 1 && (8..=10).contains(&a));
    }
}
