//! Keys pressed in a terminal, as `insulr terminal send --key` names them,
//! and what a terminal sends its program for each: the legacy encoding
//! xterm's descendants share, with arrows as SS3 in the application cursor
//! mode a program set, or the Kitty keyboard protocol once a program has
//! asked for it, as its flags say. insulrd encodes them in the modes the
//! program has set when they're pressed. Synchronize Input goes the other
//! way with [`plain`]: what a terminal sent one program by the protocol goes
//! to others that didn't ask for it.
//!
//! A key is written as a key's name after any modifiers: `ctrl+left`, as
//! the Shortcuts page searches, `<Control>Left`, as gui.toml has it, or
//! `C-Left`, as tmux does.

/// The modifiers, as the Kitty keyboard protocol numbers them.
pub const SHIFT: u16 = 1;
pub const ALT: u16 = 2;
pub const CTRL: u16 = 4;
pub const SUPER: u16 = 8;
pub const HYPER: u16 = 16;
pub const META: u16 = 32;

/// A key and the modifiers held with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: Code,
    /// The modifiers, as the Kitty keyboard protocol numbers them.
    pub mods: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// A key that types a character, as it types it without Shift.
    Char(char),
    Enter,
    Escape,
    Tab,
    Backspace,
    Insert,
    Delete,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    /// F1 to F12.
    F(u8),
}

/// The modes a program sets that change what keys send.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modes {
    /// The application cursor mode (DECCKM): arrows, Home and End without
    /// modifiers send SS3 rather than CSI.
    pub cursor: bool,
    /// The Kitty keyboard protocol's flags the program pushed, 0 for none.
    pub kitty: u16,
}

/// What `parse` takes, for its refusals.
pub const KEYS: &str = "Enter, Escape, Tab, Backspace, Space, Up, Down, Left, Right, Home, End, PageUp, \
     PageDown, Insert, Delete, F1 to F12, or one character, after any of Ctrl, Alt, Shift, and Super, written \
     ctrl+left, <Control>Left, or C-Left";

/// The key `written` names, in capitals or not.
pub fn parse(written: &str) -> Result<Key, String> {
    let unknown = || format!("there's no key {written:?}; keys are {KEYS}");
    let (mods, name) = split(written).ok_or_else(unknown)?;
    let mut key = named(name).ok_or_else(unknown)?;
    // After modifiers a letter is the key, in capitals or not, as GTK
    // takes `<Control>A`: Shift is written out.
    if mods != 0 && name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() {
        key.mods &= !SHIFT;
    }
    key.mods |= mods;
    Ok(key)
}

/// The modifiers `written` gives and the key's name after them.
fn split(written: &str) -> Option<(u16, &str)> {
    // As gui.toml has it: <Control><Shift>Left.
    if written.starts_with('<')
        && let Some(end) = written.rfind('>')
    {
        let mut mods = 0;
        for name in written[..end].split(['<', '>']).filter(|m| !m.is_empty()) {
            mods |= modifier(name)?;
        }
        return Some((mods, &written[end + 1..]));
    }
    // As tmux has it: C-M-x. A dash alone, or last, is the key.
    let mut mods = 0;
    let mut rest = written;
    while rest.len() > 2 && rest.as_bytes()[1] == b'-' {
        mods |= match rest.as_bytes()[0].to_ascii_lowercase() {
            b'c' => CTRL,
            b'm' => ALT,
            b's' => SHIFT,
            _ => break,
        };
        rest = &rest[2..];
    }
    if mods != 0 {
        return Some((mods, rest));
    }
    // As the Shortcuts page searches: ctrl+shift+left. A plus alone, or
    // last, is the key.
    let (held, name) = match written.strip_suffix("++") {
        Some(held) => (held, "+"),
        None => match written.rsplit_once('+') {
            Some((held, name)) if !held.is_empty() && !name.is_empty() => (held, name),
            _ => ("", written),
        },
    };
    for name in held.split('+').filter(|m| !m.is_empty()) {
        mods |= modifier(name)?;
    }
    Some((mods, name))
}

