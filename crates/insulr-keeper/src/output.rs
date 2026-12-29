//! What the programs a compositor starts write to their standard output
//! and error. It goes on to this process's own standard error, where they
//! wrote before, and into a file that keeps the last of it (see
//! `insulr_core::apps::output`), which their pane shows when one stops.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{ErrorKind, PipeReader, PipeWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use insulr_core::apps::{self, OUTPUT_MOST};
use tracing::debug;

use crate::reactor;

/// How much of a pipe is taken in at once, and how long the rest waits
/// after that, for a program that writes without end to leave the thread
/// time for its other work.
const AT_ONCE: usize = 256 * 1024;
const PAUSE: Duration = Duration::from_millis(10);

/// What's left in a pipe.
#[derive(Debug, PartialEq)]
enum Left {
    Nothing,
    More,
    /// Every writer has closed it.
    Closed,
}

pub struct Output {
    path: PathBuf,
    /// It goes on to this process's standard error too.
    echo: bool,
    file: RefCell<Option<File>>,
    len: Cell<u64>,
    /// The read ends of the pipes programs write into, while a writer has
    /// the other end open.
    pipes: RefCell<Vec<Rc<PipeReader>>>,
}

impl Output {
    pub fn new(path: PathBuf, echo: bool) -> Rc<Output> {
        Rc::new(Output { path, echo, file: RefCell::default(), len: Cell::new(0), pipes: RefCell::default() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Empties the file: what a program run before wrote goes.
    pub fn restart(&self) {
        self.file.take();
        self.len.set(0);
        let _ = std::fs::remove_file(&self.path);
    }

    /// A pipe a program writes into as its standard output and error: the
    /// end it's given, which no other program inherits.
    pub fn pipe(self: &Rc<Self>) -> std::io::Result<PipeWriter> {
        let (read, write) = std::io::pipe()?;
        rustix::io::ioctl_fionbio(&read, true)?;
        let read = Rc::new(read);
        self.pipes.borrow_mut().push(read.clone());
        self.follow(read);
        Ok(write)
    }

    /// Takes in what `pipe` gets, until it's closed.
    fn follow(self: &Rc<Self>, pipe: Rc<PipeReader>) {
        let weak = Rc::downgrade(self);
        reactor::current().watch(pipe, move |pipe| {
            let Some(output) = weak.upgrade() else { return false };
            match output.drain(pipe, AT_ONCE) {
                Left::Nothing => return true,
                Left::Closed => output.pipes.borrow_mut().retain(|p| !Rc::ptr_eq(p, pipe)),
                Left::More => {
                    let (weak, pipe) = (weak.clone(), pipe.clone());
                    reactor::current().after(PAUSE, move || {
                        if let Some(output) = weak.upgrade() {
                            output.follow(pipe);
                        }
                    });
                }
            }
            false
        });
    }

    /// Takes in what waits in every pipe, as a program that has just ended
    /// may have left there: as much as each holds, while another writes on.
    pub fn drain_all(&self) {
        let pipes = self.pipes.borrow().clone();
        for pipe in pipes {
            let holds = rustix::pipe::fcntl_getpipe_size(&*pipe).unwrap_or(AT_ONCE);
            self.drain(&pipe, holds);
        }
    }

    /// Takes in what waits in `pipe`, up to `most` or a little more.
    fn drain(&self, mut pipe: &PipeReader, most: usize) -> Left {
        let (mut buf, mut taken) = ([0u8; 16 * 1024], 0);
        while taken < most {
            match pipe.read(&mut buf) {
                Ok(0) => return Left::Closed,
                Ok(n) => {
                    self.write(&buf[..n]);
                    taken += n;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Left::Nothing,
                Err(_) => return Left::Closed,
            }
        }
        Left::More
    }

    fn write(&self, bytes: &[u8]) {
        // Where it went before, which may have gone.
        if self.echo {
            let _ = std::io::stderr().write_all(bytes);
        }
        let mut file = self.file.borrow_mut();
        if file.is_none() {
            *file = self.open();
        }
        let Some(open) = file.as_mut() else { return };
        if open.write_all(bytes).is_err() {
            return;
        }
        self.len.set(self.len.get() + bytes.len() as u64);
        if self.len.get() > OUTPUT_MOST {
            match trim(open) {
                Ok(len) => self.len.set(len),
                Err(e) => debug!("can't shorten {}: {e}", self.path.display()),
            }
        }
    }

    fn open(&self) -> Option<File> {
        if let Err(e) = apps::make_output_dir() {
            debug!("no output kept: {e}");
            return None;
        }
        let file = std::fs::OpenOptions::new().read(true).append(true).create(true).mode(0o600).open(&self.path);
        match file {
            Ok(file) => {
                self.len.set(file.metadata().map(|m| m.len()).unwrap_or(0));
                Some(file)
            }
            Err(e) => {
                debug!("no output kept in {}: {e}", self.path.display());
                None
            }
        }
    }
}

/// Keeps the newer half of `file`, from the start of a line, and says how
/// long it is now.
fn trim(file: &mut File) -> std::io::Result<u64> {
    let len = file.metadata()?.len();
    let keep = OUTPUT_MOST / 2;
    file.seek(SeekFrom::Start(len.saturating_sub(keep)))?;
    let mut tail = Vec::with_capacity(keep as usize);
    file.take(keep).read_to_end(&mut tail)?;
    let start = tail.iter().position(|b| *b == b'\n').map_or(0, |at| at + 1);
    file.set_len(0)?;
    // It appends, so this is written from the start.
    file.write_all(&tail[start..])?;
    Ok((tail.len() - start) as u64)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    // What a program writes reaches the file, which keeps the newer half
    // once it's too long, from a line's start.
    #[test]
    fn output_reaches_the_file_and_stays_short() {
        let path = std::env::temp_dir().join(format!("insulr-keeper-output-{}.log", std::process::id()));
        let output = Output::new(path.clone(), false);
        output.restart();
        let write = output.pipe().unwrap();
        let line = [b'x'; 99];
        let mut written = 0u64;
        while written <= OUTPUT_MOST {
            let mut bytes = line.to_vec();
            bytes.push(b'\n');
            assert_eq!((&write).write(&bytes).unwrap(), 100);
            written += 100;
            output.drain_all();
        }
        drop(write);
        let until = Instant::now() + Duration::from_secs(5);
        while !output.pipes.borrow().is_empty() {
            assert!(Instant::now() < until, "the pipe's end wasn't seen");
            reactor::current().turn(Some(Duration::from_millis(10)));
        }
        let kept = std::fs::read(&path).unwrap();
        assert!(kept.len() as u64 <= OUTPUT_MOST / 2 + 100);
        assert!(kept.len() as u64 >= OUTPUT_MOST / 2 - 100);
        assert!(kept.split(|b| *b == b'\n').all(|l| l.is_empty() || l == line));
        output.restart();
        assert!(!path.exists());
    }

    // A program can make its pipe hold more, and end having filled it.
    #[test]
    fn what_a_program_wrote_last_is_all_taken_in() {
        let path = std::env::temp_dir().join(format!("insulr-keeper-last-{}.log", std::process::id()));
        let output = Output::new(path.clone(), false);
        let mut write = output.pipe().unwrap();
        rustix::pipe::fcntl_setpipe_size(&write, 1024 * 1024).unwrap();
        write.write_all(&b"line\n".repeat(150_000)).unwrap();
        write.write_all(b"the error it ended with\n").unwrap();
        output.drain_all();
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("line\nthe error it ended with\n"));
        output.restart();
    }

    // A program that writes on and on leaves the thread time for its other
    // work, and all it wrote is still taken in.
    #[test]
    fn a_flood_is_taken_in_bit_by_bit() {
        let path = std::env::temp_dir().join(format!("insulr-keeper-flood-{}.log", std::process::id()));
        let output = Output::new(path, false);
        let mut write = output.pipe().unwrap();
        rustix::pipe::fcntl_setpipe_size(&write, 1024 * 1024).unwrap();
        let wrote = 3 * AT_ONCE;
        write.write_all(&vec![b'x'; wrote]).unwrap();
        drop(write);
        let from = Instant::now();
        let mut turns = Vec::new();
        while !output.pipes.borrow().is_empty() {
            let before = output.len.get();
            reactor::current().turn(Some(Duration::from_secs(5)));
            turns.push((output.len.get() - before) as usize);
            assert!(from.elapsed() < Duration::from_secs(5), "took in {turns:?}");
        }
        assert!(turns.iter().all(|took| *took <= AT_ONCE), "{turns:?}");
        assert_eq!(turns.iter().sum::<usize>(), wrote);
        assert!(from.elapsed() >= 2 * PAUSE);
        output.restart();
    }
}
