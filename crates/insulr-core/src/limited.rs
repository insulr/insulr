//! Reading what another machine sends, or a command that reaches one
//! prints. It can send as much as it likes and leave out the newline that
//! would end a line, so all of it is read up to a limit, well past what
//! anything that means well sends.

use std::fmt;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use crate::signals::{self, Signal};

/// The longest line read whole. The lines looked for are far shorter, and
/// the others are only passed on or shown.
pub const LONGEST_LINE: usize = 64 << 10;

/// The most a command prints that's read whole.
pub const MOST: usize = 16 << 20;

/// How much of what a command said on its errors is kept: its end, which
/// has why it failed.
const SAID: usize = 64 << 10;

/// Adds the next line of `from` to `line` with the newline that ends it, as
/// [`BufRead::read_until`] does, and returns how long it is, 0 at the end.
/// One longer than [`LONGEST_LINE`] comes in pieces that long.
pub fn line(from: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<usize> {
    from.take(LONGEST_LINE as u64).read_until(b'\n', line)
}

/// All `from` has. More than `most` bytes is an error of kind
/// [`InvalidData`](io::ErrorKind::InvalidData), and the rest isn't read.
pub fn all(from: impl Read, most: usize) -> io::Result<Vec<u8>> {
    let mut read = Vec::new();
    from.take(most as u64 + 1).read_to_end(&mut read)?;
    if read.len() > most {
        let message = format!("it printed more than {} MB, which is too much to read", most >> 20);
        return Err(io::Error::new(io::ErrorKind::InvalidData, message));
    }
    Ok(read)
}

/// The end of what `from` has, which is read to its end.
pub fn end(mut from: impl Read) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut piece = [0; 8 << 10];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return kept,
            Ok(read) => kept.extend(&piece[..read]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return kept,
        }
        if kept.len() > 2 * SAID {
            kept.drain(..kept.len() - SAID);
        }
    }
}

/// Runs `command` as [`Command::output`] does, with the end of what it said
/// on its errors, and an error once it has printed more than `most` bytes.
pub fn output(command: &mut Command, most: usize) -> io::Result<Output> {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let said = std::thread::spawn(move || end(err));
    let printed = all(out, most);
    if printed.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    Ok(Output { stdout: printed?, status, stderr: said.join().unwrap_or_default() })
}

/// Why [`run`] has nothing of what a command printed.
#[derive(Debug)]
pub enum Failed {
    /// It couldn't be started or read.
    Unread(io::Error),
    /// It took longer than it had.
    Slow,
    /// It printed more than this many bytes.
    TooMuch(usize),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failed::Unread(e) => write!(f, "{e}"),
            Failed::Slow => write!(f, "it took too long"),
            Failed::TooMuch(most) => write!(f, "it printed more than {} MB", most >> 20),
        }
    }
}

/// What a command [`run`] ran came to.
#[derive(Debug)]
pub struct Ran {
    pub status: ExitStatus,
    pub out: String,
    /// The end of what it said on its errors.
    pub err: String,
}

impl Ran {
    /// The last line it said on its errors, which is where tools tend to
    /// say what went wrong, after any logging.
    pub fn why(&self) -> Option<&str> {
        self.err.lines().map(str::trim).rfind(|line| !line.is_empty())
    }
}

