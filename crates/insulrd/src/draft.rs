//! What someone, or `insulr terminal send`, has typed at a program's prompt
//! and not sent yet, as far as the keys say, for `insulr terminal send
//! --when-idle`, whose text shouldn't land in the middle of it. It goes by
//! the keys alone, whatever the program is: Enter sends what's typed, and
//! Ctrl+C or Ctrl+U clears it, as line editors and agents' prompts have
//! them. A key that takes back an amount the keys don't say, such as
//! Ctrl+W, or brings back an earlier line, as Up does, leaves something
//! typed until one of those.

/// What's typed at the prompt and not sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Draft {
    typed: Typed,
    /// In the middle of a bracketed paste, which a line break doesn't end.
    pasting: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Typed {
    #[default]
    Nothing,
    /// This many characters.
    Chars(usize),
    /// Something, of a length the keys don't say.
    Unknown,
}

/// What ends a bracketed paste.
const PASTE_END: &[u8] = b"\x1b[201~";

impl Draft {
    /// Nothing is typed and not sent, as far as the keys say.
    pub fn is_empty(&self) -> bool {
        self.typed == Typed::Nothing && !self.pasting
    }

    /// Takes what's typed there.
    pub fn take(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            if self.pasting {
                let end = bytes.windows(PASTE_END.len()).position(|w| w == PASTE_END);
                let (pasted, rest) = match end {
                    Some(at) => (&bytes[..at], &bytes[at + PASTE_END.len()..]),
                    None => (bytes, &b""[..]),
                };
                self.add(chars(pasted));
                self.pasting = end.is_none();
                bytes = rest;
                continue;
            }
            let (byte, rest) = (bytes[0], &bytes[1..]);
            bytes = rest;
            match byte {
                b'\r' | b'\n' | 0x03 | 0x15 => self.typed = Typed::Nothing,
                0x7f | 0x08 => self.back(),
                0x17 | 0x0b => self.unsure(),
                0x1b => bytes = self.escape(bytes),
                0x00..0x20 => {}
                0x80..0xc0 => {}
                _ => self.add(1),
            }
        }
    }

    /// Takes the sequence after an ESC, and gives what follows it.
    fn escape<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        match bytes {
            // Alt+Enter, a line break in what's typed.
            [b'\r', rest @ ..] => {
                self.add(1);
                rest
            }
            // Alt+Backspace and Alt+D, a word.
            [0x7f | 0x08 | b'd', rest @ ..] => {
                self.unsure();
                rest
            }
            [b'[', rest @ ..] => self.csi(rest),
            [b'O', key, rest @ ..] => {
                if matches!(key, b'A' | b'B') {
                    self.unsure();
                }
                rest
            }
            // A string, as a terminal's answers are.
            [b']' | b'P' | b'_' | b'^', rest @ ..] => {
                let end = rest.iter().position(|b| *b == 0x07 || *b == 0x1b).unwrap_or(rest.len());
                let after = if rest.get(end) == Some(&0x1b) { end + 2 } else { end + 1 };
                rest.get(after.min(rest.len())..).unwrap_or_default()
            }
            // Alt and a key, which moves about at most.
            [_, rest @ ..] => rest,
            // Escape alone.
            [] => bytes,
        }
    }

    /// Takes a control sequence, after its `ESC [`.
    fn csi<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        // The mouse, as X10 reports it: three bytes follow.
        if let [b'M', rest @ ..] = bytes {
            return rest.get(3.min(rest.len())..).unwrap_or_default();
        }
        let Some(end) = bytes.iter().position(|b| (0x40..=0x7e).contains(b)) else { return &[] };
        let (params, last, rest) = (&bytes[..end], bytes[end], &bytes[end + 1..]);
        // Each field's first part: the kitty protocol puts more after a
        // colon, such as the key with Shift or whether it was let go.
        let numbers: Vec<u32> = std::str::from_utf8(params)
            .unwrap_or_default()
            .split(';')
            .map(|field| field.split(':').next().unwrap_or_default().parse().unwrap_or(0))
            .collect();
        match (last, numbers.as_slice()) {
            (b'~', [200]) => self.pasting = true,
            (b'~', [3, ..]) => self.back(),
            (b'A' | b'B', _) if !params.starts_with(b"<") => self.unsure(),
            // A key as the kitty keyboard protocol sends it: its code, and
            // 1 and the modifiers, Shift 1, Alt 2 and Ctrl 4, added.
            (b'u', [code, more @ ..]) => {
                let held = more.first().map_or(0, |m| m.saturating_sub(1));
                let (alt, ctrl) = (held & 2 != 0, held & 4 != 0);
                match (*code, ctrl) {
                    (13, false) if held == 0 => self.typed = Typed::Nothing,
                    (13, false) => self.add(1),
                    (99 | 117, true) => self.typed = Typed::Nothing,
                    (119, true) => self.unsure(),
                    (127 | 8, _) if alt || ctrl => self.unsure(),
                    (127 | 8, _) => self.back(),
                    (32.., false) if !alt && char::from_u32(*code).is_some_and(|c| !c.is_control()) => self.add(1),
                    _ => {}
                }
            }
            _ => {}
        }
        rest
    }

    fn add(&mut self, chars: usize) {
        if chars == 0 {
            return;
        }
        self.typed = match self.typed {
            Typed::Nothing => Typed::Chars(chars),
            Typed::Chars(n) => Typed::Chars(n + chars),
            Typed::Unknown => Typed::Unknown,
        };
    }

    fn back(&mut self) {
        self.typed = match self.typed {
            Typed::Chars(1) => Typed::Nothing,
            Typed::Chars(n) => Typed::Chars(n - 1),
            typed => typed,
        };
    }

    fn unsure(&mut self) {
        self.typed = Typed::Unknown;
    }
}