fn modifier(name: &str) -> Option<u16> {
    Some(match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "primary" => CTRL,
        "alt" | "mod1" => ALT,
        "shift" => SHIFT,
        "super" => SUPER,
        "hyper" => HYPER,
        "meta" => META,
        _ => return None,
    })
}

/// The key a name stands for, with Shift when it's in the name, as in
/// `BackTab` or `A`.
fn named(name: &str) -> Option<Key> {
    let key = |code| Some(Key { code, mods: 0 });
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return match c {
            '\r' | '\n' => key(Code::Enter),
            '\t' => key(Code::Tab),
            '\x1b' => key(Code::Escape),
            '\x7f' | '\x08' => key(Code::Backspace),
            c if c.is_control() => None,
            // A capital letter alone is one typed with Shift.
            'A'..='Z' => Some(Key { code: Code::Char(c.to_ascii_lowercase()), mods: SHIFT }),
            c => key(Code::Char(c)),
        };
    }
    let lower = name.to_ascii_lowercase();
    let code = match lower.as_str() {
        "enter" | "return" | "kp_enter" => Code::Enter,
        "escape" | "esc" => Code::Escape,
        "tab" => Code::Tab,
        "backtab" | "iso_left_tab" => return Some(Key { code: Code::Tab, mods: SHIFT }),
        "backspace" | "bs" => Code::Backspace,
        "space" => Code::Char(' '),
        "insert" | "ins" => Code::Insert,
        "delete" | "del" => Code::Delete,
        "left" => Code::Left,
        "right" => Code::Right,
        "up" => Code::Up,
        "down" => Code::Down,
        "pageup" | "page_up" | "pgup" | "prior" => Code::PageUp,
        "pagedown" | "page_down" | "pgdn" | "next" => Code::PageDown,
        "home" => Code::Home,
        "end" => Code::End,
        other => match other.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            Some(n @ 1..=12) => Code::F(n),
            _ => Code::Char(punctuation(other)?),
        },
    };
    key(code)
}

/// The character GTK's name for a key that types it stands for, as gui.toml
/// writes `<Control>semicolon`.
fn punctuation(name: &str) -> Option<char> {
    Some(match name {
        "grave" => '`',
        "asciitilde" => '~',
        "exclam" => '!',
        "at" => '@',
        "numbersign" => '#',
        "dollar" => '$',
        "percent" => '%',
        "asciicircum" => '^',
        "ampersand" => '&',
        "asterisk" => '*',
        "parenleft" => '(',
        "parenright" => ')',
        "minus" => '-',
        "underscore" => '_',
        "equal" => '=',
        "plus" => '+',
        "bracketleft" => '[',
        "braceleft" => '{',
        "bracketright" => ']',
        "braceright" => '}',
        "backslash" => '\\',
        "bar" => '|',
        "semicolon" => ';',
        "colon" => ':',
        "apostrophe" => '\'',
        "quotedbl" => '"',
        "comma" => ',',
        "less" => '<',
        "period" => '.',
        "greater" => '>',
        "slash" => '/',
        "question" => '?',
        _ => return None,
    })
}

/// The Kitty keyboard protocol's flags, as a program pushes them.
#[derive(Clone, Copy)]
struct Flags {
    disambiguate: bool,
    events: bool,
    alternates: bool,
    all: bool,
    text: bool,
}

impl Flags {
    fn of(flags: u16) -> Flags {
        Flags {
            disambiguate: flags & 1 != 0,
            events: flags & 2 != 0,
            alternates: flags & 4 != 0,
            all: flags & 8 != 0,
            text: flags & 16 != 0,
        }
    }

    /// None of those that change what a key sends is set.
    fn legacy(self) -> bool {
        !self.disambiguate && !self.events && !self.all
    }
}

/// What a terminal sends for `key` pressed in `modes`, as Kitty sends it.
pub fn encode(key: Key, modes: Modes) -> Vec<u8> {
    let flags = Flags::of(modes.kitty);
    match key.code {
        Code::Char(c) => encode_char(c, key.mods, flags),
        code => encode_named(code, key.mods, modes.cursor, flags),
    }
}

