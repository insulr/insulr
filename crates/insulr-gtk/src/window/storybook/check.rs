//! The stories as tests, as Storybook's test runner has them: `--check`
//! builds each story in turn in the storybook's window, and a story fails
//! when its build panics, GTK warns while it shows, or a control in it has
//! no name for a screen reader (see `named`). A story whose widget
//! changes in place (see `updating`) is then changed to as well, from the
//! nearest story before it of its component that differs from it only in
//! args its widget changes in place, going round from the last, and fails
//! when it panics, GTK warns, or it then looks otherwise than built.
//! `--shots DIR` saves each story as `DIR/<id>.png`, its `/` a `--`, and
//! `--compare DIR` fails each that no longer looks as the PNG of that name
//! in DIR does, saving where they differ as `<id>.diff.png` beside its
//! shot. A story changed to that looks otherwise than built is saved there
//! too, as `<id>.changed.png`, with `<id>.changed.diff.png`. An id after
//! `--storybook` checks only the stories whose ids start with it.
//! `--translated` fails each that shows a text that isn't marked for
//! translation (see `translated`), and names the translations that are cut
//! off. It changes no story to another.
//!
//! Animations are off while it checks, so that a story looks the same each
//! time. It exits with 1 when any story failed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::ui::{Book, Shown, texture_of};
use super::*;

/// How long a story that's played has to show before it's judged: long
/// enough for what its `play` does.
const PLAYED: Duration = Duration::from_millis(350);

/// How many frames are drawn before a picture of a story that's to look the
/// same as the one before it, for it to have settled (see `settled`).
const FRAMES: u32 = 3;

/// How long a story has to settle before it's judged as it is, as one with a
/// spinner that never stops is.
const LIMIT: Duration = Duration::from_secs(5);

/// How far apart a channel of a pixel can be before the pixel differs.
const TOLERANCE: u8 = 24;

/// Every component's id, and under each its stories' ids.
pub(super) fn list(components: &[Component]) -> Vec<String> {
    let mut lines = Vec::new();
    for component in components {
        lines.push(component.id());
        for s in 0..component.stories.len() {
            lines.push(format!("  {}", component.story_id(s)));
        }
    }
    lines
}

/// One thing the check does to story `s` of component `c`: build it, or
/// change another of its stories to it where it is.
#[derive(Clone, Copy)]
enum Step {
    Build(usize, usize),
    Change(usize, usize),
}

/// What's checked of the stories whose ids start with `wanted`: each
/// built, then changed to, if its component's own render builds it. One
/// played once it's drawn is only changed from, as a change can't play
/// it. For `translated`, each is only built: a change says nothing more of
/// its texts.
fn steps(components: &[Component], wanted: &str, translated: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    for (c, component) in components.iter().enumerate() {
        for (s, story) in component.stories.iter().enumerate() {
            if !component.story_id(s).starts_with(wanted) {
                continue;
            }
            steps.push(Step::Build(c, s));
            if story.render.is_none() && story.play.is_none() && !translated {
                steps.push(Step::Change(c, s));
            }
        }
    }
    steps
}

/// The story of component `c` that story `s` is changed to from: the
/// nearest before it, going round from the last, of those its own render
/// builds, that differs from it, and only in what `update` changes. Those
/// the stage shows by itself, as gaps, are no exception: they change
/// where a divider or a scrolling tab is first put, which then stays.
fn changed_from(component: &Component, s: usize, update: &Update, globals: &Args) -> Option<usize> {
    let to = component.story_args(s).over(globals);
    let n = component.stories.len();
    (1..n).map(|back| (s + n - back) % n).filter(|from| component.stories[*from].render.is_none()).find(|from| {
        let differing = component.story_args(*from).over(globals).differing(&to);
        !differing.is_empty() && differing.iter().all(|key| update.keys.contains(&key.as_str()))
    })
}

