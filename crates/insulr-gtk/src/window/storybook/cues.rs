//! Stories of the marks for a pane's state (`crate::cue`), the tallies of
//! them on tabs and workspaces, and the bell that counts the queue; and the
//! canned states the other stories build theirs from.

use insulr_core::agents::AgentState;

use super::*;
use crate::cue::{Cue, Need, StateMark, Style, Summary, Tone};
use crate::settings::QueueCount;

pub(super) const STATES: &[&str] =
    &["Needs you", "Failed", "Done", "Working", "Progress", "Idle", "New output", "None"];
const KINDS: &[&str] = &["Permission", "Question", "Sign-in or password", "Not said"];
const TONES: &[&str] = &["Going", "Paused", "Failed", "No figure"];

/// The keys of `state_args`.
pub(super) const STATE: &[&str] = &["state", "kind", "waited", "percent", "tone"];
/// The keys of `count_args`.
pub(super) const COUNTS: &[&str] =
    &["blocked", "error", "done", "new", "working", "progress", "idle", "kind", "waited", "percent"];

/// The args for a pane's state: which, what it waits for, and how far its
/// progress is, each shown only in the state it's for.
pub(super) fn state_args(start: &'static [&'static str]) -> Vec<Arg> {
    vec![
        choice("state", "State", start).under("State"),
        choice("kind", "What it waits for", KINDS).when("state", &["Needs you"]),
        number("waited", "Waited, in minutes", (0.0, 120.0), 4.0).when("state", &["Needs you", "Failed", "Done"]),
        number("percent", "Progress, in percent", (0.0, 100.0), 60.0).when("state", &["Progress"]),
        choice("tone", "Progress goes", TONES).when("state", &["Progress"]),
    ]
}

/// The args for how many panes are in each state, starting at `start`.
pub(super) fn count_args(start: [f64; 7]) -> Vec<Arg> {
    let keys = [
        ("blocked", "Need you"),
        ("error", "Failed"),
        ("done", "Done"),
        ("new", "With new output"),
        ("working", "At work"),
        ("progress", "Reporting progress"),
        ("idle", "Idle agents"),
    ];
    let mut args: Vec<Arg> =
        keys.into_iter().zip(start).map(|((key, title), n)| number(key, title, (0.0, 9.0), n)).collect();
    args[0].group = "Panes";
    args.push(choice("kind", "What the first waits for", KINDS).when_more("blocked"));
    args.push(number("waited", "The first has waited, in minutes", (0.0, 120.0), 4.0).when_more("blocked"));
    args.push(number("percent", "Progress, in percent", (0.0, 100.0), 60.0).when_more("progress"));
    args
}

impl Arg {
    /// It shown only while the count `key` is more than 0.
    fn when_more(self, key: &'static str) -> Arg {
        self.when(key, &["1", "2", "3", "4", "5", "6", "7", "8", "9"])
    }
}

pub(super) fn need(args: &Args) -> Need {
    match args.get("kind") {
        "Question" => Need::Question,
        "Sign-in or password" => Need::Auth,
        "Not said" => Need::Other,
        _ => Need::Permission,
    }
}

fn progress(args: &Args) -> Cue {
    let fraction = Some(args.number("percent") / 100.0);
    match args.get("tone") {
        "Paused" => Cue::Progress(fraction, Tone::Paused),
        "Failed" => Cue::Progress(fraction, Tone::Failed),
        "No figure" => Cue::Progress(None, Tone::Going),
        _ => Cue::Progress(fraction, Tone::Going),
    }
}

/// The mark for state `state`, as the args say.
pub(super) fn cue_of(state: &str, args: &Args) -> Option<Cue> {
    match state {
        "Needs you" => Some(Cue::Blocked(need(args))),
        "Failed" => Some(Cue::Error),
        "Done" => Some(Cue::Done),
        "Working" => Some(Cue::Working),
        "Progress" => Some(progress(args)),
        "Idle" => Some(Cue::Idle),
        "New output" => Some(Cue::New),
        _ => None,
    }
}

/// Since when a pane waited, as the args say.
pub(super) fn since(args: &Args) -> u64 {
    crate::queue::now().saturating_sub((args.number("waited") * 60.0) as u64)
}

/// The panes in each state the count args say.
pub(super) fn summary_of(args: &Args) -> Summary {
    let mut summary = Summary::default();
    let since = since(args);
    let cues = [
        ("blocked", Cue::Blocked(need(args))),
        ("error", Cue::Error),
        ("done", Cue::Done),
        ("new", Cue::New),
        ("working", Cue::Working),
        ("progress", Cue::Progress(Some(args.number("percent") / 100.0), Tone::Going)),
        ("idle", Cue::Idle),
    ];
    for (key, cue) in cues {
        for i in 0..args.count(key) {
            summary.add(cue, Some(since + i as u64 * 30));
        }
    }
    summary
}

