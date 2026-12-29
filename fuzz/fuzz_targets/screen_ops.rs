#![no_main]

//! insulrd's screen driven by steps that build what a program writes out
//! of the sequences insulrd reads itself (OSC 7, 8, 9, 52, 99, 133, 666,
//! 777 and 7501, the queries it answers, the resets it follows), raw bytes
//! and text, mixed with resizes, reads, windows attaching and lines being
//! followed.

use arbitrary::Arbitrary;
use insulr_core::agents;
use insulr_core::terminals::Size;
use insulr_fuzz::Twins;
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct Run {
    size: Dims,
    history: u16,
    steps: Vec<Step>,
}

/// A size: one a window might have, or one past any in a direction, kept
/// narrow the other way, so that the screen it's cut to stays small enough
/// to check quickly. One past any both ways is insulrd's unit tests'.
#[derive(Arbitrary, Debug, Clone, Copy)]
enum Dims {
    Small(u8, u8),
    Wide(u8, u16),
    Tall(u16, u8),
}

impl Dims {
    fn size(self) -> Size {
        let (rows, cols) = match self {
            Dims::Small(rows, cols) => (u16::from(rows % 64), u16::from(cols)),
            Dims::Wide(rows, cols) => (u16::from(rows % 4), cols),
            Dims::Tall(rows, cols) => (rows, u16::from(cols % 4)),
        };
        Size { rows, cols, ..Size::default() }
    }
}

#[derive(Arbitrary, Debug)]
enum Step {
    /// The program writes these, which the second screen gets split at
    /// `at`.
    Write {
        parts: Vec<Part>,
        at: u16,
    },
    Resize(Dims),
    Read(u16),
    Attach,
    Follow,
    End(i32),
    /// A window's terminal sends these.
    Typed(Vec<Typed>),
}

