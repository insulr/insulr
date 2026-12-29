//! Programs run on the machine a connection reaches, with their windows
//! shown on this computer: what an application pane does when it's told to
//! run its program there. waypipe carries the windows. It runs at both
//! ends, `waypipe client` here as a program of the pane's compositor and
//! `waypipe server` there with the program under it, and the two talk over
//! a socket that has to cross between the machines.
//!
//! The connection's `remote_sh` command starts everything there: it runs sh on
//! that machine with a script on its input (see `script`). How the socket
//! crosses depends on the connection's source:
//!
//! * with a `forward` (see `connections::Source::forward`), as ssh has, that
//!   command keeps a socket there connected to waypipe's here, and the
//!   script waits for it and runs the program;
//! * without one, as for a container or a pod, the script hands over to a
//!   relay (`mux.py`, or `mux.pl` where there's no python3), which listens
//!   on the socket there and carries each connection to it over the
//!   `remote_sh` command's own input and output, in frames (see `Frame`), with
//!   what the program prints and how it ended.
//!
//! Sound crosses the same way when the source says: a second socket there
//! reaches this computer's PulseAudio socket, and the program's
//! `PULSE_SERVER` names it.
//!
//! `insulr connection run` puts these together (see `insulr-cli`). Nothing
//! here needs the GUI.

use serde::{Deserialize, Serialize};

use crate::connections::shell_quote;

/// What the script says first when the directory there is made and the
/// sockets can be forwarded into it.
pub const READY: &str = "insulr:ready";
/// What it says next, once the sockets are there: all it prints after is
/// the program's.
pub const RUN: &str = "insulr:run";
/// What the relay says once it listens: all that follows is frames.
pub const MUX: &str = "insulr:mux";
/// What starts the line that says why the program can't run there (see
/// `Refused`).
pub const ERROR: &str = "insulr:error ";

/// The socket waypipe talks over, in the directory there, and the one
/// sound goes over, in the order the relay numbers them.
pub const SOCKETS: [&str; 2] = ["wp", "pulse"];

/// What makes toolkits there choose Wayland, as a program in an
/// application pane on this computer has (see `Compositor::launch`).
const WAYLAND: [(&str, &str); 7] = [
    ("XDG_SESSION_TYPE", "wayland"),
    ("GDK_BACKEND", "wayland"),
    ("QT_QPA_PLATFORM", "wayland"),
    ("SDL_VIDEODRIVER", "wayland"),
    ("CLUTTER_BACKEND", "wayland"),
    ("MOZ_ENABLE_WAYLAND", "1"),
    ("ELECTRON_OZONE_PLATFORM_HINT", "wayland"),
];

const MUX_PY: &str = include_str!("remote/mux.py");
const MUX_PL: &str = include_str!("remote/mux.pl");

/// What `insulr connection run` is told by the pane that starts it: all
/// it takes to run a program on the machine a connection reaches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spec {
    /// The connection's name, for saying what went wrong.
    pub name: String,
    /// The command that runs sh there (see `connections::Source::remote_sh`).
    pub remote_sh: String,
    /// The command that keeps a socket there connected to one here, with
    /// `{remote}` and `{local}` to fill in; empty to go through `remote_sh`.
    pub forward: String,
    /// Options for waypipe at both ends.
    pub waypipe: String,
    /// The program's sound plays here.
    pub sound: bool,
    /// X11 programs run there too, where xwayland-satellite is installed.
    pub x11: bool,
    /// The variables of this process's environment the program gets.
    pub env: Vec<String>,
    /// The directory there the program starts in.
    pub dir: Option<String>,
    /// A command line for sh there.
    pub line: String,
    /// A file to say in why the program couldn't be run, for the pane.
    pub note: Option<String>,
}

/// A program to run there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Program {
    /// A command line for sh.
    pub line: String,
    /// Variables it gets, with their values.
    pub env: Vec<(String, String)>,
    pub dir: Option<String>,
    pub x11: bool,
    /// Its sound goes to the socket `pulse` in the directory. The sound
    /// server here takes whoever reaches it through that as this account,
    /// so no cookie crosses.
    pub sound: bool,
    /// Options for waypipe.
    pub waypipe: String,
}