/// What `keys` send pressed one after another in `modes`.
pub fn encode_all(keys: &[Key], modes: Modes) -> Vec<u8> {
    keys.iter().flat_map(|key| encode(*key, modes)).collect()
}

fn encode_char(c: char, mods: u16, flags: Flags) -> Vec<u8> {
    let shift = mods & SHIFT != 0;
    let shifted = shifted(c);
    // A key types text with Shift at most.
    let text = (mods & !(SHIFT) == 0).then(|| if shift { shifted.unwrap_or(c) } else { c });
    if !flags.all
        && let Some(text) = text
    {
        return text.to_string().into_bytes();
    }
    let alternate = shifted.filter(|_| flags.alternates && shift);
    let text = text.filter(|_| flags.text);
    if alternate.is_none()
        && text.is_none()
        && mods != 0
        && !flags.disambiguate
        && !flags.all
        && let Some(bytes) = legacy_char(c, shifted, mods)
    {
        return bytes;
    }
    csi(u32::from(c), alternate, mods, text, 'u')
}

/// What the legacy encoding sends for character key `c` with `mods`, when
/// it has a way to: Alt as ESC first, Ctrl as the control character.
fn legacy_char(c: char, shifted: Option<char>, mods: u16) -> Option<Vec<u8>> {
    if !(legacy_ascii(c) || shifted.is_some_and(legacy_ascii)) {
        return None;
    }
    let (mut key, mut left) = (c, mods);
    if mods & SHIFT != 0
        && let Some(shifted) = shifted.filter(|s| *s != c)
        && (mods & CTRL == 0 || !c.is_ascii_lowercase())
    {
        key = shifted;
        left &= !(SHIFT);
    }
    let (ctrl, alt) = (CTRL, ALT);
    let bytes = |escaped: bool, c: char| {
        let mut out = if escaped { vec![0x1b] } else { Vec::new() };
        out.extend(c.to_string().bytes());
        Some(out)
    };
    match left {
        _ if left == alt => bytes(true, key),
        _ if left == ctrl => bytes(false, controlled(key)),
        _ if left == ctrl | alt => bytes(true, controlled(key)),
        _ if key == ' ' && left == ctrl | SHIFT => bytes(false, controlled(key)),
        _ if key == ' ' && left == alt | SHIFT => bytes(true, key),
        _ => None,
    }
}

/// The keys the legacy encoding has a way to send with modifiers.
fn legacy_ascii(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || "!@#$%^&*()`~-_=+[{]}\\|;:'\",<.>/? ".contains(c)
}

/// The character Ctrl and `c` send.
fn controlled(c: char) -> char {
    match c {
        ' ' | '2' | '@' => '\0',
        '3' | '[' => '\x1b',
        '4' | '\\' => '\x1c',
        '5' | ']' => '\x1d',
        '6' | '^' | '~' => '\x1e',
        '7' | '/' | '_' => '\x1f',
        '8' | '?' => '\x7f',
        'a'..='z' => char::from(c as u8 - b'a' + 1),
        other => other,
    }
}

/// What `c` types with Shift on a US keyboard.
fn shifted(c: char) -> Option<char> {
    let pairs = "`~1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?";
    if c.is_ascii_lowercase() {
        return Some(c.to_ascii_uppercase());
    }
    let mut chars = pairs.chars();
    while let (Some(plain), Some(with_shift)) = (chars.next(), chars.next()) {
        if plain == c {
            return Some(with_shift);
        }
    }
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) if u != c => Some(u),
        _ => None,
    }
}