/// Runs `command` with `input`, or nothing, on its input. It's stopped,
/// with all it started, when it takes longer than `timeout` or prints more
/// than `most` bytes.
pub fn run(mut command: Command, input: Option<Vec<u8>>, timeout: Duration, most: usize) -> Result<Ran, Failed> {
    let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    command.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped());
    // A group of its own, so it and everything it starts can be stopped.
    command.process_group(0);
    let mut child = command.spawn().map_err(Failed::Unread)?;
    let group = child.id() as i32;
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        // One that ends without reading it all says why itself.
        std::thread::spawn(move || stdin.write_all(&input));
    }
    let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let out = std::thread::spawn(move || {
        let printed = all(out, most);
        if printed.is_err() {
            signals::send_group(group, Signal::KILL);
        }
        printed
    });
    let err = std::thread::spawn(move || end(err));
    let deadline = Instant::now() + timeout;
    let mut ended = None;
    loop {
        if ended.is_none() {
            ended = child.try_wait().map_err(Failed::Unread)?;
            if ended.is_some() {
                // Whatever it left running would keep its output open.
                signals::send_group(group, Signal::KILL);
            }
        }
        if let Some(status) = ended.filter(|_| out.is_finished() && err.is_finished()) {
            let text = |read: Vec<u8>| String::from_utf8_lossy(&read).into_owned();
            let out = match out.join().unwrap_or_else(|_| Ok(Vec::new())) {
                Ok(out) => text(out),
                Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(Failed::TooMuch(most)),
                Err(e) => return Err(Failed::Unread(e)),
            };
            return Ok(Ran { status, out, err: text(err.join().unwrap_or_default()) });
        }
        if Instant::now() >= deadline {
            if ended.is_none() {
                signals::send_group(group, Signal::KILL);
                let _ = child.wait();
            }
            return Err(Failed::Slow);
        }
        std::thread::sleep(Duration::from_millis(if ended.is_some() { 1 } else { 20 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut sh = Command::new("sh");
        sh.args(["-c", script]);
        sh
    }

    #[test]
    fn a_line_that_never_ends_comes_in_pieces() {
        let sent = [b"one\n".as_slice(), &vec![b'x'; LONGEST_LINE + 3], b"\ntwo"].concat();
        let mut from = sent.as_slice();
        let mut read = Vec::new();
        let mut next = || {
            read.clear();
            line(&mut from, &mut read).map(|_| (read.len(), read.last().copied())).unwrap()
        };
        assert_eq!(next(), (4, Some(b'\n')));
        assert_eq!(next(), (LONGEST_LINE, Some(b'x')));
        assert_eq!(next(), (4, Some(b'\n')));
        assert_eq!(next(), (3, Some(b'o')));
        assert_eq!(next(), (0, None));
        // However much more there is of it, no more is held at once.
        let mut endless = io::BufReader::new(io::repeat(b'x'));
        let mut read = Vec::new();
        assert_eq!(line(&mut endless, &mut read).unwrap(), LONGEST_LINE);
    }

    #[test]
    fn more_than_the_limit_is_an_error() {
        assert_eq!(all(&b"four"[..], 4).unwrap(), b"four");
        assert_eq!(all(&b"five!"[..], 4).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(all(io::repeat(b'x'), 4).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn the_end_of_what_was_said_is_kept() {
        let said = [vec![b'x'; 5 * SAID], b"why it failed".to_vec()].concat();
        let kept = end(said.as_slice());
        assert!(kept.ends_with(b"why it failed"));
        assert!(kept.len() <= 2 * SAID, "{}", kept.len());
        assert_eq!(end(&b"short"[..]), b"short");
    }

    #[test]
    fn a_command_is_read_no_further_than_the_limit() {
        let said = output(&mut sh("echo out; echo err >&2; exit 3"), 100).unwrap();
        assert_eq!((said.status.code(), said.stdout, said.stderr), (Some(3), b"out\n".to_vec(), b"err\n".to_vec()));
        let endless = output(&mut sh("while :; do echo more; done"), 100);
        assert_eq!(endless.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_command_runs_with_its_input_and_within_its_limits() {
        let long = Duration::from_secs(60);
        let ran =
            run(sh("cat; echo first >&2; echo 'at last' >&2; exit 4"), Some(b"input".to_vec()), long, 100).unwrap();
        assert_eq!((ran.status.code(), ran.out.as_str(), ran.why()), (Some(4), "input", Some("at last")));
        assert!(matches!(run(sh("cat"), None, long, 100), Ok(ran) if ran.out.is_empty()));
        // One that goes on whatever becomes of its output.
        let endless = "trap '' PIPE; while :; do echo more 2>/dev/null; done";
        assert!(matches!(run(sh(endless), None, long, 100), Err(Failed::TooMuch(100))));
        assert!(matches!(run(sh("sleep 60"), None, Duration::from_millis(50), 100), Err(Failed::Slow)));
        // What it leaves running goes with it, and has its output open.
        assert!(matches!(run(sh("sleep 60 & echo done"), None, long, 100), Ok(ran) if ran.out == "done\n"));
    }
}