/// Checks the stories `asked` names, one after another, then closes the
/// window.
pub(super) fn run(book: &Rc<Book>, asked: &Asked) {
    let wanted = asked.id.clone().unwrap_or_default();
    let steps = steps(&book.components, &wanted, asked.translated);
    if steps.is_empty() {
        eprintln!("storybook: no story's id starts with {wanted}");
        EXIT.set(1);
        book.window.close();
        return;
    }
    if let Some(dir) = &asked.shots
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        eprintln!("storybook: couldn't make {}: {e}", dir.display());
    }
    if asked.translated && !translated::is_translated() {
        eprintln!("storybook: Insulr isn't translated here. scripts/check-translated.sh runs this in a language");
        EXIT.set(1);
        book.window.close();
        return;
    }
    book.set_global("animations", "false");
    let state = Rc::new(Checking::new(steps, asked.clone(), None));
    if !state.tells {
        eprintln!("storybook: accessibility is off, so the controls' names aren't checked");
    }
    // What GTK says as it starts is no story's.
    settled(book.clone(), Duration::ZERO, move |book, _| next(book, state));
}

/// Checks every story in the storybook's window as it's open, as its
/// button does, marking in the list those that fail, then goes back to
/// what it showed.
pub(super) fn run_here(book: &Rc<Book>) {
    let here = Here {
        shown: book.shown.get(),
        open: book.open_components(),
        animations: book.globals.borrow().get("animations").to_string(),
    };
    book.check_button.set_sensitive(false);
    book.set_global("animations", "false");
    let state = Rc::new(Checking::new(steps(&book.components, "", false), Asked::default(), Some(here)));
    next(book.clone(), state);
}

struct Checking {
    steps: Vec<Step>,
    at: Cell<usize>,
    /// How many stories there are to check, how many have been, how many
    /// of those were changed to as well, and how many failed.
    stories: usize,
    checked: Cell<usize>,
    changed: Cell<usize>,
    failed: Cell<usize>,
    /// What's wrong with the story being checked, so far, and the story it
    /// was changed to from.
    problems: RefCell<Vec<String>>,
    from: RefCell<Option<String>>,
    /// How the story last built looked, and what changes its widget in
    /// place, while it has that and was built without a fault.
    built: RefCell<Option<(gdk::Texture, Rc<Update>)>>,
    /// Whether controls without a name can be told (see `named`).
    tells: bool,
    asked: Asked,
    /// Where a check from the window's button started, to go back to.
    here: Option<Here>,
}

impl Checking {
    fn new(steps: Vec<Step>, asked: Asked, here: Option<Here>) -> Checking {
        Checking {
            stories: steps.iter().filter(|step| matches!(step, Step::Build(..))).count(),
            steps,
            at: Cell::new(0),
            checked: Cell::new(0),
            changed: Cell::new(0),
            failed: Cell::new(0),
            problems: RefCell::default(),
            from: RefCell::default(),
            built: RefCell::default(),
            tells: named::can_tell(),
            asked,
            here,
        }
    }
}

struct Here {
    shown: Shown,
    open: HashSet<usize>,
    animations: String,
}

fn next(book: Rc<Book>, state: Rc<Checking>) {
    let Some(&step) = state.steps.get(state.at.get()) else {
        finish(&book, &state);
        return;
    };
    state.at.set(state.at.get() + 1);
    match step {
        Step::Build(c, s) => build(book, state, c, s),
        Step::Change(c, s) => change(book, state, c, s),
    }
}

/// Says what the check found, and goes back to what was shown, or closes
/// the window.
fn finish(book: &Rc<Book>, state: &Checking) {
    let (all, failed, changed) = (state.stories, state.failed.get(), state.changed.get());
    match &state.here {
        Some(here) => {
            let found = match failed {
                0 => format!("All {all} stories passed"),
                1 => format!("1 of {all} stories failed"),
                _ => format!("{failed} of {all} stories failed"),
            };
            book.checked.set_label(&found);
            book.checked.set_tooltip_text(Some(&format!("{found}. {changed} of them were changed to in place too.")));
            book.check_button.set_sensitive(true);
            book.set_global("animations", &here.animations);
            book.show(here.shown, &[]);
            book.set_open_components(&here.open);
        }
        None => {
            println!("{all} stories, {changed} of them changed to in place too, {failed} failed");
            EXIT.set(u8::from(failed > 0));
            book.window.close();
        }
    }
}