fn encode_named(code: Code, mods: u16, cursor: bool, flags: Flags) -> Vec<u8> {
    let simple = |s: &str| s.as_bytes().to_vec();
    if cursor && flags.legacy() && mods == 0 {
        match code {
            Code::Up => return simple("\x1bOA"),
            Code::Down => return simple("\x1bOB"),
            Code::Right => return simple("\x1bOC"),
            Code::Left => return simple("\x1bOD"),
            Code::End => return simple("\x1bOF"),
            Code::Home => return simple("\x1bOH"),
            _ => {}
        }
    }
    if mods == 0 {
        if !flags.disambiguate && !flags.all && code == Code::Escape {
            return simple("\x1b");
        }
        if flags.legacy() {
            match code {
                Code::F(1) => return simple("\x1bOP"),
                Code::F(2) => return simple("\x1bOQ"),
                Code::F(3) => return simple("\x1bOR"),
                Code::F(4) => return simple("\x1bOS"),
                _ => {}
            }
        }
        // Even with the protocol, so that a shell stays usable after a
        // program that set it ends without unsetting it.
        if !flags.all {
            match code {
                Code::Enter => return simple("\r"),
                Code::Backspace => return simple("\x7f"),
                Code::Tab => return simple("\t"),
                _ => {}
            }
        }
    } else if flags.legacy()
        && let Some(bytes) = legacy_named(code, mods)
    {
        return bytes;
    }
    let (number, last) = match code {
        Code::Escape => (27, 'u'),
        Code::Enter => (13, 'u'),
        Code::Tab => (9, 'u'),
        Code::Backspace => (127, 'u'),
        Code::Insert => (2, '~'),
        Code::Delete => (3, '~'),
        Code::Left => (1, 'D'),
        Code::Right => (1, 'C'),
        Code::Up => (1, 'A'),
        Code::Down => (1, 'B'),
        Code::PageUp => (5, '~'),
        Code::PageDown => (6, '~'),
        Code::Home => (1, 'H'),
        Code::End => (1, 'F'),
        Code::F(1) => (1, 'P'),
        Code::F(2) => (1, 'Q'),
        Code::F(3) => (13, '~'),
        Code::F(4) => (1, 'S'),
        Code::F(5) => (15, '~'),
        Code::F(6) => (17, '~'),
        Code::F(7) => (18, '~'),
        Code::F(8) => (19, '~'),
        Code::F(9) => (20, '~'),
        Code::F(10) => (21, '~'),
        Code::F(11) => (23, '~'),
        Code::F(12) => (24, '~'),
        Code::F(_) | Code::Char(_) => return Vec::new(),
    };
    csi(number, None, mods, None, last)
}

/// What the legacy encoding sends for Enter, Escape, Backspace and Tab with
/// modifiers: Alt as ESC first, and the rest left out but for Ctrl with
/// Backspace and Shift with Tab.
fn legacy_named(code: Code, mods: u16) -> Option<Vec<u8>> {
    let alt = mods & ALT != 0;
    let mut out = if alt { vec![0x1b] } else { Vec::new() };
    match code {
        Code::Enter => out.push(b'\r'),
        Code::Escape => out.push(0x1b),
        Code::Backspace => out.push(if mods & CTRL != 0 { 0x08 } else { 0x7f }),
        Code::Tab if mods & SHIFT != 0 => out.extend(b"\x1b[Z"),
        Code::Tab => out.push(b'\t'),
        _ => return None,
    }
    Some(out)
}

/// The bits of the protocol's modifiers for Caps Lock and Num Lock, which
/// no [`Key`] has.
const CAPS_LOCK: u16 = 64;
const NUM_LOCK: u16 = 128;
/// The event the protocol numbers a key let go.
const RELEASE: u32 = 3;

