//! `insulr host`: the links to other machines' insulrd (see
//! `insulr_core::hosts`), and `--host`, which sends a command through one
//! in place of to the insulrd of this machine.

use std::fs::File;
use std::io::IsTerminal;
use std::process::{ExitCode, Stdio};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use clap::CommandFactory;
use insulr_core::api::NotRunning;
use insulr_core::child::Starts;
use insulr_core::hosts::{self, Asks, Host, State};
use insulr_core::printed::{Stdout, Table};
use insulr_core::{limited, paths, terminals};
use serde_json::json;

use crate::cli::{
    Agent, AgentCmd, Cli, Cmd, HostCmd, JsonList, Layout, LayoutCmd, TerminalArgs, TerminalCmd, Workspace, WorkspaceCmd,
};
use crate::programs;

/// The host this command goes to, when it goes to one.
static CURRENT: OnceLock<Host> = OnceLock::new();

/// The host this command goes to, in place of this machine's insulrd.
pub fn current() -> Option<&'static Host> {
    CURRENT.get()
}

/// What `e` says, for the command line. A host's insulrd that doesn't know
/// what was asked is upgraded there rather than restarted, and one newer
/// than this Insulr has it upgraded here, so the refusal that says so says
/// how. When insulrd isn't running, it says what starts it.
pub fn said(e: &anyhow::Error) -> String {
    said_of(e, current())
}

/// What `e` says of the insulrd of `host`, or with `None` of this
/// machine's.
fn said_of(e: &anyhow::Error, host: Option<&Host>) -> String {
    match host {
        Some(host) => insulr_core::api::said_of_host(e, &host.name, &host.destination),
        None => match NotRunning::of(e) {
            Some(insulrd) => format!("{e:#}{}", starts(insulrd, crate::app::desktop())),
            None => format!("{e:#}"),
        },
    }
}

/// What starts `insulrd`, which isn't running, after what says so: Insulr
/// too, where there's a `desktop` for it to open on. One that isn't this
/// machine's own isn't for this machine to start, so it's only said where
/// it was named.
fn starts(insulrd: &NotRunning, desktop: bool) -> String {
    match insulrd.is_own() {
        true if desktop => "; insulr daemon start starts it, and so does Insulr as it opens".into(),
        true => "; insulr daemon start starts it".into(),
        false if paths::named_daemon_socket().as_ref() == Some(&insulrd.at) => {
            format!(", which {} names", paths::SOCKET_VAR)
        }
        false => String::new(),
    }
}