/// Calls `then` with a picture of the story shown once it has settled, and
/// no sooner than `least` from now: when two pictures of it in a row are the
/// same. Between them some frames are drawn and what waits for an idle has
/// run, so it takes longer on a busy machine, as they do.
fn settled(book: Rc<Book>, least: Duration, then: impl FnOnce(Rc<Book>, Result<gdk::Texture, String>) + 'static) {
    let settling = Rc::new(Settling {
        since: Instant::now(),
        least,
        last: RefCell::default(),
        then: RefCell::new(Some(Box::new(then))),
    });
    // No frames are drawn while the window is out of sight.
    let (late, shown) = (settling.clone(), book.clone());
    glib::timeout_add_local_once(LIMIT, move || look(shown, late));
    look_again(book, settling);
}

type Then = dyn FnOnce(Rc<Book>, Result<gdk::Texture, String>);

/// A story that's settling: since when, how long it has to at least, its
/// last picture, and what to do once it has.
struct Settling {
    since: Instant,
    least: Duration,
    last: RefCell<Option<Result<gdk::Texture, String>>>,
    then: RefCell<Option<Box<Then>>>,
}

/// Looks at the story again some frames from now.
fn look_again(book: Rc<Book>, settling: Rc<Settling>) {
    let frames = Cell::new(0);
    book.window.clone().add_tick_callback(move |_, _| {
        frames.set(frames.get() + 1);
        if frames.get() < FRAMES {
            return glib::ControlFlow::Continue;
        }
        let (book, settling) = (book.clone(), settling.clone());
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            look(book.clone(), settling.clone());
            glib::ControlFlow::Break
        });
        glib::ControlFlow::Break
    });
}

/// Takes a picture of the story, and is done with it when it has settled.
fn look(book: Rc<Book>, settling: Rc<Settling>) {
    if settling.then.borrow().is_none() {
        return;
    }
    let drawn = texture_of(book.frame.upcast_ref());
    let same = match (&drawn, &*settling.last.borrow()) {
        (Ok(now), Some(Ok(last))) => {
            (now.width(), now.height()) == (last.width(), last.height()) && pixels(now) == pixels(last)
        }
        (Err(now), Some(Err(last))) => now == last,
        _ => false,
    };
    let elapsed = settling.since.elapsed();
    if (same && elapsed >= settling.least) || elapsed >= LIMIT {
        settling.last.take();
        let then = settling.then.take();
        if let Some(then) = then {
            then(book, drawn);
        }
        return;
    }
    settling.last.replace(Some(drawn));
    look_again(book, settling);
}

/// Builds story `s` of component `c`, and judges it once it has settled.
fn build(book: Rc<Book>, state: Rc<Checking>, c: usize, s: usize) {
    if state.here.is_some() {
        book.checked.set_label(&format!("Checking {} of {}", state.checked.get() + 1, state.stories));
    }
    translated::forget();
    book.show(Shown::Story(c, s), &[]);
    let least = least(&book, c, s);
    settled(book, least, move |book, drawn| {
        let id = book.components[c].story_id(s);
        let mut problems: Vec<String> = Vec::new();
        if let Some(failed) = book.failed.borrow().clone() {
            problems.push(failed);
        }
        problems.extend(book.warned.borrow().iter().cloned());
        if state.tells {
            problems.extend(named::nameless(book.frame.upcast_ref()));
        }
        if state.asked.translated {
            let component = &book.components[c];
            let (shown, known) = (book.frame.upcast_ref(), translated::known(component, &component.story_args(s)));
            if translated::is_made_up() {
                problems.extend(translated::untranslated(shown, &known));
            }
            for text in translated::cut_off(shown, &known) {
                println!("cut   {id}  {text:?}");
            }
        }
        let update = book.frame.first_child().and_then(|widget| update_of(&widget)).filter(|_| problems.is_empty());
        problems.extend(judge(&drawn, &id, &state.asked));
        state.built.replace(drawn.ok().zip(update));
        state.problems.replace(problems);
        if !matches!(state.steps.get(state.at.get()), Some(Step::Change(..))) {
            done(&state, &id);
        }
        next(book, state);
    });
}

