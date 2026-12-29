//! `insulr connection run`: runs a program on the machine a connection
//! reaches, with its windows in the compositor this is a program of (see
//! `insulr_core::remote`). An application pane runs it in place of the
//! program, so it ends as the program does, with its status, prints what
//! the program prints, and takes the program with it when it's stopped.

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use insulr_core::child::Starts;
use insulr_core::remote::{self, Frame, Kind, Program, Refused, Spec};
use insulr_core::signals::{self, Signal, Signals};
use insulr_core::{connections, limited};

/// The exit status when the program couldn't be run there at all, and the
/// file `Spec::note` names says why.
pub const FAILED: u8 = 125;
/// How long waypipe has to listen here.
const LISTENS_WITHIN: Duration = Duration::from_secs(5);
/// How long the program there has to end once it's told to, before the
/// command that reached it is stopped.
const ENDS_WITHIN: Duration = Duration::from_millis(1500);

pub fn run(spec: Spec) -> ExitCode {
    // A line that drops is an error to say, not this one's end.
    signals::ignore(Signal::PIPE);
    match there(&spec) {
        Ok(status) => ExitCode::from(status),
        Err(why) => {
            eprintln!("insulr: {why}");
            if let Some(note) = &spec.note {
                let _ = std::fs::write(note, format!("{why}\n"));
            }
            ExitCode::from(FAILED)
        }
    }
}

/// What the threads here share.
#[derive(Default)]
struct Shared {
    /// The input of the command that runs sh there: closing it ends the
    /// program.
    input: Mutex<Option<ChildStdin>>,
    /// That command's process group, once it runs.
    remote_sh: AtomicI32,
    /// Told to stop, by a signal.
    stopping: AtomicBool,
    /// The program has ended, or never will run.
    over: AtomicBool,
    /// Why it couldn't run, when something other than the script found out.
    failure: Mutex<Option<String>>,
    /// The process groups of what else runs for it.
    others: Mutex<Vec<i32>>,
}

impl Shared {
    /// Sends `frame` to the relay there.
    fn send(&self, frame: Vec<u8>) -> bool {
        match self.input.lock().unwrap().as_mut() {
            Some(input) => input.write_all(&frame).and_then(|()| input.flush()).is_ok(),
            None => false,
        }
    }

    /// Ends the program there: its script and the relay both take the end
    /// of their input for that.
    fn hang_up(&self) {
        self.input.lock().unwrap().take();
    }

    fn fail(&self, why: String) {
        self.failure.lock().unwrap().get_or_insert(why);
        self.stop_remote_sh();
    }

    fn stop_remote_sh(&self) {
        let group = self.remote_sh.load(Ordering::SeqCst);
        signals::send_group(group, Signal::TERM);
    }
}

/// A directory of this run's own for waypipe's socket here, gone with it.
struct Local(PathBuf);