/// Where a command goes when a host is named.
enum Goes {
    /// To the host's insulrd, whose link has to be up.
    There,
    /// To the host's insulrd, once `attach` has made its link.
    Attaches,
    /// Nowhere: it's about this machine whatever `INSULR_HOST` says, and
    /// `--host` with it is a mistake.
    Here(&'static str),
    /// Nowhere, and it says so with a host named either way: it would
    /// read or change this machine's files or service while seeming to act
    /// on the host's.
    OnlyHere(&'static str),
}

fn goes(command: Option<&Cmd>) -> Goes {
    match command {
        Some(Cmd::Host(_)) => Goes::Here("insulr host names its host itself"),
        Some(Cmd::Script(_)) => Goes::Here("insulr script runs on this machine"),
        Some(Cmd::Generate { .. } | Cmd::Help { .. }) => Goes::Here("it writes about insulr itself"),
        Some(Cmd::Agent(Agent { command: AgentCmd::Guide { .. } })) => Goes::Here("the guide is insulr's own"),
        Some(Cmd::Daemon(_)) => Goes::OnlyHere(
            "insulr daemon is about the insulrd of this machine; insulr host install sets one up on a host",
        ),
        Some(Cmd::Connection(_)) => Goes::OnlyHere("insulr connection reads and changes this machine's connections"),
        Some(Cmd::Layout(Layout { command: None | Some(LayoutCmd::List(_)), .. })) => {
            Goes::OnlyHere("insulr layout list reads this machine's layout files")
        }
        Some(Cmd::Workspace(Workspace { command: Some(WorkspaceCmd::Shell(_)), .. })) => Goes::OnlyHere(
            "insulr workspace shell starts a shell on this machine; insulr terminal attach --host starts one there",
        ),
        Some(Cmd::Terminal(TerminalArgs { command: Some(TerminalCmd::Attach(_)), .. })) => Goes::Attaches,
        _ => Goes::There,
    }
}

/// Points this command at the host `--host` named, or `INSULR_HOST`: from
/// here on insulrd's socket is that host's forwarded one. A command that
/// can't go to a host says so instead, and one for a host whose link is
/// down says how to make it, unless it makes the link itself.
pub fn resolve(flag: Option<&str>, command: Option<&Cmd>) -> Result<()> {
    let variable = std::env::var(hosts::HOST_VAR).ok().filter(|name| !name.is_empty());
    let Some(named) = flag.map(String::from).or(variable) else { return Ok(()) };
    let goes = goes(command);
    match (&goes, flag) {
        (Goes::Here(_), None) => return Ok(()),
        (Goes::Here(why), Some(_)) => bail!("{why}, so --host doesn't go with it"),
        (Goes::OnlyHere(why), Some(_)) => bail!("{why}. Run it without --host"),
        (Goes::OnlyHere(why), None) => {
            bail!("{why}. Run it with {} unset, which names {named}", hosts::HOST_VAR)
        }
        (Goes::There | Goes::Attaches, _) => {}
    }
    let host = Host::named(&named)?;
    // SAFETY: before anything else of this process starts, so nothing
    // reads the environment meanwhile.
    unsafe { std::env::set_var(paths::SOCKET_VAR, host.socket()) };
    if matches!(goes, Goes::There) && host.answers().is_none() {
        return Err(host.no_link());
    }
    let _ = CURRENT.set(host);
    Ok(())
}

/// For a shell asking what to complete: the host the command line names
/// with `--host`, or else `INSULR_HOST`, is the one whose terminals,
/// workspaces and profiles are offered.
pub fn for_completion() {
    let args: Vec<String> = std::env::args_os().filter_map(|arg| arg.into_string().ok()).collect();
    let Some(named) = completed_host(&args).or_else(|| std::env::var(hosts::HOST_VAR).ok()) else { return };
    if named.is_empty() {
        return;
    }
    if let Ok(host) = Host::named(&named) {
        // SAFETY: as in `choose`, before anything else starts.
        unsafe { std::env::set_var(paths::SOCKET_VAR, host.socket()) };
        let _ = CURRENT.set(host);
    }
}

/// The host that the command line being completed names with `--host`:
/// `args` are this program's, with that command line after the first `--`,
/// and a further `--` in it starts the words of a command to run.
fn completed_host(args: &[String]) -> Option<String> {
    let line: Vec<&str> =
        args.iter().skip_while(|arg| *arg != "--").skip(1).take_while(|arg| *arg != "--").map(String::as_str).collect();
    line.iter().enumerate().find_map(|(i, word)| match word.strip_prefix("--host=") {
        Some(named) => Some(named.to_string()),
        None if *word == "--host" => line.get(i + 1).map(|named| named.to_string()),
        None => None,
    })
}

/// The command line with a `--host` that comes before the command moved
/// behind it, where the commands take it: `insulr --host devbox terminal
/// list` reads as `insulr terminal list --host devbox`.
pub fn after_the_command(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let first = args.get(1).and_then(|arg| arg.to_str());
    let taken = match first {
        Some("--host") if args.len() > 2 => 2,
        Some(arg) if arg.starts_with("--host=") => 1,
        _ => return args,
    };
    let host: Vec<_> = args.drain(1..1 + taken).collect();
    // Right behind the command's own words: further on may be a command to
    // run, whose words are left as they are.
    let (root, mut at) = (Cli::command(), 1);
    let mut command = &root;
    while let Some(next) = args.get(at).and_then(|word| command.find_subcommand(word)) {
        (command, at) = (next, at + 1);
    }
    // A mistyped command stays first, where it's looked for.
    if at == 1 && args.get(1).is_some_and(|word| !word.as_encoded_bytes().starts_with(b"-")) {
        at = 2;
    }
    args.splice(at..at, host);
    args
}

/// `insulr host` and its commands.
pub fn run(command: Option<HostCmd>, list: JsonList) -> Result<ExitCode> {
    match command.unwrap_or(HostCmd::List(list)) {
        HostCmd::List(list) => self::list(list.json)?,
        HostCmd::Connect { destination, name } => {
            let host = match name {
                Some(name) => Host::new(&destination, Some(&name))?,
                None => Host::named(&destination)?,
            };
            bring_up(&host)?;
        }
        HostCmd::Disconnect { name } => {
            let host = Host::named(&name)?;
            match host.disconnect(&mut |step| println!("{step}"))? {
                true => println!("Disconnected from {}. Its terminals keep running.", host.name),
                false => println!("There was no link to {}.", host.name),
            }
        }
        HostCmd::Forget { name } => {
            let host = Host::named(&name)?;
            let linked = host.disconnect(&mut |step| println!("{step}"))?;
            match host.forget() || linked {
                true => println!("Forgot {}.", host.name),
                false => bail!("no host {name}; insulr host list shows them"),
            }
        }
        HostCmd::Install { destination } => install(&Host::named(&destination)?)?,
        HostCmd::Open { name } => open(&Host::named(&name)?)?,
    }
    Ok(ExitCode::SUCCESS)
}

/// `insulr host open`: brings `host`'s link up from this terminal when it's
/// down, then starts an Insulr whose insulrd is the one there, apart from
/// this terminal and this machine's Insulr. That Insulr knows it by
/// `INSULR_HOST`, and reaches it at the socket `INSULR_SOCKET` names.
fn open(host: &Host) -> Result<()> {
    if !["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty())) {
        bail!("there's no desktop here to open Insulr on: neither WAYLAND_DISPLAY nor DISPLAY is set");
    }
    if host.answers().is_none() {
        bring_up(host)?;
    }
    let app = crate::app::path();
    let mut command = std::process::Command::new(&app);
    command.env(paths::SOCKET_VAR, host.socket()).env(hosts::HOST_VAR, &host.name);
    // What names a pane, a terminal or a workspace of the Insulr this may
    // run in is this machine's, not the host's.
    for var in ["INSULR_PANE", "INSULR_TERMINAL", terminals::TOKEN_VAR, "INSULR_WORKSPACE", "INSULR_APP_ID"] {
        command.env_remove(var);
    }
    // Its log goes where this one's does, but not to a terminal, which may
    // close before it does.
    let log = match std::io::stderr().is_terminal() {
        true => Stdio::null(),
        false => Stdio::inherit(),
    };
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    command.own_session();
    match command.spawn() {
        Ok(_) => {
            eprintln!("Opening Insulr on {}", host.name);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("insulr-app isn't installed here, and insulr host open needs it")
        }
        Err(e) => bail!("can't run {}: {e}", app.display()),
    }
}

/// Brings `host`'s link up from this terminal, saying each step on a line,
/// and what's at each end once it's up. ssh asks here when this terminal
/// can answer.
pub fn bring_up(host: &Host) -> Result<hosts::Link> {
    let asks = if std::io::stdin().is_terminal() { Asks::Here } else { Asks::Never };
    let link = host.connect(asks, &mut |step| eprintln!("{step}"))?;
    say_lacking(host, &link);
    let here = env!("CARGO_PKG_VERSION");
    let machine = match link.record.host.as_str() {
        "" => String::new(),
        machine => format!(" ({machine})"),
    };
    let there = &link.record.version;
    match link.already {
        true => eprintln!("{} is linked already{machine}: insulrd {there} there, insulr {here} here", host.name),
        false => eprintln!("Linked to {}{machine}: insulrd {there} there, insulr {here} here", host.name),
    }
    if !link.already {
        match link.record.agent {
            true => eprintln!("The login's ssh agent reaches the terminals there."),
            false => eprintln!("No ssh agent came with the login, so the terminals there have none."),
        }
    }
    Ok(link)
}

/// Brings `host`'s link up for a pane that shows a terminal there, from
/// its terminal, where ssh asks what it needs. Of the steps it says only
/// what it waits for, as a note, and that the insulrd there is older:
/// the pane is for what runs there.
pub fn bring_up_in_pane(host: &Host) -> Result<hosts::Link> {
    let link = host.connect(Asks::Here, &mut pane_step)?;
    say_lacking(host, &link);
    Ok(link)
}

/// What a pane says of `step`, a step of bringing its link up: a note
/// while it waits, and nothing of the others.
pub fn pane_step(step: &hosts::Step) {
    if step.waits {
        eprintln!("\x1b[2m[{step}.]\x1b[0m");
    }
}

/// Says when the insulrd at the other end of `link` is older than this
/// insulr, and what of it fails.
fn say_lacking(host: &Host, link: &hosts::Link) {
    if !link.lacking.is_empty() {
        eprintln!(
            "The insulrd there is older and doesn't know: {}. What needs them fails until it's upgraded: insulr host install {}",
            link.lacking.join(", "),
            host.destination
        );
    }
}

/// `insulr host list`: each host that was connected to, what ssh calls it,
/// what it calls itself, its insulrd's version, and how much of its link
/// is up.
fn list(json: bool) -> Result<()> {
    let hosts = hosts::list();
    let stdout = Stdout::here();
    if json {
        let hosts: Vec<_> = hosts
            .iter()
            .map(|listed| {
                let host = Host { name: listed.record.name.clone(), destination: listed.record.destination.clone() };
                json!({
                    "name": listed.record.name,
                    "destination": listed.record.destination,
                    "machine": listed.record.host,
                    "version": listed.record.version,
                    "link": listed.state.name(),
                    "up": listed.state == State::Up,
                    "agent": listed.record.agent,
                    "since": listed.record.since,
                    "socket": host.socket(),
                })
            })
            .collect();
        print!("{}", stdout.json(&hosts));
        return Ok(());
    }
    let mut table = Table::new(&["NAME", "DESTINATION", "MACHINE", "INSULRD", "LINK"]);
    for listed in hosts {
        let record = listed.record;
        table.row([record.name, record.destination, record.host, record.version, listed.state.name().to_string()]);
    }
    print!("{}", stdout.table(&table));
    Ok(())
}

/// What the host's login shell is given to run `script` with sh, whichever
/// shell it is. The script has no single quote in it.
fn sh(script: &str) -> String {
    debug_assert!(!script.contains('\''));
    format!("sh -c '{script}'")
}

/// The most a step of an install prints there. Each says a few lines.
const STEP_SAYS: usize = 1 << 20;

/// Runs `script` with sh on `host`, over its ssh connection, and gives
/// whether it succeeded and what it printed, both streams together.
fn there(host: &Host, script: &str) -> Result<(bool, String)> {
    let mut ssh = host.over_ssh(&sh(script));
    let said = limited::output(ssh.stdin(Stdio::null()), STEP_SAYS).context("running ssh")?;
    let mut text = String::from_utf8_lossy(&said.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&said.stderr));
    Ok((said.status.success(), text.trim().to_string()))
}

/// This machine's system and processor, as `uname -sm` prints them.
fn system() -> String {
    let name = rustix::system::uname();
    format!("{} {}", name.sysname().to_string_lossy(), name.machine().to_string_lossy())
}

/// What a host said when the programs built here didn't run there. Its C
/// library's loader names each version it lacks, the newest last, and those
/// of weak symbols too, which don't stop them: the newest of the others is
/// what to say.
fn what_stops_them(said: &str) -> String {
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    match lines.iter().rfind(|line| line.contains("version `") && !line.contains("weak version")) {
        Some(line) => line.to_string(),
        None => lines.join("; "),
    }
}

/// `insulr host install`: puts `insulr` and `insulrd` in `~/.local/bin`
/// on `host`, over one ssh connection, and sets insulrd up there as far as
/// that machine allows without root. The programs are the first of these
/// that run there (see `programs`): this machine's own, on one with the
/// same processor; the static ones for its processor built here; a
/// release's, fetched from insulr.dev. Each step is a line.
pub fn install(host: &Host) -> Result<()> {
    let here = std::env::current_exe().context("finding this insulr")?;
    let here = here.parent().context("finding this insulr")?;
    let name = &host.destination;
    let mut say = |step: &hosts::Step| println!("{step}");
    let asks = if std::io::stdin().is_terminal() { Asks::Here } else { Asks::Never };
    let _lock = host.lock(&mut say)?;
    host.master(asks, &mut say)?;

    let (found, far) = there(host, "uname -sm")?;
    if !found {
        bail!("{name} doesn't say what it runs: {far}");
    }
    let near = system();
    let machine = match far.split_once(' ') {
        Some(("Linux", machine)) => machine.trim(),
        _ => bail!("{name} runs {far}, and Insulr runs on Linux alone"),
    };
    match far == near {
        true => println!("{name} runs {far}, as this machine does"),
        false => println!("{name} runs {far}, and this machine {near}"),
    }

    // Each in turn until one runs there; what didn't, and why, for the
    // error when none does.
    let mut said = None;
    let mut why_not: Vec<String> = Vec::new();
    if far == near && programs::has_both(here) {
        let own = programs::Found { dir: here.to_path_buf(), what: "this machine's programs".into() };
        match send(host, &own)? {
            Ok(versions) => said = Some(versions),
            Err(why) => {
                println!("This machine's programs don't run there: {why}");
                why_not.push(format!("this machine's programs don't run there ({why})"));
            }
        }
    }
    if said.is_none()
        && let Some(built) = programs::built(here, machine)
    {
        match send(host, &built)? {
            Ok(versions) => said = Some(versions),
            Err(why) => why_not.push(format!("{} don't run there ({why})", built.what)),
        }
    }
    if said.is_none() && insulr_core::RELEASE && programs::target(machine).is_some() {
        let cache = paths::cache_dir().join("hosts");
        match programs::fetched(env!("CARGO_PKG_VERSION"), machine, &cache, &mut |step| println!("{step}")) {
            Ok(fetched) => match send(host, &fetched)? {
                Ok(versions) => said = Some(versions),
                Err(why) => why_not.push(format!("{} don't run there ({why})", fetched.what)),
            },
            Err(e) => why_not.push(format!("{e:#}")),
        }
    }
    let Some(said) = said else {
        let why = match why_not.is_empty() {
            true => format!("there are no programs for {machine} here"),
            false => why_not.join("; "),
        };
        bail!(
            "Insulr couldn't put programs that run there on {name}: {why}. Nothing there was changed. {}.",
            programs::how_to_build(machine)
        );
    };
    let mut versions = said.lines();
    println!("{} runs there", versions.next().unwrap_or("insulr"));
    let (managed, _) = there(host, insulr_core::units::MANAGED)?;
    if let Some(running) = versions.next().and_then(|line| running(line, managed)) {
        println!("{running}");
    }
    if managed {
        println!("systemd runs your services there: installing insulrd's");
        let (installed, said) = there(host, "\"$HOME/.local/bin/insulr\" daemon install 2>&1")?;
        for line in said.lines() {
            println!("  {line}");
        }
        if !installed {
            bail!("insulr daemon install failed on {name}");
        }
        let (_, why) = there(host, "loginctl enable-linger 2>&1")?;
        let (_, lingers) = there(host, "loginctl show-user \"$(id -un)\" --property=Linger --value 2>/dev/null")?;
        match lingers.trim() == "yes" {
            true => println!("Lingering is on there: insulrd and its terminals outlive your last login"),
            false => {
                let why = why.lines().next().map(|why| format!(" ({})", why.trim())).unwrap_or_default();
                println!(
                    "Lingering couldn't be turned on there{why}: the terminals there end when your last login does. sudo loginctl enable-linger \"$USER\" there turns it on"
                );
            }
        }
    } else if !there(host, "systemctl --user show-environment >/dev/null 2>&1")?.0 {
        println!(
            "No systemd there runs your services: insulrd starts when a link first needs it, and runs until its terminals have ended"
        );
    } else {
        // An enabled socket would take what a link connects, for a service
        // that opens no terminal.
        let (enabled, _) = there(
            host,
            "systemctl --user is-enabled --quiet insulrd.socket 2>/dev/null || systemctl --user is-active --quiet insulrd.socket",
        )?;
        if enabled {
            let (off, why) = there(host, "systemctl --user disable --now insulrd.socket 2>&1")?;
            match off {
                true => println!(
                    "insulrd.socket was enabled there, for a service that can't open terminals without the session bus: turned it off"
                ),
                false => bail!(
                    "insulrd.socket is enabled on {name}, for a service that can't open terminals without the session bus, and turning it off failed: {why}"
                ),
            }
        }
        println!(
            "systemd's user manager isn't on a session bus there, which insulrd.service needs: insulrd starts when a link first needs it, and runs until its terminals have ended. To have the service, {} there, then run insulr host install {name} again",
            insulr_core::units::BUS_WANTED
        );
    }
    println!("Installed. insulr host connect {name} links to it.");
    Ok(())
}

/// Whether `version` is newer than this insulr's.
fn newer(version: &str) -> bool {
    insulr_core::api::compare_versions(version, env!("CARGO_PKG_VERSION")).is_gt()
}

/// What's said of the insulr that was on a host, which said `had` of its
/// version, once this one is in its place: nothing unless it was newer.
fn replaced(had: &str) -> Option<String> {
    let version = had.lines().find_map(|line| line.strip_prefix("insulr "))?.split_whitespace().next()?;
    let ours = env!("CARGO_PKG_VERSION");
    newer(version).then(|| format!("insulr {version} was there, which is newer: {ours} has taken its place"))
}

/// What's said of the insulrd that runs on a host, as `line` of `insulr
/// --version` has it, when it's another version than the one put there.
/// Where it's `managed`, installing the service says what becomes of it,
/// but not that it was newer.
fn running(line: &str, managed: bool) -> Option<String> {
    let running = line.strip_prefix("insulrd ")?.trim();
    let ours = env!("CARGO_PKG_VERSION");
    let next = match (newer(running), managed) {
        (true, true) => {
            return Some(format!("insulrd {running} runs there, which is newer: {ours} is taking its place"));
        }
        (true, false) => "older",
        (false, false) if running != ours => "new",
        _ => return None,
    };
    Some(format!(
        "insulrd {running} still runs there, and keeps its terminals. The {next} one takes over when it next starts."
    ))
}

/// Copies `found`'s programs to `~/.local/bin` on `host` and tries them
/// there, before they take the place of what's there, so that a machine
/// they don't run on keeps the ones it has. `Ok` with what `insulr
/// --version` said there once they're in place, or with why they don't
/// run there, as that machine said it.
fn send(host: &Host, found: &programs::Found) -> Result<std::result::Result<String, String>> {
    let name = &host.destination;
    println!("Copying {} to ~/.local/bin on {name}", found.what);
    for program in programs::PROGRAMS {
        let script = format!(
            "mkdir -p \"$HOME/.local/bin\" && cat > \"$HOME/.local/bin/{program}.new\" && chmod +x \"$HOME/.local/bin/{program}.new\""
        );
        let mut ssh = host.over_ssh(&sh(&script));
        ssh.stdin(File::open(found.dir.join(program))?);
        let copied = limited::output(&mut ssh, STEP_SAYS).context("running ssh")?;
        if !copied.status.success() {
            let why = String::from_utf8_lossy(&copied.stderr);
            bail!("couldn't copy {program} to {name}: {}", why.trim());
        }
    }
    let (runs, said) =
        there(host, "\"$HOME/.local/bin/insulr.new\" --version && \"$HOME/.local/bin/insulrd.new\" --help >/dev/null")?;
    if !runs {
        let _ = there(host, "rm -f \"$HOME/.local/bin/insulr.new\" \"$HOME/.local/bin/insulrd.new\"");
        return Ok(Err(what_stops_them(&said)));
    }
    // Nothing there, or one that doesn't run, has no version to lose.
    let (_, had) = there(host, "\"$HOME/.local/bin/insulr\" --version 2>/dev/null")?;
    let (moved, why) = there(
        host,
        "mv \"$HOME/.local/bin/insulr.new\" \"$HOME/.local/bin/insulr\" && mv \"$HOME/.local/bin/insulrd.new\" \"$HOME/.local/bin/insulrd\"",
    )?;
    if !moved {
        bail!("couldn't put the programs in place on {name}: {why}");
    }
    if let Some(replaced) = replaced(&had) {
        println!("{replaced}");
    }
    Ok(Ok(said))
}

#[cfg(test)]
mod tests {
    use insulr_core::api::{Refused, code};