/// Builds the story of component `c` that story `to` is changed to from
/// (see `changed_from`), changes it to `to` where it is, and once that has
/// settled, judges it against `to` as it was built just before.
fn change(book: Rc<Book>, state: Rc<Checking>, c: usize, to: usize) {
    let component = &book.components[c];
    let id = component.story_id(to);
    let globals = book.globals.borrow().clone();
    let built = state.built.take();
    let from = built.as_ref().and_then(|(_, update)| changed_from(component, to, update, &globals));
    let (Some((built, _)), Some(from)) = (built, from) else {
        done(&state, &id);
        next(book, state);
        return;
    };
    book.show(Shown::Story(c, from), &[]);
    let least = least(&book, c, from);
    settled(book, least, move |book, _| {
        book.failed.replace(None);
        book.warned.borrow_mut().clear();
        let from = book.components[c].story_id(from);
        // One that failed to build says so itself.
        if !book.change_to(to) {
            done(&state, &id);
            next(book, state);
            return;
        }
        settled(book, Duration::ZERO, move |book, drawn| {
            let mut problems: Vec<String> = Vec::new();
            if let Some(failed) = book.failed.borrow().clone() {
                problems.push(failed);
            }
            problems.extend(book.warned.borrow().iter().cloned());
            match drawn {
                Ok(texture) => {
                    let name = id.replace('/', "--");
                    let diff = state.asked.shots.as_ref().map(|dir| dir.join(format!("{name}.changed.diff.png")));
                    if let Some(differs) = differ(&texture, &built, diff) {
                        problems.push(match differs {
                            Differs::Size(now, was) => {
                                format!("it's {} × {} where built it's {} × {}", now.0, now.1, was.0, was.1)
                            }
                            Differs::Pixels(n, share) => format!("{n} pixels ({share:.2}%) differ from it built"),
                        });
                        if let Some(dir) = &state.asked.shots {
                            let _ = texture.save_to_png(dir.join(format!("{name}.changed.png")));
                        }
                    }
                }
                Err(e) => problems.push(format!("couldn't draw it: {e}")),
            }
            let problems: Vec<String> =
                problems.into_iter().map(|problem| format!("changed to from {from}: {problem}")).collect();
            if state.here.is_some() {
                for problem in &problems {
                    book.report(Shown::Story(c, to), problem);
                }
            }
            state.changed.set(state.changed.get() + 1);
            state.problems.borrow_mut().extend(problems);
            state.from.replace(Some(from));
            done(&state, &id);
            next(book, state);
        });
    });
}

/// How long story `s` of component `c` has to show before it's judged.
fn least(book: &Book, c: usize, s: usize) -> Duration {
    if book.components[c].stories[s].play.is_some() { PLAYED } else { Duration::ZERO }
}

/// Counts story `id` checked, and says what the check found of it.
fn done(state: &Checking, id: &str) {
    state.checked.set(state.checked.get() + 1);
    let problems = state.problems.take();
    let from = state.from.take();
    if !problems.is_empty() {
        state.failed.set(state.failed.get() + 1);
    }
    if state.here.is_some() {
        return;
    }
    match problems.is_empty() {
        true => match from {
            Some(from) => println!("ok    {id}, and changed to from {from}"),
            None => println!("ok    {id}"),
        },
        false => {
            println!("FAIL  {id}");
            for problem in problems {
                println!("        {problem}");
            }
        }
    }
}