/// How many characters `bytes` have, as UTF-8.
fn chars(bytes: &[u8]) -> usize {
    bytes.iter().filter(|b| !(0x80..0xc0).contains(*b)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(keys: &[&[u8]]) -> Draft {
        let mut draft = Draft::default();
        for key in keys {
            draft.take(key);
        }
        draft
    }

    #[test]
    fn typed_until_enter() {
        assert!(after(&[]).is_empty());
        assert!(!after(&[b"half a thou"]).is_empty());
        assert!(after(&[b"fix the tests\r"]).is_empty());
        assert!(!after(&[b"fix\r", b"and then"]).is_empty());
        assert!(!after(&["héllo".as_bytes()]).is_empty());
    }

    #[test]
    fn taken_back_or_cleared() {
        assert!(after(&[b"abc", b"\x7f\x7f\x7f"]).is_empty());
        assert!(!after(&[b"abc", b"\x7f\x7f"]).is_empty());
        assert!(after(&["é".as_bytes(), b"\x7f"]).is_empty());
        assert!(after(&[b"oops", b"\x03"]).is_empty());
        assert!(after(&[b"oops", b"\x15"]).is_empty());
        assert!(after(&[b"ab\x1b[D\x1b[3~\x7f"]).is_empty());
        // a word gone leaves what was before it, or not: something, until
        // it's cleared
        assert!(!after(&[b"one", b"\x17"]).is_empty());
        assert!(!after(&[b"one", b"\x1b\x7f"]).is_empty());
        assert!(after(&[b"one", b"\x17", b"\x15"]).is_empty());
    }

    #[test]
    fn moving_about_changes_nothing() {
        // left, right, home, end, Tab, focus and the mouse
        assert!(after(&[b"\x1b[D\x1b[C\x1b[H\x1b[F\x01\x05\t\x1b[I\x1b[O\x1b[<0;10;5M\x1b[<0;10;5m"]).is_empty());
        assert!(after(&[b"\x1b[M !!"]).is_empty());
        assert!(after(&[b"\x1b"]).is_empty());
        assert!(after(&[b"\x1bb\x1bf"]).is_empty());
    }

    #[test]
    fn an_earlier_line_brought_back() {
        assert!(!after(&[b"\x1b[A"]).is_empty());
        assert!(!after(&[b"\x1bOA"]).is_empty());
        assert!(after(&[b"\x1b[A", b"\r"]).is_empty());
    }

    #[test]
    fn pasted_until_enter_even_with_line_breaks() {
        assert!(!after(&[b"\x1b[200~one\ntwo\x1b[201~"]).is_empty());
        // a paste in parts: its line breaks don't send it
        assert!(!after(&[b"\x1b[200~one\n", b"two\r\n", b"three\x1b[201~"]).is_empty());
        assert!(after(&[b"\x1b[200~one\ntwo\x1b[201~", b"\r"]).is_empty());
        // Alt+Enter is a line break in what's typed
        assert!(!after(&[b"\x1b\r"]).is_empty());
    }

    #[test]
    fn keys_as_the_kitty_protocol_sends_them() {
        assert!(!after(&[b"\x1b[104u\x1b[105u"]).is_empty());
        assert!(after(&[b"\x1b[104u\x1b[13u"]).is_empty());
        assert!(after(&[b"\x1b[104u\x1b[127u"]).is_empty());
        // Shift+Enter is a line break; Ctrl+C and Ctrl+U clear
        assert!(!after(&[b"\x1b[13;2u"]).is_empty());
        assert!(after(&[b"hi\x1b[99;5u"]).is_empty());
        assert!(after(&[b"hi\x1b[117;5u"]).is_empty());
        // Ctrl and a letter isn't typed
        assert!(after(&[b"\x1b[97;5u"]).is_empty());
    }
}