/// `counts` panes in each state, the first having waited four minutes.
pub(super) fn summary(counts: &[(Cue, usize)]) -> Summary {
    let mut summary = Summary::default();
    let since = crate::queue::now() - 4 * 60;
    for (cue, n) in counts {
        for i in 0..*n {
            summary.add(*cue, Some(since + i as u64 * 30));
        }
    }
    summary
}

/// What an agent in `state` said, waiting since `since`.
pub(super) fn agent(state: &str, waiting_for: Option<&str>, message: Option<&str>, since: u64) -> AgentState {
    data("Claude Code");
    AgentState {
        state: state.into(),
        waiting_for: waiting_for.map(String::from),
        app: Some("claude-code".into()),
        title: None,
        message: message.map(|said| data(said).to_string()),
        progress: None,
        since,
    }
}

/// The agent state of the pane state `state`, as the args say.
pub(super) fn agent_of(state: &str, args: &Args, message: &str) -> Option<AgentState> {
    let message = Some(message).filter(|m| !m.is_empty());
    let waiting_for = match need(args) {
        Need::Permission => Some("permission"),
        Need::Question => Some("question"),
        Need::Auth => Some("auth"),
        Need::Other => None,
    };
    match state {
        "Needs you" => Some(agent("blocked", waiting_for, message, since(args))),
        "Failed" => Some(agent("error", None, message, since(args))),
        "Done" => Some(agent("done", None, message, since(args))),
        "Working" => Some(agent("working", None, None, since(args))),
        "Idle" => Some(agent("idle", None, None, since(args))),
        _ => None,
    }
}

pub(super) fn components() -> Vec<Component> {
    vec![
        Component::new("Cues", "Mark", mark)
            .about(
                "The mark for a pane's state, the same wherever a pane, tab, or workspace shows one: a ring for an \
                 idle agent, a turning arc for one at work, an arc that fills for progress, an amber plate for what \
                 an agent waits for, a red cross for failed, and a tick for done. 16 px, or 12 in tight spots.",
            )
            .args(with(state_args(STATES), [switch("small", "12 px", false).under("Size")]))
            .frame(Frame::Centered)
            .docs(Docs::Grid)
            .story("Idle", &[("state", "Idle")])
            .story("Working", &[("state", "Working")])
            .story("Progress", &[("state", "Progress")])
            .story("Progress with no figure", &[("state", "Progress"), ("tone", "No figure")])
            .story("Progress paused", &[("state", "Progress"), ("tone", "Paused"), ("percent", "40")])
            .story("Progress failed", &[("state", "Progress"), ("tone", "Failed"), ("percent", "80")])
            .story("Permission", &[("state", "Needs you"), ("kind", "Permission")])
            .story("Question", &[("state", "Needs you"), ("kind", "Question")])
            .story("Sign-in or password", &[("state", "Needs you"), ("kind", "Sign-in or password")])
            .story("Needs you, not said why", &[("state", "Needs you"), ("kind", "Not said")])
            .story("Failed", &[("state", "Failed")])
            .story("Done", &[("state", "Done")])
            .story("New output, the bell's", &[("state", "New output")])
            .story("Small, needs you", &[("state", "Needs you"), ("small", "true")])
            .story_by("Every mark at both sizes", every_mark),
        Component::new("Cues", "Tally", tally)
            .about(
                "A tab's or workspace's marks for its panes' states, the most urgent first, with a count above \
                 one. Up to three states show; four or more show two and a +N pill, and hovering lists them all.",
            )
            .args(with(
                count_args([1.0, 0.0, 2.0, 1.0, 1.0, 0.0, 1.0]),
                [choice("style", "Drawn as", &["A row's", "The bell's"]).under("Style")],
            ))
            .backdrop(Backdrop::Sidebar)
            .story(
                "One state",
                &[
                    ("blocked", "0"),
                    ("done", "0"),
                    ("new", "0"),
                    ("working", "0"),
                    ("idle", "0"),
                    ("kind", "Question"),
                    ("blocked", "1"),
                ],
            )
            .story(
                "One state, three panes",
                &[("blocked", "0"), ("done", "3"), ("new", "0"), ("working", "0"), ("idle", "0")],
            )
            .story(
                "Two states",
                &[("blocked", "0"), ("error", "1"), ("done", "0"), ("new", "0"), ("working", "2"), ("idle", "0")],
            )
            .story("Three states", &[("blocked", "2"), ("done", "1"), ("new", "0"), ("working", "1"), ("idle", "0")])
            .story(
                "Four states, two and +N",
                &[("blocked", "1"), ("error", "1"), ("done", "1"), ("new", "0"), ("working", "2"), ("idle", "0")],
            )
            .story(
                "Progress, the least far",
                &[("blocked", "0"), ("done", "0"), ("new", "0"), ("working", "0"), ("idle", "0"), ("progress", "1")],
            )
            .story("As the bell has it", &[("style", "The bell's")]),
        Component::new("Header bar", "Bell", bell)
            .about(
                "The header bar's button to the queue of panes that want you, with the tally of their states \
                 beside it, or a count, or nothing, as the Beside the Bell preference says. With nothing to show \
                 it's the icon alone.",
            )
            .args(count_args([1.0, 0.0, 2.0, 1.0, 1.0, 0.0, 0.0]))
            .frame(Frame::Centered)
            .docs(Docs::Grid)
            .story("Nothing waits or works", &[("blocked", "0"), ("done", "0"), ("new", "0"), ("working", "0")])
            .story("One at work", &[("blocked", "0"), ("done", "0"), ("new", "0"), ("working", "1")])
            .story("Two states", &[("blocked", "1"), ("done", "2"), ("new", "0"), ("working", "0")])
            .story("Three states", &[("blocked", "1"), ("done", "0"), ("new", "1"), ("working", "2")])
            .story(
                "Four states",
                &[
                    ("blocked", "2"),
                    ("kind", "Question"),
                    ("error", "1"),
                    ("done", "0"),
                    ("new", "1"),
                    ("working", "3"),
                ],
            ),
    ]
}