#[derive(Arbitrary, Debug)]
enum Part {
    Bytes(Vec<u8>),
    Text(String),
    /// Lines enough to scroll.
    Lines {
        count: u8,
        width: u8,
    },
    Osc {
        osc: Osc,
        params: Vec<Param>,
        bel: bool,
    },
    Csi {
        private: Option<Private>,
        params: Vec<u16>,
        intermediate: Option<Intermediate>,
        end: u8,
    },
    Esc(u8, Option<u8>),
    /// A DCS, APC, PM or SOS string.
    Dcs {
        kind: u8,
        body: Vec<u8>,
        bel: bool,
    },
    Control(u8),
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum Osc {
    Title(u8),
    Directory,
    Hyperlink,
    Notify,
    Color(bool),
    Copy,
    Kitty,
    ResetColor(bool),
    Mark,
    Termprops,
    Urxvt,
    Agent,
    Number(u16),
}

impl Osc {
    fn number(self) -> String {
        match self {
            Osc::Title(n) => (n % 3).to_string(),
            Osc::Directory => "7".into(),
            Osc::Hyperlink => "8".into(),
            Osc::Notify => "9".into(),
            Osc::Color(background) => if background { "11" } else { "10" }.into(),
            Osc::Copy => "52".into(),
            Osc::Kitty => "99".into(),
            Osc::ResetColor(background) => if background { "111" } else { "110" }.into(),
            Osc::Mark => "133".into(),
            Osc::Termprops => "666".into(),
            Osc::Urxvt => "777".into(),
            Osc::Agent => "7501".into(),
            Osc::Number(n) => n.to_string(),
        }
    }
}

/// What insulrd looks for between an OSC's semicolons.
const WORDS: &[&str] = &[
    "",
    "?",
    "4",
    "0",
    "1",
    "2",
    "3",
    "100",
    "notify",
    "A",
    "B",
    "C",
    "D",
    "D;0",
    "cmdline=",
    "cmdline_url=",
    "vte.shell.precmd!",
    "vte.shell.preexec!",
    "vte.shell.postexec=",
    "vte.progress.hint",
    "vte.progress.hint=",
    "vte.progress.hint=0",
    "vte.progress.value",
    "vte.progress.value=",
    "file://host/home/user",
    "i=1:d=0",
    "i=1:p=body",
    "p=title",
    "p=body",
    "p=icon",
    "p=?",
    "p=close",
    "d=0",
    "e=1",
    "c",
    "p",
    "s",
    "rgb:ffff/0000/0000",
    "id=1",
    "https://example.com",
    "state=working",
    "state=blocked:kind=permission",
    "state=done",
    "state=clear",
];

/// The keys of an agent's report, as OSC 7501 has them.
const REPORT_KEYS: &[&str] = &["state", "kind", "app", "id", "progress", "title", "msg", "", "x"];

#[derive(Arbitrary, Debug)]
enum Param {
    Word(u8),
    Number(u32),
    Bytes(Vec<u8>),
    Base64(Vec<u8>),
    /// A word and what follows it in the same param.
    Joined(u8, Vec<u8>),
    /// `key=value` pairs between colons, as OSC 7501 and 99 have them.
    Pairs(Vec<(u8, Value)>),
}

#[derive(Arbitrary, Debug)]
enum Value {
    Word(u8),
    Bytes(Vec<u8>),
    Base64(String),
    Number(u16),
}

impl Param {
    fn bytes(&self) -> Vec<u8> {
        let word = |n: &u8| WORDS[usize::from(*n) % WORDS.len()].as_bytes().to_vec();
        match self {
            Param::Word(n) => word(n),
            Param::Number(n) => n.to_string().into_bytes(),
            Param::Bytes(bytes) => bytes.clone(),
            Param::Base64(bytes) => agents::encode(bytes).into_bytes(),
            Param::Joined(n, bytes) => [word(n), bytes.clone()].concat(),
            Param::Pairs(pairs) => {
                let pairs: Vec<Vec<u8>> = pairs
                    .iter()
                    .map(|(key, value)| {
                        let key = REPORT_KEYS[usize::from(*key) % REPORT_KEYS.len()];
                        let value = match value {
                            Value::Word(n) => word(n),
                            Value::Bytes(bytes) => bytes.clone(),
                            Value::Base64(text) => agents::encode(text.as_bytes()).into_bytes(),
                            Value::Number(n) => n.to_string().into_bytes(),
                        };
                        [key.as_bytes(), b"=", &value].concat()
                    })
                    .collect();
                pairs.join(&b':')
            }
        }
    }
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum Private {
    Question,
    Greater,
    Less,
    Equals,
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum Intermediate {
    Dollar,
    Space,
    Bang,
    Quote,
}

/// The ends of CSI sequences worth trying most.
const CSI_ENDS: &[u8] = b"nchlqupJKHGABCDEFmrstSTLMP@XdfgiIZ`abeR";

impl Part {
    fn bytes(&self, out: &mut Vec<u8>) {
        match self {
            Part::Bytes(bytes) => out.extend_from_slice(bytes),
            Part::Text(text) => out.extend_from_slice(text.as_bytes()),
            Part::Lines { count, width } => {
                for i in 0..*count {
                    out.extend_from_slice(format!("{i:0>width$}\r\n", width = usize::from(*width % 64)).as_bytes());
                }
            }
            Part::Osc { osc, params, bel } => {
                out.extend_from_slice(b"\x1b]");
                out.extend_from_slice(osc.number().as_bytes());
                for param in params {
                    out.push(b';');
                    out.extend(param.bytes());
                }
                out.extend_from_slice(if *bel { b"\x07" } else { b"\x1b\\" });
            }
            Part::Csi { private, params, intermediate, end } => {
                out.extend_from_slice(b"\x1b[");
                match private {
                    Some(Private::Question) => out.push(b'?'),
                    Some(Private::Greater) => out.push(b'>'),
                    Some(Private::Less) => out.push(b'<'),
                    Some(Private::Equals) => out.push(b'='),
                    None => {}
                }
                let params: Vec<String> = params.iter().map(u16::to_string).collect();
                out.extend_from_slice(params.join(";").as_bytes());
                match intermediate {
                    Some(Intermediate::Dollar) => out.push(b'$'),
                    Some(Intermediate::Space) => out.push(b' '),
                    Some(Intermediate::Bang) => out.push(b'!'),
                    Some(Intermediate::Quote) => out.push(b'"'),
                    None => {}
                }
                out.push(match end {
                    0x40..=0x7e => *end,
                    _ => CSI_ENDS[usize::from(*end) % CSI_ENDS.len()],
                });
            }
            Part::Esc(first, second) => {
                out.push(0x1b);
                out.push(*first);
                out.extend(second);
            }
            Part::Dcs { kind, body, bel } => {
                out.push(0x1b);
                out.push(b"P_^X"[usize::from(*kind) % 4]);
                out.extend_from_slice(body);
                out.extend_from_slice(if *bel { b"\x07" } else { b"\x1b\\" });
            }
            Part::Control(byte) => out.push(*byte % 0x20),
        }
    }
}

#[derive(Arbitrary, Debug)]
enum Typed {
    Bytes(Vec<u8>),
    /// A terminal's answer to OSC 10 or 11.
    Color {
        background: bool,
        color: Vec<u8>,
        bel: bool,
    },
    /// A terminal's answer to a CSI query.
    Answer {
        params: Vec<u16>,
        end: u8,
    },
}

impl Typed {
    fn bytes(&self, out: &mut Vec<u8>) {
        match self {
            Typed::Bytes(bytes) => out.extend_from_slice(bytes),
            Typed::Color { background, color, bel } => {
                out.extend_from_slice(if *background { b"\x1b]11;" } else { b"\x1b]10;" });
                out.extend_from_slice(color);
                out.extend_from_slice(if *bel { b"\x07" } else { b"\x1b\\" });
            }
            Typed::Answer { params, end } => {
                let params: Vec<String> = params.iter().map(u16::to_string).collect();
                out.extend_from_slice(format!("\x1b[{}", params.join(";")).as_bytes());
                out.push(b"RcnytuO~"[usize::from(*end) % 8]);
            }
        }
    }
}

fuzz_target!(|run: Run| {
    let mut twins = Twins::new(run.size.size(), usize::from(run.history));
    for step in run.steps {
        match step {
            Step::Write { parts, at } => {
                let mut bytes = Vec::new();
                for part in &parts {
                    part.bytes(&mut bytes);
                }
                twins.feed(&bytes, usize::from(at));
            }
            Step::Resize(dims) => twins.resize(dims.size()),
            Step::Read(history) => twins.read(usize::from(history)),
            Step::Attach => twins.attach(),
            Step::Follow => twins.follow(),
            Step::End(status) => twins.end(status),
            Step::Typed(typed) => {
                let mut bytes = Vec::new();
                for typed in &typed {
                    typed.bytes(&mut bytes);
                }
                // As it may come in parts.
                let half = bytes.len() / 2;
                twins.typed(&bytes[..half]);
                twins.typed(&bytes[half..]);
            }
        }
    }
    twins.attach();
});