/// What's wrong with how story `id` looks, `drawn`, as `asked` has it
/// saved and compared.
fn judge(drawn: &Result<gdk::Texture, String>, id: &str, asked: &Asked) -> Vec<String> {
    if asked.shots.is_none() && asked.compare.is_none() {
        return Vec::new();
    }
    let texture = match drawn {
        Ok(texture) => texture,
        Err(e) => return vec![format!("couldn't draw it: {e}")],
    };
    let name = id.replace('/', "--");
    let mut problems = Vec::new();
    if let Some(dir) = &asked.shots
        && let Err(e) = texture.save_to_png(dir.join(format!("{name}.png")))
    {
        problems.push(format!("couldn't save it: {e}"));
    }
    if let Some(dir) = &asked.compare {
        let before = dir.join(format!("{name}.png"));
        let diff = asked.shots.as_deref().map(|d| d.join(format!("{name}.diff.png")));
        match compare(texture, &before, diff) {
            Ok(None) => {}
            Ok(Some(differs)) => problems.push(differs),
            Err(e) => problems.push(e),
        }
    }
    problems
}

/// How `texture` differs from the PNG `before`, if it does, saving where
/// as `diff`.
fn compare(texture: &gdk::Texture, before: &Path, diff: Option<PathBuf>) -> Result<Option<String>, String> {
    let was = gdk::Texture::from_filename(before).map_err(|e| format!("couldn't read {}: {e}", before.display()))?;
    Ok(differ(texture, &was, diff).map(|differs| match differs {
        Differs::Size(now, was) => format!("it's {} × {}, where it was {} × {}", now.0, now.1, was.0, was.1),
        Differs::Pixels(n, share) => format!("{n} pixels ({share:.2}%) differ from {}", before.display()),
    }))
}

/// How one picture differs from another: in size, each as wide and tall,
/// or in how many pixels, and what share of them, in percent.
enum Differs {
    Size((i32, i32), (i32, i32)),
    Pixels(usize, f64),
}

/// How `texture` differs from `was`, if it does, saving where as `diff`.
fn differ(texture: &gdk::Texture, was: &gdk::Texture, diff: Option<PathBuf>) -> Option<Differs> {
    if (was.width(), was.height()) != (texture.width(), texture.height()) {
        return Some(Differs::Size((texture.width(), texture.height()), (was.width(), was.height())));
    }
    let (now, stride) = pixels(texture);
    let (then, then_stride) = pixels(was);
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let mut marked = vec![0u8; width * height * 4];
    let mut differing = 0usize;
    for y in 0..height {
        for x in 0..width {
            let a = &now[y * stride + x * 4..y * stride + x * 4 + 4];
            let b = &then[y * then_stride + x * 4..y * then_stride + x * 4 + 4];
            let out = &mut marked[(y * width + x) * 4..(y * width + x) * 4 + 4];
            if a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > TOLERANCE) {
                differing += 1;
                out.copy_from_slice(&[230, 30, 40, 255]);
            } else {
                // Faint, so that what differs stands out on it.
                out.copy_from_slice(&[a[0] / 4 + 190, a[1] / 4 + 190, a[2] / 4 + 190, 255]);
            }
        }
    }
    if differing == 0 {
        return None;
    }
    if let Some(diff) = diff {
        let bytes = glib::Bytes::from_owned(marked);
        let marked =
            gdk::MemoryTexture::new(width as i32, height as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, width * 4);
        let _ = marked.save_to_png(diff);
    }
    Some(Differs::Pixels(differing, differing as f64 * 100.0 / (width * height) as f64))
}

/// `texture`'s pixels as RGBA bytes, and how many bytes a row takes.
fn pixels(texture: &gdk::Texture) -> (Vec<u8>, usize) {
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    (bytes.to_vec(), stride)
}