    use super::*;

    fn moved(line: &str) -> String {
        let args = line.split(' ').map(std::ffi::OsString::from).collect();
        after_the_command(args).into_iter().map(|arg| arg.into_string().unwrap()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn an_install_says_when_a_newer_version_was_there() {
        let ours = env!("CARGO_PKG_VERSION");
        let newer = Some(format!("insulr 999.0.0 was there, which is newer: {ours} has taken its place"));
        assert_eq!(replaced("insulr 999.0.0\ninsulrd 0.0.1"), newer);
        assert_eq!(replaced("Welcome!\ninsulr 999.0.0 (development build)"), newer);
        assert_eq!(replaced(&format!("insulr {ours}\ninsulrd 999.0.0")), None);
        assert_eq!(replaced(&format!("insulr {ours} (development build)")), None);
        assert_eq!(replaced("insulr 0.0.1"), None);
        // none there, or one for another processor
        assert_eq!(replaced(""), None);
        assert_eq!(replaced("sh: 1: /home/me/.local/bin/insulr: Exec format error"), None);

        let keeps =
            |next| format!("still runs there, and keeps its terminals. The {next} one takes over when it next starts.");
        assert_eq!(running("insulrd 999.0.0", false), Some(format!("insulrd 999.0.0 {}", keeps("older"))));
        assert_eq!(running("insulrd 0.0.1", false), Some(format!("insulrd 0.0.1 {}", keeps("new"))));
        let replaced = format!("insulrd 999.0.0 runs there, which is newer: {ours} is taking its place");
        assert_eq!(running("insulrd 999.0.0", true), Some(replaced));
        assert_eq!(running("insulrd 0.0.1", true), None);
        for managed in [true, false] {
            assert_eq!(running(&format!("insulrd {ours}"), managed), None);
            assert_eq!(running("insulrd, Insulr's daemon, isn't running (nothing answers at /run/x)", managed), None);
        }
    }

    #[test]
    fn a_host_before_the_command_goes_after_it() {
        assert_eq!(moved("insulr --host devbox terminal list"), "insulr terminal list --host devbox");
        assert_eq!(moved("insulr --host=devbox terminal list --json"), "insulr terminal list --host=devbox --json");
        assert_eq!(
            moved("insulr --host devbox terminal attach t1 -- bash -l"),
            "insulr terminal attach --host devbox t1 -- bash -l"
        );
        assert_eq!(moved("insulr --host devbox open terminal make"), "insulr open terminal --host devbox make");
        assert_eq!(moved("insulr --host devbox termnal list"), "insulr termnal --host devbox list");
        assert_eq!(moved("insulr --host devbox"), "insulr --host devbox");
        for same in ["insulr terminal list --host devbox", "insulr", "insulr --host", "insulr -- ssh --host x"] {
            assert_eq!(moved(same), same);
        }
    }

    #[test]
    fn completing_a_command_for_a_host_asks_that_host() {
        let host = |line: &str| completed_host(&line.split(' ').map(String::from).collect::<Vec<_>>());
        assert_eq!(host("insulr -- insulr terminal attach --host devbox ").as_deref(), Some("devbox"));
        assert_eq!(host("insulr -- insulr --host=build terminal read --pane ").as_deref(), Some("build"));
        assert_eq!(host("insulr -- insulr terminal attach --host").as_deref(), None);
        assert_eq!(host("insulr -- insulr terminal attach t1 -- ssh --host other").as_deref(), None);
        assert_eq!(host("insulr --host devbox").as_deref(), None);
    }

    #[test]
    fn what_stops_the_programs_on_a_host_is_said_once() {
        let loader = "/home/dev/.local/bin/insulr.new: /lib64/libc.so.6: weak version `GLIBC_2.29' not found (required by /home/dev/.local/bin/insulr.new)
/home/dev/.local/bin/insulr.new: /lib64/libc.so.6: version `GLIBC_2.33' not found (required by /home/dev/.local/bin/insulr.new)
/home/dev/.local/bin/insulr.new: /lib64/libc.so.6: version `GLIBC_2.34' not found (required by /home/dev/.local/bin/insulr.new)
/home/dev/.local/bin/insulr.new: /lib64/libc.so.6: weak version `GLIBC_2.39' not found (required by /home/dev/.local/bin/insulr.new)
";
        assert_eq!(
            what_stops_them(loader),
            "/home/dev/.local/bin/insulr.new: /lib64/libc.so.6: version `GLIBC_2.34' not found (required by /home/dev/.local/bin/insulr.new)"
        );
        let other = "sh: 1: /home/dev/.local/bin/insulr.new: Exec format error\n\n";
        assert_eq!(what_stops_them(other), "sh: 1: /home/dev/.local/bin/insulr.new: Exec format error");
    }

    #[test]
    fn the_far_scripts_are_one_word_for_any_shell() {
        assert_eq!(sh("uname -sm"), "sh -c 'uname -sm'");
        assert_eq!(system().split(' ').count(), 2);
    }

    #[test]
    fn a_hosts_insulrd_too_old_for_a_command_is_upgraded_there() {
        let e = anyhow::Error::from(Refused::read(code::UNKNOWN_REQUEST.into(), "bad request".into()))
            .context("reading terminal a1");
        let here = said_of(&e, None);
        assert_eq!(here, format!("reading terminal a1: {}", insulr_core::api::TOO_OLD));
        let host = Host { name: "devbox".into(), destination: "me@devbox".into() };
        let there = said_of(&e, Some(&host));
        assert!(there.starts_with("reading terminal a1: the insulrd of devbox is older than this Insulr"), "{there}");
        assert!(there.ends_with("upgrade it with insulr host install me@devbox"), "{there}");
        let other = anyhow::anyhow!("no terminal a1");
        assert_eq!(said_of(&other, Some(&host)), "no terminal a1");
    }

    #[test]
    fn an_insulrd_that_isnt_running_says_what_starts_it() {
        let own = NotRunning { at: paths::own_daemon_socket() };
        assert_eq!(starts(&own, false), "; insulr daemon start starts it");
        assert_eq!(starts(&own, true), "; insulr daemon start starts it, and so does Insulr as it opens");
        // Another's isn't started from here.
        let at = std::path::PathBuf::from("/run/other/sock");
        assert_eq!(starts(&NotRunning { at: at.clone() }, true), "");
        let host = Host::new("dev@build", Some("build")).unwrap();
        let e = anyhow::Error::from(NotRunning { at }).context("Insulr can't be asked");
        assert_eq!(
            said_of(&e, Some(&host)),
            "Insulr can't be asked: no link to build; `insulr host connect dev@build` makes one"
        );
    }
}