/// What the legacy encoding sends for a key that a terminal sent as `sent`,
/// in the Kitty keyboard protocol or as xterm's modifyOtherKeys has it:
/// nothing for a key let go, a modifier alone, and what the legacy encoding
/// has no way to send. `None` when `sent` is neither.
pub fn plain(sent: &[u8]) -> Option<Vec<u8>> {
    let (last, params) = sent.strip_prefix(b"\x1b[")?.split_last()?;
    // Each parameter has parts of its own, and any of them may be left out.
    let mut numbers: Vec<Vec<Option<u32>>> = Vec::new();
    for param in std::str::from_utf8(params).ok()?.split(';') {
        let parts = param.split(':').map(|part| if part.is_empty() { Ok(None) } else { part.parse().map(Some) });
        numbers.push(parts.collect::<Result<_, _>>().ok()?);
    }
    let number = |param: usize, part: usize| numbers.get(param).and_then(|parts| *parts.get(part)?);
    if number(1, 1) == Some(RELEASE) {
        return Some(Vec::new());
    }
    let held = u16::try_from(number(1, 0).unwrap_or(1).saturating_sub(1)).ok()?;
    let mods = held & !(CAPS_LOCK | NUM_LOCK);
    // It types something with Shift at most, and may say what.
    let types = mods & !SHIFT == 0;
    if *last == b'u' && types {
        let text = numbers.get(2).into_iter().flatten().filter_map(|c| char::from_u32((*c)?));
        let text: String = text.filter(|c| !c.is_control()).collect();
        if !text.is_empty() {
            return Some(text.into_bytes());
        }
    }
    let first = number(0, 0).unwrap_or(1);
    let code = match (last, first) {
        (b'~', 27) if numbers.len() == 3 => typing(number(2, 0)?),
        (b'u', _) => typing(first),
        _ => Some(functional(first, *last)?),
    };
    let alternate = |part| number(0, part).filter(|_| *last == b'u').and_then(char::from_u32);
    Some(match code {
        Some(Code::Char(c)) => {
            let capitals = types && held & CAPS_LOCK != 0 && c.is_alphabetic();
            plain_char(c, alternate(1), alternate(2), if capitals { mods ^ SHIFT } else { mods })
        }
        Some(code) => encode(Key { code, mods }, Modes::default()),
        None => Vec::new(),
    })
}

/// What the legacy encoding sends for character key `c` with `mods`, which
/// types `with_shift` with Shift and is where a US keyboard has `there`, as
/// far as the terminal said.
fn plain_char(c: char, with_shift: Option<char>, there: Option<char>, mods: u16) -> Vec<u8> {
    let with_shift = with_shift.or_else(|| shifted(c));
    let typed = if mods & SHIFT != 0 { with_shift.unwrap_or(c) } else { c };
    if mods & !SHIFT == 0 {
        return typed.to_string().into_bytes();
    }
    if mods & !(SHIFT | ALT | CTRL) != 0 {
        return Vec::new();
    }
    if mods & CTRL == 0 {
        return format!("\x1b{typed}").into_bytes();
    }
    // In another alphabet, Ctrl goes with the letter of a US keyboard. What
    // it has nothing for with Shift too is as without.
    let letter = if legacy_ascii(c) { Some(c) } else { there.filter(char::is_ascii_lowercase) };
    legacy_char(c, with_shift, mods).or_else(|| legacy_char(letter?, None, mods & !SHIFT)).unwrap_or_default()
}

/// The key the protocol and modifyOtherKeys number `code`, as they do those
/// that type something. `None` for one the legacy encoding has nothing for:
/// a modifier, a media key, F13 and on.
fn typing(code: u32) -> Option<Code> {
    Some(match code {
        9 => Code::Tab,
        // The keypad's, with Num Lock on and off.
        13 | 57414 => Code::Enter,
        27 => Code::Escape,
        8 | 127 => Code::Backspace,
        57399..=57408 => Code::Char(char::from_digit(code - 57399, 10)?),
        57409 => Code::Char('.'),
        57410 => Code::Char('/'),
        57411 => Code::Char('*'),
        57412 => Code::Char('-'),
        57413 => Code::Char('+'),
        57415 => Code::Char('='),
        57416 => Code::Char(','),
        57417 => Code::Left,
        57418 => Code::Right,
        57419 => Code::Up,
        57420 => Code::Down,
        57421 => Code::PageUp,
        57422 => Code::PageDown,
        57423 => Code::Home,
        57424 => Code::End,
        57425 => Code::Insert,
        57426 => Code::Delete,
        57344..=63743 => return None,
        _ => Code::Char(char::from_u32(code).filter(|c| !c.is_control())?),
    })
}