/// A directory to make on the other machine, for one program's sockets:
/// `/tmp/insulr-` and 16 random hex digits, which nobody else there can
/// guess before it's made, and nobody but its account can open after.
pub fn directory() -> String {
    let mut random = [0u8; 8];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut file, &mut random);
    }
    if random == [0; 8] {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        random = (now.as_nanos() as u64 ^ (std::process::id() as u64) << 32).to_be_bytes();
    }
    format!("/tmp/insulr-{}", random.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Where a machine's drivers for Vulkan are listed.
const VULKAN: &str = "/etc/vulkan/icd.d/*.json /usr/share/vulkan/icd.d/*.json /usr/local/share/vulkan/icd.d/*.json \
                      /run/opengl-driver/share/vulkan/icd.d/*.json";

/// An end of a connection, as waypipe has two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// This computer, where `waypipe client` runs.
    Here,
    /// The other machine, where `waypipe server` runs.
    There,
}

/// The options only one end takes, each with a value: waypipe's client
/// stops at a card it's told to use, and only it has a security context.
const ONE_END: [(&str, End); 2] = [("--drm-node", End::There), ("--secctx", End::Here)];

/// The words of `options`, a source's options for waypipe, that `end`
/// gets, each as one argument. Both ends get all but the few only one
/// takes.
pub fn waypipe_options(options: &str, end: End) -> Vec<String> {
    let mut kept = Vec::new();
    let mut words = options.split_whitespace();
    while let Some(word) = words.next() {
        let name = word.split('=').next().unwrap_or(word);
        match ONE_END.iter().find(|(option, _)| *option == name) {
            Some((_, takes)) => {
                let value = if word.contains('=') { None } else { words.next() };
                if *takes == end {
                    kept.push(word.to_string());
                    kept.extend(value.map(String::from));
                }
            }
            None => kept.push(word.to_string()),
        }
    }
    kept
}

