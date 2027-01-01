//! `print!`, `println!`, `eprint!` and `eprintln!` for all of `insulr`, in
//! place of the standard library's. What `insulr` prints often comes from
//! elsewhere: another machine's insulrd, a program in a terminal or a web
//! page. A terminal would act on the control characters in it, and put
//! something on the clipboard, say, so one gets it without them. A script,
//! reading a pipe or a file, gets it as it is.

use std::borrow::Cow;
use std::io::{IsTerminal, Write};

macro_rules! print {
    ($($said:tt)*) => { $crate::print::out(&format!($($said)*)) };
}

macro_rules! println {
    () => { $crate::print::out("\n") };
    ($($said:tt)*) => { $crate::print::out(&(format!($($said)*) + "\n")) };
}

macro_rules! eprint {
    ($($said:tt)*) => { $crate::print::err(&format!($($said)*)) };
}

macro_rules! eprintln {
    ($($said:tt)*) => { $crate::print::err(&(format!($($said)*) + "\n")) };
}

pub fn out(text: &str) {
    let mut out = std::io::stdout().lock();
    let text = if out.is_terminal() { harmless(text) } else { text.into() };
    if let Err(e) = out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        unwritten(&e);
    }
}

/// Ends `insulr` when what it prints can't be written, as on a full disk:
/// what it was asked for may have been done by then, so it says only that.
pub fn unwritten(e: &std::io::Error) -> ! {
    eprintln!("insulr: couldn't write its output: {e}");
    std::process::exit(1)
}

pub fn err(text: &str) {
    let mut err = std::io::stderr().lock();
    let text = if err.is_terminal() { harmless(text) } else { text.into() };
    // There's nowhere left to say that it failed.
    let _ = err.write_all(text.as_bytes());
}

/// `text` with a space for each control character in it, as in a table for
/// a person (see `insulr_core::printed`), but for line breaks, tabs and the
/// sequences that set colors.
fn harmless(text: &str) -> Cow<'_, str> {
    let acts = |c: char| c.is_control() && !matches!(c, '\n' | '\t');
    if !text.contains(acts) {
        return text.into();
    }
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find(acts) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let length = color(from);
        out.push_str(if length > 0 { &from[..length] } else { " " });
        rest = &from[length.max(from.chars().next().map_or(0, char::len_utf8))..];
    }
    out.push_str(rest);
    out.into()
}

/// The length of the sequence that sets colors which `text` starts with, 0
/// when it starts with none.
fn color(text: &str) -> usize {
    let Some(set) = text.strip_prefix("\x1b[") else { return 0 };
    let end = set.find(|c: char| !c.is_ascii_digit() && !matches!(c, ';' | ':'));
    end.filter(|end| set[*end..].starts_with('m')).map_or(0, |end| "\x1b[".len() + end + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_gets_nothing_it_would_act_on_but_colors() {
        for same in ["", "one\n\ttwo\n", "é 😀 \x1b[1;38:2::1:2:3mred\x1b[0m\x1b[m\n"] {
            assert_eq!(harmless(same), same);
        }
        assert_eq!(harmless("a\x1b]52;c;aGk=\x07b"), "a ]52;c;aGk= b");
        assert_eq!(harmless("\x1b[2J\x1b[1m\x1b[1;1H\x1b[31"), " [2J\x1b[1m [1;1H [31");
        assert_eq!(harmless("a\u{9b}2J\u{7f}\r\u{8}é\x1b"), "a 2J   é ");
    }
}