/// The key that `CSI number last` is, as [`encode_named`] writes it.
fn functional(number: u32, last: u8) -> Option<Code> {
    Some(match (last, number) {
        (b'A', 1) => Code::Up,
        (b'B', 1) => Code::Down,
        (b'C', 1) => Code::Right,
        (b'D', 1) => Code::Left,
        (b'F', 1) => Code::End,
        (b'H', 1) => Code::Home,
        (b'P', 1) => Code::F(1),
        (b'Q', 1) => Code::F(2),
        (b'S', 1) => Code::F(4),
        (b'~', 2) => Code::Insert,
        (b'~', 3) => Code::Delete,
        (b'~', 5) => Code::PageUp,
        (b'~', 6) => Code::PageDown,
        (b'~', 13) => Code::F(3),
        (b'~', 15) => Code::F(5),
        (b'~', 17..=21) => Code::F(number as u8 - 11),
        (b'~', 23 | 24) => Code::F(number as u8 - 12),
        _ => return None,
    })
}

/// `CSI number : alternate ; modifiers ; text <last>`, leaving out what
/// isn't there, and the number too when it's 1 with nothing after it.
fn csi(number: u32, alternate: Option<char>, mods: u16, text: Option<char>, last: char) -> Vec<u8> {
    let mut out = String::from("\x1b[");
    if number != 1 || alternate.is_some() || mods != 0 || text.is_some() {
        out.push_str(&number.to_string());
    }
    if let Some(alternate) = alternate {
        out.push_str(&format!(":{}", u32::from(alternate)));
    }
    if mods != 0 || text.is_some() {
        out.push(';');
        if mods != 0 {
            out.push_str(&(mods + 1).to_string());
        }
    }
    if let Some(text) = text {
        out.push_str(&format!(";{}", u32::from(text)));
    }
    out.push(last);
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(written: &[&str], modes: Modes) -> String {
        let keys: Vec<Key> = written.iter().map(|w| parse(w).unwrap()).collect();
        String::from_utf8(encode_all(&keys, modes)).unwrap()
    }

    fn legacy(written: &[&str]) -> String {
        sent(written, Modes::default())
    }

    fn kitty(flags: u16, written: &[&str]) -> String {
        sent(written, Modes { cursor: false, kitty: flags })
    }

    #[test]
    fn keys_are_written_three_ways() {
        let ctrl_left = Key { code: Code::Left, mods: CTRL };
        for written in ["ctrl+left", "Ctrl+Left", "<Control>Left", "<ctrl>left", "C-Left", "c-left", "control+LEFT"] {
            assert_eq!(parse(written), Ok(ctrl_left), "{written}");
        }
        let held = Key { code: Code::Char('x'), mods: (CTRL | ALT | SHIFT) };
        for written in ["ctrl+alt+shift+x", "<Control><Alt><Shift>x", "C-M-S-x", "<Primary><Alt><Shift>X"] {
            assert_eq!(parse(written), Ok(held), "{written}");
        }
        assert_eq!(parse("ctrl++"), Ok(Key { code: Code::Char('+'), mods: CTRL }));
        assert_eq!(parse("+"), Ok(Key { code: Code::Char('+'), mods: 0 }));
        assert_eq!(parse("-"), Ok(Key { code: Code::Char('-'), mods: 0 }));
        assert_eq!(parse("M--"), Ok(Key { code: Code::Char('-'), mods: ALT }));
        assert_eq!(parse("<Control>semicolon"), Ok(Key { code: Code::Char(';'), mods: CTRL }));
        assert_eq!(parse("super+Return"), Ok(Key { code: Code::Enter, mods: SUPER }));
        assert_eq!(parse("A"), Ok(Key { code: Code::Char('a'), mods: SHIFT }));
        assert_eq!(parse("BackTab"), parse("shift+tab"));
        assert_eq!(parse("S-Tab"), parse("shift+tab"));
        assert_eq!(parse("Page_Up"), parse("PgUp"));
        for bad in ["Hyper", "C-", "ab", "ctrl+", "F13", "<Control>", "fn+x", "\x01"] {
            let refused = parse(bad).unwrap_err();
            assert!(refused.contains("keys are Enter"), "{bad}: {refused}");
        }
    }

    #[test]
    fn the_legacy_encoding_is_xterms() {
        assert_eq!(legacy(&["Enter"]), "\r");
        assert_eq!(legacy(&["C-c", "esc", "Up", "q"]), "\x03\x1b\x1b[Aq");
        assert_eq!(legacy(&["M-x", "Ctrl+D", "F5"]), "\x1bx\x04\x1b[15~");
        assert_eq!(legacy(&["F1", "Home", "End", "PgUp", "Delete"]), "\x1bOP\x1b[H\x1b[F\x1b[5~\x1b[3~");
        assert_eq!(legacy(&["ctrl+left", "shift+up", "alt+right"]), "\x1b[1;5D\x1b[1;2A\x1b[1;3C");
        assert_eq!(legacy(&["ctrl+shift+home", "ctrl+f3", "shift+f1"]), "\x1b[1;6H\x1b[13;5~\x1b[1;2P");
        assert_eq!(legacy(&["shift+tab", "alt+shift+tab", "alt+tab"]), "\x1b[Z\x1b\x1b[Z\x1b\t");
        assert_eq!(legacy(&["alt+backspace", "ctrl+backspace", "alt+enter"]), "\x1b\x7f\x08\x1b\r");
        // Enter has nothing for Ctrl and Shift.
        assert_eq!(legacy(&["ctrl+enter", "shift+enter"]), "\r\r");
        assert_eq!(legacy(&["shift+a", "A", "shift+1", "ctrl+space", "C-@", "C-["]), "AA!\0\0\x1b");
        assert_eq!(legacy(&["ctrl+alt+a", "alt+shift+a"]), "\x1b\x01\x1bA");
        // What it has no way to send goes as the protocol has it.
        assert_eq!(legacy(&["ctrl+shift+a", "super+a", "ctrl+é"]), "\x1b[97;6u\x1b[97;9u\x1b[233;5u");
        assert_eq!(legacy(&["super+left"]), "\x1b[1;9D");
    }

    #[test]
    fn application_cursor_mode_sends_ss3() {
        let cursor = Modes { cursor: true, kitty: 0 };
        assert_eq!(
            sent(&["Up", "Down", "Right", "Left", "Home", "End"], cursor),
            "\x1bOA\x1bOB\x1bOC\x1bOD\x1bOH\x1bOF"
        );
        // Not with modifiers, nor for the other keys.
        assert_eq!(sent(&["ctrl+up", "PgDn", "F2"], cursor), "\x1b[1;5A\x1b[6~\x1bOQ");
        // Nor once the protocol is on.
        assert_eq!(sent(&["Up"], Modes { cursor: true, kitty: 1 }), "\x1b[A");
    }

    #[test]
    fn the_kitty_protocol_disambiguates() {
        assert_eq!(kitty(1, &["Escape", "ctrl+c", "alt+x", "ctrl+alt+a"]), "\x1b[27u\x1b[99;5u\x1b[120;3u\x1b[97;7u");
        assert_eq!(
            kitty(1, &["ctrl+enter", "shift+enter", "shift+tab", "ctrl+backspace"]),
            "\x1b[13;5u\x1b[13;2u\x1b[9;2u\x1b[127;5u"
        );
        // Text, and Enter, Tab and Backspace alone, are as they were.
        assert_eq!(kitty(1, &["a", "A", "Enter", "Tab", "Backspace", "space"]), "aA\r\t\x7f ");
        assert_eq!(kitty(1, &["F1", "F3", "ctrl+F1", "Up", "ctrl+up"]), "\x1b[P\x1b[13~\x1b[1;5P\x1b[A\x1b[1;5A");
        assert_eq!(kitty(1, &["super+a", "ctrl+shift+a"]), "\x1b[97;9u\x1b[97;6u");
    }

    #[test]
    fn the_kitty_protocol_can_report_every_key() {
        assert_eq!(kitty(8, &["a", "A", "Enter", "Tab", "Escape"]), "\x1b[97u\x1b[97;2u\x1b[13u\x1b[9u\x1b[27u");
        // With the shifted key, and the text.
        assert_eq!(kitty(1 | 4 | 8, &["A", "ctrl+shift+a"]), "\x1b[97:65;2u\x1b[97:65;6u");
        assert_eq!(kitty(8 | 16, &["a", "A", "ctrl+a"]), "\x1b[97;;97u\x1b[97;2;65u\x1b[97;5u");
        // Alternates only change what was a sequence already.
        assert_eq!(kitty(4, &["A"]), "A");
    }

    #[test]
    fn what_the_protocol_sends_is_plain_for_the_others() {
        let keys = [
            "a",
            "A",
            "space",
            "1",
            "shift+1",
            "é",
            "Enter",
            "Escape",
            "Tab",
            "Backspace",
            "C-c",
            "C-u",
            "C-a",
            "C-space",
            "C-[",
            "C-2",
            "C-/",
            "M-x",
            "M-X",
            "M-.",
            "C-M-a",
            "shift+tab",
            "alt+enter",
            "ctrl+backspace",
            "ctrl+enter",
            "shift+enter",
            "Up",
            "ctrl+left",
            "Home",
            "End",
            "PgUp",
            "Insert",
            "Delete",
            "F1",
            "F2",
            "F3",
            "F4",
            "F5",
            "F6",
            "F10",
            "F11",
            "F12",
            "shift+F5",
        ];
        for written in keys {
            for flags in [1, 1 | 4, 1 | 8, 1 | 2 | 4 | 8 | 16] {
                let sent = kitty(flags, &[written]);
                let is = plain(sent.as_bytes()).unwrap_or_else(|| sent.clone().into_bytes());
                assert_eq!(String::from_utf8(is).unwrap(), legacy(&[written]), "{written} as {sent:?}");
            }
        }
    }

    #[test]
    fn plain_keys_are_what_terminals_send_without_the_protocol() {
        for (sent, is) in [
            // With Num Lock and Caps Lock on.
            ("\x1b[99;133u", "\x03"),
            ("\x1b[1;129A", "\x1b[A"),
            ("\x1b[97;65u", "A"),
            ("\x1b[97;66u", "a"),
            ("\x1b[97;69u", "\x01"),
            // Ctrl with Shift, and Ctrl in another alphabet and layout.
            ("\x1b[97;6u", "\x01"),
            ("\x1b[97:65;6u", "\x01"),
            ("\x1b[1089::99;5u", "\x03"),
            ("\x1b[233::50;5u", ""),
            ("\x1b[1092;3u", "\x1b\u{444}"),
            // Pressed, held down, and let go.
            ("\x1b[97;5:1u", "\x01"),
            ("\x1b[97;5:2u", "\x01"),
            ("\x1b[97;5:3u", ""),
            ("\x1b[97;1:3u", ""),
            ("\x1b[13;1:3u", ""),
            ("\x1b[1;1:3A", ""),
            ("\x1b[29;1:3~", ""),
            // The text a key types, dead keys' and an input method's among it.
            ("\x1b[97;;97u", "a"),
            ("\x1b[97:65;2;65u", "A"),
            ("\x1b[0;;233u", "é"),
            ("\x1b[0;;20320:22909u", "你好"),
            // The keypad's.
            ("\x1b[57414u", "\r"),
            ("\x1b[57400;129u", "1"),
            ("\x1b[57400;129;49u", "1"),
            ("\x1b[57419u", "\x1b[A"),
            // Shift alone, F13, volume, and what's held with Super.
            ("\x1b[57441;2u", ""),
            ("\x1b[57376u", ""),
            ("\x1b[57438u", ""),
            ("\x1b[97;9u", ""),
            // xterm's.
            ("\x1b[27;5;99~", "\x03"),
            ("\x1b[27;5;13~", "\r"),
            ("\x1b[27;6;64~", "\0"),
            ("\x1b[27;2;65~", "A"),
            ("\x1b[27;3;120~", "\x1bx"),
        ] {
            assert_eq!(plain(sent.as_bytes()).as_deref(), Some(is.as_bytes()), "{sent:?}");
        }
        for other in
            ["a", "\x1b", "\x1b[", "\x1bOA", "\x1b[Z", "\x1b[200~", "\x1b[?1u", "\x1b[1~", "\x1b[29~", "\x1b[24;80R"]
        {
            assert_eq!(plain(other.as_bytes()), None, "{other:?}");
        }
    }
}