/// `args` and then `more`.
pub(super) fn with(mut args: Vec<Arg>, more: impl IntoIterator<Item = Arg>) -> Vec<Arg> {
    args.extend(more);
    args
}

fn mark(args: &Args) -> gtk::Widget {
    let mark = if args.on("small") { StateMark::small() } else { StateMark::new() };
    updating(&mark, args, STATE, |mark, args| mark.set_cue(cue_of(args.get("state"), args)));
    mark.upcast()
}

/// Every state and kind a mark shows.
const CUES: [(Cue, &str); 13] = [
    (Cue::Idle, "idle"),
    (Cue::Working, "working"),
    (Cue::Progress(Some(0.6), Tone::Going), "progress 60%"),
    (Cue::Progress(None, Tone::Going), "progress, no figure"),
    (Cue::Progress(Some(0.4), Tone::Paused), "paused 40%"),
    (Cue::Progress(Some(0.8), Tone::Failed), "failed 80%"),
    (Cue::Blocked(Need::Permission), "permission"),
    (Cue::Blocked(Need::Question), "question"),
    (Cue::Blocked(Need::Auth), "sign-in, password"),
    (Cue::Blocked(Need::Other), "needs you"),
    (Cue::Error, "failed"),
    (Cue::Done, "done"),
    (Cue::New, "new output, the bell's"),
];

fn every_mark(_: &Args) -> gtk::Widget {
    let rows = column();
    for small in [false, true] {
        let line = gtk::Box::builder().spacing(14).build();
        for (cue, name) in CUES {
            let cell = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
            let mark = if small { StateMark::small() } else { StateMark::new() };
            mark.set_halign(gtk::Align::Center);
            mark.set_cue(Some(cue));
            cell.append(&mark);
            cell.append(&caption(name));
            line.append(&cell);
        }
        rows.append(&named(if small { "12 px" } else { "16 px" }, &line));
    }
    rows.upcast()
}

fn tally(args: &Args) -> gtk::Widget {
    let tally = crate::cue::new_tally();
    let both = gtk::Box::builder().spacing(24).build();
    both.append(&tally);
    let hover = gtk::Box::builder().css_classes(["osd", "toolbar"]).valign(gtk::Align::Start).build();
    both.append(&named("Hovering shows", &hover));
    updating(&both, args, &[COUNTS, &["style"]].concat(), move |_, args| {
        let style = if args.get("style") == "The bell's" { Style::Bell } else { Style::Row };
        crate::cue::show_tally(&tally, &summary_of(args), style);
        // A tooltip is built afresh each time it shows.
        if let Some(shown) = hover.first_child() {
            hover.remove(&shown);
        }
        hover.append(&crate::cue::tally_tooltip(&summary_of(args), crate::queue::now()));
    });
    both.upcast()
}

fn count_of(args: &Args) -> QueueCount {
    match args.get("bell") {
        "Count" => QueueCount::Count,
        "Hidden" => QueueCount::Hidden,
        _ => QueueCount::Marks,
    }
}

fn bell(args: &Args) -> gtk::Widget {
    let bell = queue::QueueButton::new();
    let bar = gtk::Box::builder().css_classes(["toolbar"]).build();
    bar.append(&bell.button);
    // It's kept as long as it's shown, by what changes it.
    updating(&bar, args, &[COUNTS, &["bell"]].concat(), move |_, args| bell.show(&summary_of(args), count_of(args)));
    bar.upcast()
}