/// The script sh runs on the other machine to run `program` under
/// `waypipe server`, with its sockets in `dir` (see `directory`). With
/// `relay`, it hands over to the relay, which carries the sockets itself;
/// without, it says `READY`, waits for the sockets to be forwarded into
/// `dir`, says `RUN` and runs the program, until this end closes its input.
///
/// It is one function and its call, so that sh has read all of it before
/// it runs any, and nothing it starts finds the rest on its input.
pub fn script(dir: &str, program: &Program, relay: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut say = |line: &str| lines.push(line.to_string());
    say("insulr_run() {");
    say(&format!("d={}", shell_quote(dir)));
    say("umask 077");
    say(&format!("mkdir \"$d\" 2>/dev/null || {{ echo '{ERROR}{}'; exit 125; }}", Refused::Directory.word()));
    // What a login shell's path is there, to find what the account has
    // installed: the last line with the mark, whatever its profile prints.
    say(
        r#"p=$(sh -lc 'printf "\n#insulr-path:%s\n" "$PATH"' </dev/null 2>/dev/null | sed -n 's/^#insulr-path://p' | tail -n 1)"#,
    );
    say(r#"[ -n "$p" ] && PATH=$p"#);
    say(&format!(
        "command -v waypipe >/dev/null 2>&1 || {{ rm -rf \"$d\"; echo '{ERROR}{}'; exit 127; }}",
        Refused::Waypipe.word()
    ));
    // Containers and sessions that sshd starts without PAM have none.
    say(
        r#"if [ ! -d "${XDG_RUNTIME_DIR:-}" ] || [ ! -w "${XDG_RUNTIME_DIR:-}" ]; then mkdir "$d/run"; XDG_RUNTIME_DIR=$d/run; fi"#,
    );
    say("export XDG_RUNTIME_DIR");
    say("unset DISPLAY XAUTHORITY WAYLAND_DISPLAY WAYLAND_SOCKET DESKTOP_STARTUP_ID XDG_ACTIVATION_TOKEN");
    for (name, value) in WAYLAND {
        say(&format!("export {name}={value}"));
    }
    for (name, value) in program.env.iter().filter(|(name, _)| variable(name)) {
        say(&format!("export {name}={}", shell_quote(value)));
    }
    if program.sound {
        say(&format!("export PULSE_SERVER=\"unix:$d/{}\"", SOCKETS[1]));
    }
    say("x=");
    if program.x11 {
        say("command -v xwayland-satellite >/dev/null 2>&1 && x=--xwls");
    }
    if let Some(dir) = &program.dir {
        say(&format!("cd {} 2>/dev/null", shell_quote(dir)));
    }
    say(&format!("c={}", shell_quote(&program.line)));
    let options = waypipe_options(&program.waypipe, End::There);
    // The buffers a graphics card draws into cross only where waypipe can
    // read them: a card there with a driver for Vulkan, and not NVIDIA's
    // own, which waypipe 0.11 crashes in. Anywhere else, as in most
    // containers, programs draw without one. Options that say stand.
    let chosen =
        |option: &String| ["-n", "--no-gpu", "--drm-node"].contains(&option.split('=').next().unwrap_or_default());
    if options.iter().any(chosen) {
        say("g=");
    } else {
        say(&format!("g=-n; v=; for f in {VULKAN}; do [ -e \"$f\" ] && v=1; done"));
        say("[ -z \"$v\" ] || for f in /dev/dri/renderD*; do");
        say("[ -e \"$f\" ] || continue");
        say("case \"$(readlink \"/sys/class/drm/${f##*/}/device/driver\" 2>/dev/null)\" in");
        say("*/nvidia) ;;");
        say("*) g=\"--drm-node $f\"; break ;;");
        say("esac");
        say("done");
    }
    let options = options.iter().map(|word| shell_quote(word)).collect::<Vec<_>>().join(" ");
    // Its own socket for the program is in the directory too, so none is
    // left where the account's others are when it's stopped.
    let server =
        format!("waypipe {options} $g -s \"$d/{}\" --display \"$d/wl\" $x server -- sh -lc \"$c\"", SOCKETS[0]);
    let sockets = &SOCKETS[..if program.sound { 2 } else { 1 }];
    if relay {
        let names = sockets.join(",");
        say(&format!(
            "if command -v python3 >/dev/null 2>&1; then exec python3 -c {} \"$d\" {names} {server}",
            shell_quote(MUX_PY)
        ));
        say(&format!(
            "elif command -v perl >/dev/null 2>&1; then exec perl -e {} \"$d\" {names} {server}",
            shell_quote(MUX_PL)
        ));
        say(&format!("else rm -rf \"$d\"; echo '{ERROR}{}'; exit 127; fi", Refused::Relay.word()));
    } else {
        say(&format!("echo {READY}"));
        let missing: Vec<String> = sockets.iter().map(|name| format!("[ ! -S \"$d/{name}\" ]")).collect();
        say(&format!(
            "n=0; while {}; do n=$((n+1)); if [ $n -gt 300 ]; then rm -rf \"$d\"; echo '{ERROR}{}'; exit 124; fi; sleep 0.1 2>/dev/null || sleep 1; done",
            missing.join(" || "),
            Refused::Forward.word()
        ));
        say(&format!("echo {RUN}"));
        // A session of its own where it can have one, so all of it stops.
        say(&format!(
            "if command -v setsid >/dev/null 2>&1; then setsid {server} </dev/null & else {server} </dev/null & fi"
        ));
        say("pid=$!");
        say(r#"stop() { kill "-$1" -- "-$pid" 2>/dev/null || kill "-$1" "$pid" 2>/dev/null; }"#);
        // This end closing its input, or going, ends the program. What sh
        // starts aside reads nothing unless it's given the input by name.
        say("exec 3<&0");
        say("{ cat <&3 >/dev/null 2>&1; stop TERM; sleep 3; stop KILL; } >/dev/null 2>&1 &");
        say("watch=$!");
        say("trap 'stop TERM' TERM HUP INT");
        say("wait \"$pid\"; status=$?");
        say("kill \"$watch\" 2>/dev/null");
        say("rm -rf \"$d\"");
        say("exit \"$status\"");
    }
    say("}");
    say("insulr_run");
    lines.join("\n") + "\n"
}

/// Whether `name` is one a shell variable can have.
fn variable(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Why a program can't be run on the other machine, as the script says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The directory for its sockets couldn't be made.
    Directory,
    /// waypipe isn't installed there.
    Waypipe,
    /// Neither python3 nor perl is there to carry the sockets.
    Relay,
    /// The sockets never arrived: the `forward` command didn't bring them.
    Forward,
}

impl Refused {
    fn word(self) -> &'static str {
        match self {
            Refused::Directory => "directory",
            Refused::Waypipe => "waypipe",
            Refused::Relay => "relay",
            Refused::Forward => "forward",
        }
    }

    /// What a line the script printed says, if it says why.
    pub fn parse(line: &str) -> Option<Refused> {
        let word = line.trim().strip_prefix(ERROR.trim_end())?.trim();
        [Refused::Directory, Refused::Waypipe, Refused::Relay, Refused::Forward].into_iter().find(|r| r.word() == word)
    }

    /// The same for a person, about the connection called `name`.
    pub fn text(self, name: &str) -> String {
        match self {
            Refused::Directory => format!("A directory couldn't be made in /tmp on {name}."),
            Refused::Waypipe => format!("waypipe isn't installed on {name}, and programs there need it to show here."),
            Refused::Relay => format!("{name} has neither python3 nor perl, and programs there need one to show here."),
            Refused::Forward => format!("The command that forwards a socket to {name} didn't bring one."),
        }
    }
}

/// A piece of what crosses the `remote_sh` command's input and output once the
/// relay runs: nine bytes, its kind, a channel's number and how many bytes
/// follow, both big-endian, then those bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    pub channel: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A connection was made there to one of `SOCKETS`: the channel is new,
    /// and the one byte is which socket.
    Open,
    /// Bytes for a channel, either way.
    Data,
    /// A channel closed, either way.
    Close,
    /// What the program printed.
    Out,
    /// What it printed as errors.
    Err,
    /// It ended, with this exit status in four bytes.
    Exit,
}

