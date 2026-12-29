//! What the commands that reach other machines print, read to a limit
//! (see `insulr_core::limited`).

use std::process::Command;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::limited::{self, LONGEST_LINE, Ran};
use insulr_core::wrapped;

/// Runs `sh_there`, a command that runs sh on another machine, with
/// `script` for that to run, as `limited::run` does. An error says why
/// there's nothing of it.
pub async fn run(sh_there: &str, script: String, timeout: Duration, most: usize) -> Result<Ran, String> {
    let mut command = Command::new("sh");
    wrapped::undo(&mut command).args(["-c", sh_there]);
    let ran = gio::spawn_blocking(move || limited::run(command, Some(script.into_bytes()), timeout, most)).await;
    ran.map_err(|_| "its command failed".to_string())?.map_err(|e| e.to_string())
}

/// The lines a command prints for as long as it runs. One longer than
/// `LONGEST_LINE` comes in pieces that long.
pub struct Lines {
    from: gio::InputStream,
    /// What has come and wasn't given yet.
    held: Vec<u8>,
}

impl Lines {
    pub fn of(from: gio::InputStream) -> Lines {
        Lines { from, held: Vec::new() }
    }

    /// The next, without the newline that ends it, or none once there are
    /// no more.
    pub async fn next(&mut self) -> Option<String> {
        loop {
            let whole = self.held.iter().take(LONGEST_LINE).position(|byte| *byte == b'\n').map(|at| at + 1);
            if let Some(end) = whole.or((self.held.len() >= LONGEST_LINE).then_some(LONGEST_LINE)) {
                let line: Vec<u8> = self.held.drain(..end).collect();
                return Some(String::from_utf8_lossy(line.strip_suffix(b"\n").unwrap_or(&line)).into_owned());
            }
            // After what draws the window, which a command that never stops
            // printing would hold up.
            match self.from.read_bytes_future(8 << 10, glib::Priority::DEFAULT_IDLE).await {
                Ok(more) if !more.is_empty() => self.held.extend(&more[..]),
                _ => {
                    let rest = std::mem::take(&mut self.held);
                    return (!rest.is_empty()).then(|| String::from_utf8_lossy(&rest).into_owned());
                }
            }
        }
    }

    /// The last that says something, once there are no more, which is
    /// where tools say what went wrong. Empty when none does.
    pub async fn last(mut self) -> String {
        let mut said = String::new();
        while let Some(line) = self.next().await {
            if !line.trim().is_empty() {
                said = line.trim().to_string();
            }
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(sent: Vec<u8>) -> Lines {
        Lines::of(gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(sent)).upcast())
    }

    #[test]
    fn lines_come_whole_up_to_a_limit() {
        let sent = [b"one\n\ntwo\n".as_slice(), &vec![b'x'; LONGEST_LINE + 2], b"\nlast"].concat();
        let context = glib::MainContext::new();
        let mut read = lines(sent.clone());
        let mut next = || context.block_on(read.next()).map(|line| (line.len(), line.chars().next()));
        assert_eq!([next(), next(), next()], [Some((3, Some('o'))), Some((0, None)), Some((3, Some('t')))]);
        assert_eq!([next(), next()], [Some((LONGEST_LINE, Some('x'))), Some((2, Some('x')))]);
        assert_eq!([next(), next()], [Some((4, Some('l'))), None]);
        assert_eq!(context.block_on(lines(sent).last()), "last");
        assert_eq!(context.block_on(lines(b"why\n\n".to_vec()).last()), "why");
    }
}