impl Local {
    fn new() -> Result<Local, String> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|dir| dir.is_dir());
        let base = runtime.unwrap_or_else(std::env::temp_dir);
        let name = remote::directory().rsplit('/').next().unwrap_or_default().to_string();
        let dir = base.join(name);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
        Ok(Local(dir))
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn there(spec: &Spec) -> Result<u8, String> {
    let name = if spec.name.is_empty() { "the connection" } else { spec.name.as_str() };
    if spec.remote_sh.trim().is_empty() {
        return Err(format!("{name} has no command that runs sh there, which programs there are started with."));
    }
    if !on_path("waypipe") {
        return Err(format!("waypipe isn't installed on this computer, and programs on {name} need it to show here."));
    }
    let shared = Arc::new(Shared::default());
    watch_signals(&shared).map_err(|e| format!("Couldn't watch for signals: {e}"))?;

    let local = Local::new()?;
    let socket = local.0.join("wp");
    let options = remote::waypipe_options(&spec.waypipe, remote::End::Here);
    let mut waypipe = Command::new("waypipe");
    waypipe.args(&options).arg("-s").arg(&socket).arg("client").stdin(Stdio::null());
    let waypipe = spawn(waypipe, false).map_err(|e| format!("waypipe couldn't be started: {e}"))?;
    let mut waypipe = Stopped(waypipe);
    let started = Instant::now();
    while !is_socket(&socket) {
        if started.elapsed() > LISTENS_WITHIN || waypipe.0.try_wait().ok().flatten().is_some() {
            return Err("waypipe couldn't start on this computer.".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let pulse = spec.sound.then(pulse_socket).flatten();
    if spec.sound && pulse.is_none() {
        eprintln!("insulr: there's no PulseAudio socket on this computer, so programs on {name} are silent");
    }
    let dir = remote::directory();
    let program = Program {
        line: spec.line.clone(),
        env: spec.env.iter().filter_map(|name| Some((name.clone(), std::env::var(name).ok()?))).collect(),
        dir: spec.dir.clone(),
        x11: spec.x11,
        sound: pulse.is_some(),
        waypipe: spec.waypipe.clone(),
    };
    let relay = spec.forward.trim().is_empty();
    let script = remote::script(&dir, &program, relay);

    let mut remote_sh = Command::new("sh");
    remote_sh.args(["-c", &spec.remote_sh]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut remote_sh = spawn(remote_sh, true).map_err(|e| format!("{name}'s command couldn't be started: {e}"))?;
    shared.remote_sh.store(remote_sh.id() as i32, Ordering::SeqCst);
    let said = last_line(remote_sh.stderr.take().expect("piped"));
    let mut input = remote_sh.stdin.take().expect("piped");
    // A command that ended at once says why below.
    let _ = input.write_all(script.as_bytes()).and_then(|()| input.flush());
    *shared.input.lock().unwrap() = Some(input);
    if shared.stopping.load(Ordering::SeqCst) {
        shared.hang_up();
    }

    let mut out = BufReader::new(remote_sh.stdout.take().expect("piped"));
    let mut status = None;
    let mut refused = None;
    let mut ran = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        if limited::line(&mut out, &mut line).unwrap_or(0) == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end();
        if text == remote::READY && !relay {
            let mut sockets = vec![(remote::SOCKETS[0], socket.clone())];
            sockets.extend(pulse.clone().map(|pulse| (remote::SOCKETS[1], pulse)));
            for (there, here) in sockets {
                forward(&shared, name, &spec.forward, &format!("{dir}/{there}"), &here)?;
            }
        } else if text == remote::RUN && !relay {
            ran = true;
            let _ = std::io::copy(&mut out, &mut std::io::stdout().lock());
            break;
        } else if text == remote::MUX && relay {
            ran = true;
            status = carry(&shared, &mut out, &socket, pulse.as_deref());
            break;
        } else if let Some(why) = Refused::parse(text) {
            refused = Some(why);
            break;
        } else {
            // What its account's profile prints on the way in.
            eprintln!("{text}");
        }
    }
    shared.over.store(true, Ordering::SeqCst);
    shared.hang_up();
    let ended = wait(&mut remote_sh);
    for group in shared.others.lock().unwrap().drain(..) {
        signals::send_group(group, Signal::TERM);
    }
    drop(waypipe);
    drop(local);

    if shared.stopping.load(Ordering::SeqCst) {
        return Ok(status.unwrap_or(128 + Signal::TERM.as_raw() as u8));
    }
    if let Some(why) = shared.failure.lock().unwrap().take() {
        return Err(why);
    }
    if let Some(why) = refused {
        return Err(why.text(name));
    }
    let said = said.lock().unwrap().clone();
    let because = |what: &str| match said.is_empty() {
        true => format!("{what}."),
        false => format!("{what}: {said}"),
    };
    match (status, ran) {
        (Some(status), _) => Ok(status),
        // The script's own end is the program's.
        (None, true) if !relay => Ok(ended),
        (None, true) => Err(because(&format!("The connection to {name} was lost"))),
        (None, false) => Err(because(&format!("{name} couldn't be reached"))),
    }
}

/// The most that waits here for waypipe and the sound server to take it.
/// Past that no more is read, which has the other machine wait too.
const MOST_WAITING: usize = 64 << 20;

/// Data that waits to be taken, counted in what waits for as long as it's
/// here.
struct Waiting {
    data: Vec<u8>,
    waiting: Arc<AtomicUsize>,
}

impl Waiting {
    fn new(data: Vec<u8>, waiting: &Arc<AtomicUsize>) -> Waiting {
        waiting.fetch_add(data.len(), Ordering::SeqCst);
        Waiting { data, waiting: waiting.clone() }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.waiting.fetch_sub(self.data.len(), Ordering::SeqCst);
    }
}

/// Carries the relay's frames from `out` until the program there has
/// ended, for its exit status: connections it has taken there to waypipe's
/// socket and the sound server's here, and what the program prints to what
/// this prints.
fn carry(shared: &Arc<Shared>, out: &mut impl Read, waypipe: &Path, pulse: Option<&Path>) -> Option<u8> {
    let channels: Arc<Mutex<HashMap<u32, mpsc::Sender<Waiting>>>> = Arc::default();
    let waiting = Arc::new(AtomicUsize::new(0));
    while let Some(frame) = Frame::read(out) {
        match frame.kind {
            Kind::Open => {
                let path = match frame.data.first() {
                    Some(0) => Some(waypipe),
                    Some(1) => pulse,
                    _ => None,
                };
                let Some(stream) = path.and_then(|path| UnixStream::connect(path).ok()) else {
                    shared.send(Frame::encode(Kind::Close, frame.channel, &[]));
                    continue;
                };
                let Ok(reads) = stream.try_clone() else { continue };
                let (queue, queued) = mpsc::channel::<Waiting>();
                channels.lock().unwrap().insert(frame.channel, queue);
                // What comes from there waits in a queue of the channel's
                // own, so one that's slow to take it holds up no other.
                std::thread::spawn(move || {
                    let mut stream = stream;
                    while let Ok(next) = queued.recv() {
                        if stream.write_all(&next.data).is_err() {
                            break;
                        }
                    }
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                });
                let (shared, channels, channel) = (shared.clone(), channels.clone(), frame.channel);
                std::thread::spawn(move || {
                    let mut reads = reads;
                    let mut data = vec![0; remote::MOST];
                    loop {
                        match reads.read(&mut data) {
                            Ok(n) if n > 0 => {
                                if !shared.send(Frame::encode(Kind::Data, channel, &data[..n])) {
                                    break;
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            _ => break,
                        }
                    }
                    if channels.lock().unwrap().remove(&channel).is_some() {
                        shared.send(Frame::encode(Kind::Close, channel, &[]));
                    }
                });
            }
            Kind::Data => {
                let queue = channels.lock().unwrap().get(&frame.channel).cloned();
                if let Some(queue) = queue {
                    let _ = queue.send(Waiting::new(frame.data, &waiting));
                }
                while waiting.load(Ordering::SeqCst) > MOST_WAITING && !shared.stopping.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            Kind::Close => {
                channels.lock().unwrap().remove(&frame.channel);
            }
            Kind::Out => {
                let mut stdout = std::io::stdout().lock();
                let _ = stdout.write_all(&frame.data).and_then(|()| stdout.flush());
            }
            Kind::Err => {
                let _ = std::io::stderr().lock().write_all(&frame.data);
            }
            Kind::Exit => {
                let status = frame.data.get(..4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
                return Some(status.unwrap_or(1).min(255) as u8);
            }
        }
    }
    None
}

/// Starts `template`, the connection's command that keeps the socket
/// `there` on the other machine connected to `here`. One that ends before
/// the program does ends it, with why.
fn forward(shared: &Arc<Shared>, name: &str, template: &str, there: &str, here: &Path) -> Result<(), String> {
    let line = connections::forward_on(template, there, &here.to_string_lossy());
    let mut command = Command::new("sh");
    command.args(["-c", &line]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = spawn(command, true).map_err(|e| format!("{name}'s forward couldn't be started: {e}"))?;
    shared.others.lock().unwrap().push(child.id() as i32);
    let said = last_line(child.stderr.take().expect("piped"));
    let (shared, name) = (shared.clone(), name.to_string());
    std::thread::spawn(move || {
        let _ = child.wait();
        shared.others.lock().unwrap().retain(|group| *group != child.id() as i32);
        if shared.over.load(Ordering::SeqCst) || shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        // Its last words follow the rest of what it said.
        std::thread::sleep(Duration::from_millis(50));
        let said = said.lock().unwrap().clone();
        let why = if said.is_empty() { String::from(".") } else { format!(": {said}") };
        shared.fail(format!("The command that forwards a socket to {name} ended{why}"));
    });
    Ok(())
}

/// Starts `command`, to end when this does. With `apart`, in a process
/// group of its own: what stops this then leaves it to be told, so the
/// other machine hears before the line to it drops.
fn spawn(mut command: Command, apart: bool) -> std::io::Result<Child> {
    if apart {
        command.process_group(0);
    }
    // This has some blocked for `watch_signals`.
    command.ends_with_parent().takes_signals().spawn()
}

/// A child that's stopped when this goes.
struct Stopped(Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        signals::send(self.0.id() as i32, Signal::TERM);
        let _ = self.0.wait();
    }
}

/// The exit status of `child`, as a shell gives it.
fn wait(child: &mut Child) -> u8 {
    use std::os::unix::process::ExitStatusExt;
    match child.wait() {
        Ok(status) => status.code().or_else(|| status.signal().map(|s| 128 + s)).unwrap_or(1).clamp(0, 255) as u8,
        Err(_) => 1,
    }
}

/// Passes what `from` says on to what this says, and keeps its last line,
/// or the end of one that's longer than any is read.
fn last_line(from: impl Read + Send + 'static) -> Arc<Mutex<String>> {
    let last = Arc::new(Mutex::new(String::new()));
    let kept = last.clone();
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        loop {
            line.clear();
            if limited::line(&mut from, &mut line).unwrap_or(0) == 0 {
                break;
            }
            let _ = std::io::stderr().lock().write_all(&line);
            let text = String::from_utf8_lossy(&line);
            if !text.trim().is_empty() {
                *kept.lock().unwrap() = text.trim().to_string();
            }
        }
    });
    last
}

/// Takes the signals that stop this, on a thread of their own: the first
/// hangs up, which ends the program there, and the command that reached it
/// is stopped if that takes long or another signal comes.
fn watch_signals(shared: &Arc<Shared>) -> std::io::Result<()> {
    // Before any other thread starts, so each has them blocked.
    let signals = Signals::new(&[Signal::TERM, Signal::INT, Signal::HUP])?;
    let shared = shared.clone();
    std::thread::spawn(move || {
        if signals.wait().is_err() {
            return;
        }
        stop(&shared);
        if signals.wait().is_ok() {
            shared.stop_remote_sh();
        }
    });
    Ok(())
}

/// Hangs up, and stops the command that reached the program if that takes
/// long.
fn stop(shared: &Arc<Shared>) {
    shared.stopping.store(true, Ordering::SeqCst);
    // Something sent there may wait to be taken, and hold this up as long.
    let hangs_up = shared.clone();
    std::thread::spawn(move || hangs_up.hang_up());
    let patient = shared.clone();
    std::thread::spawn(move || {
        std::thread::sleep(ENDS_WITHIN);
        patient.stop_remote_sh();
    });
}

fn on_path(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

fn is_socket(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
}

/// The socket this computer's sound server listens on for PulseAudio's
/// programs, which PipeWire has too.
fn pulse_socket() -> Option<PathBuf> {
    let named = std::env::var("PULSE_SERVER").ok().and_then(|server| {
        let first = server.split_whitespace().next()?.to_string();
        let path = first.strip_prefix("unix:").unwrap_or(&first).to_string();
        path.starts_with('/').then(|| PathBuf::from(path))
    });
    let usual = std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("pulse/native"));
    named.into_iter().chain(usual).find(|path| is_socket(path))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    /// What a relay sends, counted as it's read.
    struct Sent {
        frames: std::vec::IntoIter<Vec<u8>>,
        now: std::io::Cursor<Vec<u8>>,
        read: Arc<AtomicUsize>,
    }

    impl Read for Sent {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            if self.now.position() as usize == self.now.get_ref().len() {
                self.now = std::io::Cursor::new(self.frames.next().unwrap_or_default());
            }
            let read = self.now.read(into)?;
            self.read.fetch_add(read, Ordering::SeqCst);
            Ok(read)
        }
    }

    #[test]
    fn a_connection_that_takes_nothing_more_is_stopped() {
        let mut command = Command::new("sleep");
        command.arg("60").stdin(Stdio::piped());
        let mut remote_sh = spawn(command, true).unwrap();
        let shared = Arc::new(Shared::default());
        shared.remote_sh.store(remote_sh.id() as i32, Ordering::SeqCst);
        *shared.input.lock().unwrap() = remote_sh.stdin.take();
        let sends = shared.clone();
        let sent = std::thread::spawn(move || sends.send(vec![0; 1 << 20]));
        // Until the pipe is full.
        std::thread::sleep(Duration::from_millis(200));
        assert!(!sent.is_finished());

        let stopping = shared.clone();
        let asked = Instant::now();
        std::thread::spawn(move || stop(&stopping));
        while remote_sh.try_wait().unwrap().is_none() {
            assert!(asked.elapsed() < Duration::from_secs(10), "it goes on");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(asked.elapsed() >= ENDS_WITHIN);
        assert!(!sent.join().unwrap());
    }

    #[test]
    fn what_nothing_takes_here_is_waited_for() {
        let dir = std::env::temp_dir().join(format!("insulr-carry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("wp");
        let listener = UnixListener::bind(&socket).unwrap();

        let sent = MOST_WAITING + (32 << 20);
        let mut frames = vec![Frame::encode(Kind::Open, 1, &[0])];
        frames.extend((0..sent / remote::MOST).map(|_| Frame::encode(Kind::Data, 1, &[7; remote::MOST])));
        frames.push(Frame::encode(Kind::Close, 1, &[]));
        frames.push(Frame::encode(Kind::Exit, 0, &[0, 0, 0, 7]));
        let read = Arc::new(AtomicUsize::new(0));
        let mut out = Sent { frames: frames.into_iter(), now: Default::default(), read: read.clone() };
        let carried = std::thread::spawn(move || carry(&Arc::default(), &mut out, &socket, None));

        let (mut taken, _) = listener.accept().unwrap();
        let until = Instant::now() + Duration::from_secs(60);
        while read.load(Ordering::SeqCst) < MOST_WAITING && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        // A socket has room for some of it too.
        let held = read.load(Ordering::SeqCst);
        assert!((MOST_WAITING..MOST_WAITING + (8 << 20)).contains(&held), "{held}");
        assert!(!carried.is_finished());

        // Once it's taken the rest comes, and all of it.
        assert_eq!(std::io::copy(&mut taken, &mut std::io::sink()).unwrap(), sent as u64);
        assert_eq!(carried.join().unwrap(), Some(7));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