impl Kind {
    fn byte(self) -> u8 {
        match self {
            Kind::Open => b'O',
            Kind::Data => b'D',
            Kind::Close => b'C',
            Kind::Out => b'o',
            Kind::Err => b'e',
            Kind::Exit => b'X',
        }
    }

    fn of(byte: u8) -> Option<Kind> {
        [Kind::Open, Kind::Data, Kind::Close, Kind::Out, Kind::Err, Kind::Exit].into_iter().find(|k| k.byte() == byte)
    }
}

/// The most a frame carries.
pub const MOST: usize = 1 << 16;

impl Frame {
    /// The frame's bytes, for the other end.
    pub fn encode(kind: Kind, channel: u32, data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(9 + data.len());
        bytes.push(kind.byte());
        bytes.extend(channel.to_be_bytes());
        bytes.extend((data.len() as u32).to_be_bytes());
        bytes.extend(data);
        bytes
    }

    /// Reads the next frame from `from`: `None` at its end, or when what's
    /// there isn't one.
    pub fn read(from: &mut impl std::io::Read) -> Option<Frame> {
        let mut head = [0u8; 9];
        from.read_exact(&mut head).ok()?;
        let kind = Kind::of(head[0])?;
        let channel = u32::from_be_bytes(head[1..5].try_into().ok()?);
        let size = u32::from_be_bytes(head[5..9].try_into().ok()?) as usize;
        // The relay sends no more than `MOST` at once.
        if size > 4 * MOST {
            return None;
        }
        let mut data = vec![0; size];
        from.read_exact(&mut data).ok()?;
        Some(Frame { kind, channel, data })
    }
}

/// An application installed on the other machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// Its command line, without the places for files a desktop gives it.
    pub command: String,
    /// Its icon's name, for the icons this computer has.
    pub icon: String,
}

/// What starts the line before each desktop file `apps_script` prints.
const DESKTOP: &str = "#insulr-desktop ";
/// What starts the line for each program of those asked about that's
/// installed there.
const HAS: &str = "#insulr-has ";

/// A script for sh on the other machine that prints what its desktop
/// files say of the applications installed there, for `apps`, and which
/// of `programs` it has, for `installed`.
pub fn apps_script(programs: &[String]) -> String {
    let asked: Vec<String> = programs.iter().filter(|p| !p.is_empty()).map(|p| shell_quote(p)).collect();
    let mut script = String::from(
        r#"p=$(sh -lc 'printf "\n#insulr-path:%s\n#insulr-data:%s\n" "$PATH" "$XDG_DATA_DIRS"' </dev/null 2>/dev/null)
path=$(printf '%s\n' "$p" | sed -n 's/^#insulr-path://p' | tail -n 1)
data=$(printf '%s\n' "$p" | sed -n 's/^#insulr-data://p' | tail -n 1)
[ -n "$path" ] && PATH=$path
dirs="${XDG_DATA_HOME:-$HOME/.local/share}:${data:-/usr/local/share:/usr/share}:$HOME/.local/share/flatpak/exports/share:/var/lib/flatpak/exports/share"
old=$IFS; IFS=:
for dir in $dirs; do
  for f in "$dir"/applications/*.desktop; do
    [ -r "$f" ] || continue
    printf '#insulr-desktop %s\n' "${f##*/}"
    sed -n '/^\[/p;/^Type=/p;/^Name=/p;/^Exec=/p;/^TryExec=/p;/^Icon=/p;/^NoDisplay=/p;/^Hidden=/p;/^Terminal=/p' "$f"
  done
done
IFS=$old
"#,
    );
    if !asked.is_empty() {
        script.push_str(&format!(
            "for p in {}; do command -v \"$p\" >/dev/null 2>&1 && printf '{HAS}%s\\n' \"$p\"; done\n",
            asked.join(" ")
        ));
    }
    script.push_str("command -v waypipe >/dev/null 2>&1 && printf '#insulr-has waypipe\\n'\nexit 0\n");
    script
}

/// The applications `output`, from `apps_script`, lists: those a launcher
/// shows, without the ones that need a terminal, each once, by name.
pub fn apps(output: &str) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for file in output.split(&format!("\n{DESKTOP}")).map(|file| file.strip_prefix(DESKTOP).unwrap_or(file)) {
        let mut lines = file.lines();
        let Some(id) = lines.next().map(str::trim).filter(|id| id.ends_with(".desktop")) else { continue };
        // The first directory that has a file of a name is the one that counts.
        if seen.iter().any(|s| s == id) {
            continue;
        }
        seen.push(id.to_string());
        let mut entry = false;
        let (mut name, mut exec, mut icon, mut kind) = (None, None, None, None);
        let mut hidden = false;
        for line in lines {
            let line = line.trim();
            if line.starts_with(HAS) {
                break;
            }
            if line.starts_with('[') {
                entry = line == "[Desktop Entry]";
                continue;
            }
            let Some((key, value)) = line.split_once('=').filter(|_| entry) else { continue };
            let value = value.trim();
            match key.trim() {
                "Name" => name = name.or(Some(value)),
                "Exec" => exec = exec.or(Some(value)),
                "Icon" => icon = icon.or(Some(value)),
                "Type" => kind = kind.or(Some(value)),
                "NoDisplay" | "Hidden" | "Terminal" => hidden |= value == "true",
                _ => {}
            }
        }
        let (Some(name), Some(exec)) = (name, exec) else { continue };
        let command = exec_command(exec);
        if hidden || kind.is_some_and(|kind| kind != "Application") || name.is_empty() || command.is_empty() {
            continue;
        }
        apps.push(App { name: name.to_string(), command, icon: icon.unwrap_or_default().to_string() });
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.command.cmp(&b.command)));
    apps.dedup_by(|a, b| a.name == b.name && a.command == b.command);
    apps
}

/// The programs `output`, from `apps_script`, says are installed there, of
/// those it was asked about, and `waypipe` when that is.
pub fn installed(output: &str) -> Vec<String> {
    output.lines().filter_map(|line| line.strip_prefix(HAS)).map(|name| name.trim().to_string()).collect()
}

/// A desktop file's `Exec` as a command line: without its field codes
/// (`%U`, `%f` and the like), which stand for files a desktop opens it
/// with, and with `%%` as one `%`.
fn exec_command(exec: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for word in exec.split_whitespace() {
        let mut kept = String::new();
        let mut chars = word.chars();
        while let Some(c) = chars.next() {
            match c {
                '%' => {
                    if chars.next() == Some('%') {
                        kept.push('%');
                    }
                }
                c => kept.push(c),
            }
        }
        // Flatpak marks where files go with these.
        if !kept.is_empty() && !matches!(kept.as_str(), "@@" | "@@u" | "\"\"" | "''") {
            words.push(kept);
        }
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_cross_as_they_are() {
        let mut bytes = Frame::encode(Kind::Open, 3, &[1]);
        bytes.extend(Frame::encode(Kind::Data, 3, b"hello"));
        bytes.extend(Frame::encode(Kind::Exit, 0, &7u32.to_be_bytes()));
        let mut from = bytes.as_slice();
        assert_eq!(Frame::read(&mut from), Some(Frame { kind: Kind::Open, channel: 3, data: vec![1] }));
        assert_eq!(Frame::read(&mut from), Some(Frame { kind: Kind::Data, channel: 3, data: b"hello".to_vec() }));
        assert_eq!(Frame::read(&mut from).map(|f| (f.kind, f.data)), Some((Kind::Exit, vec![0, 0, 0, 7])));
        assert_eq!(Frame::read(&mut from), None);
        // not a frame
        assert_eq!(Frame::read(&mut b"Zxxxxxxxxxxxx".as_slice()), None);
    }

    #[test]
    fn the_script_is_one_function_and_its_call() {
        let program = Program {
            line: "gitg --all 'a b'".into(),
            env: vec![("GH_TOKEN".into(), "it's".into()), ("bad name".into(), "x".into())],
            dir: Some("/srv/app one".into()),
            x11: true,
            sound: true,
            waypipe: "-c zstd=3 $(reboot) --video=h264".into(),
        };
        let forwarded = script("/tmp/insulr-0011223344556677", &program, false);
        assert!(forwarded.starts_with("insulr_run() {\n") && forwarded.ends_with("}\ninsulr_run\n"));
        assert!(forwarded.contains("export GH_TOKEN='it'\\''s'\n"));
        assert!(!forwarded.contains("bad name"));
        assert!(forwarded.contains("cd '/srv/app one' 2>/dev/null\n"));
        assert!(forwarded.contains("c='gitg --all '\\''a b'\\'''\n"));
        assert!(forwarded.contains("export PULSE_SERVER=\"unix:$d/pulse\"\n"));
        assert!(forwarded.contains(
            "waypipe -c zstd=3 '$(reboot)' --video=h264 $g -s \"$d/wp\" --display \"$d/wl\" $x server -- sh -lc \"$c\""
        ));
        assert!(forwarded.contains("[ ! -S \"$d/wp\" ] || [ ! -S \"$d/pulse\" ]"));
        let relayed = script("/tmp/insulr-0011223344556677", &Program { sound: false, x11: false, ..program }, true);
        assert!(relayed.ends_with("}\ninsulr_run\n"));
        assert!(relayed.contains("exec python3 -c ") && relayed.contains("exec perl -e "));
        assert!(relayed.contains("\"$d\" wp waypipe"));
        assert!(relayed.contains("g=-n; v=; for f in /etc/vulkan/icd.d/*.json"));
        assert!(relayed.contains("*) g=\"--drm-node $f\"; break ;;"));
        for options in ["--no-gpu", "-c lz4 -n", "--drm-node=/dev/dri/renderD129"] {
            let chosen = script(
                "/tmp/insulr-0011223344556677",
                &Program { waypipe: options.into(), ..Program::default() },
                true,
            );
            assert!(chosen.contains("\ng=\n") && !chosen.contains("renderD*"), "{options}");
        }
        assert!(!relayed.contains("--xwls") && !relayed.contains("PULSE_SERVER"));
        // sh takes both
        for script in [&forwarded, &relayed] {
            let checked = std::process::Command::new("sh").args(["-n", "-c", script]).status().unwrap();
            assert!(checked.success());
        }
    }

    #[test]
    fn what_the_script_says_is_read_back() {
        assert_eq!(Refused::parse("insulr:error waypipe\n"), Some(Refused::Waypipe));
        assert_eq!(Refused::parse("insulr:error relay"), Some(Refused::Relay));
        assert_eq!(Refused::parse("insulr:ready"), None);
        assert_eq!(Refused::parse("insulr:error something else"), None);
        assert!(Refused::Waypipe.text("devbox").contains("devbox"));
    }

    #[test]
    fn waypipe_options_are_words() {
        for end in [End::Here, End::There] {
            assert_eq!(waypipe_options(" -c zstd=7  --video=h264,hw ", end), ["-c", "zstd=7", "--video=h264,hw"]);
            assert!(waypipe_options("  ", end).is_empty());
        }
        // what only one end takes goes to that end
        let options = "-n --drm-node /dev/dri/renderD129 --secctx=dev.insulr -c lz4 --drm-node=/dev/dri/x --secctx y";
        assert_eq!(waypipe_options(options, End::Here), ["-n", "--secctx=dev.insulr", "-c", "lz4", "--secctx", "y"]);
        assert_eq!(
            waypipe_options(options, End::There),
            ["-n", "--drm-node", "/dev/dri/renderD129", "-c", "lz4", "--drm-node=/dev/dri/x"]
        );
    }

    #[test]
    fn directories_differ() {
        let (a, b) = (directory(), directory());
        assert!(a.starts_with("/tmp/insulr-") && a.len() == "/tmp/insulr-".len() + 16);
        assert_ne!(a, b);
    }

    #[test]
    fn applications_come_from_desktop_files() {
        let output = "\
#insulr-desktop org.gnome.gitg.desktop
[Desktop Entry]
Name=gitg
Exec=gitg --no-wd %U
Icon=org.gnome.gitg
Type=Application
[Desktop Action new-window]
Name=New Window
Exec=gitg --standalone
#insulr-desktop htop.desktop
[Desktop Entry]
Type=Application
Name=Htop
Exec=htop
Terminal=true
#insulr-desktop hidden.desktop
[Desktop Entry]
Name=Hidden
Exec=hidden
NoDisplay=true
#insulr-desktop org.gnome.gitg.desktop
[Desktop Entry]
Name=gitg from elsewhere
Exec=other-gitg
#insulr-desktop link.desktop
[Desktop Entry]
Type=Link
Name=A link
Exec=xdg-open https://example.com
#insulr-desktop firefox.desktop
[Desktop Entry]
Name=Firefox
Exec=/usr/lib/firefox/firefox --name 100%% %u
#insulr-desktop flat.desktop
[Desktop Entry]
Name=Flat
Exec=flatpak run --command=flat org.flat.Flat @@u %U @@
#insulr-has firefox
#insulr-has waypipe
";
        let apps = apps(output);
        let listed: Vec<(&str, &str, &str)> =
            apps.iter().map(|a| (a.name.as_str(), a.command.as_str(), a.icon.as_str())).collect();
        assert_eq!(
            listed,
            [
                ("Firefox", "/usr/lib/firefox/firefox --name 100%", ""),
                ("Flat", "flatpak run --command=flat org.flat.Flat", ""),
                ("gitg", "gitg --no-wd", "org.gnome.gitg"),
            ]
        );
        assert_eq!(installed(output), ["firefox", "waypipe"]);
        assert!(super::apps("").is_empty() && installed("").is_empty());
    }

    #[test]
    fn the_applications_script_runs_here() {
        let script = apps_script(&["sh".into(), "no-such-program-here".into(), "it's".into()]);
        let run = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
        assert!(run.status.success());
        let output = String::from_utf8_lossy(&run.stdout);
        assert_eq!(installed(&output).iter().filter(|p| *p != "waypipe").collect::<Vec<_>>(), ["sh"]);
    }
}
