//! insulr: Insulr's command line. It talks only to insulrd: insulrd
//! answers most commands itself, so they work with no window open and
//! where only insulr and insulrd are installed, and hands those for what
//! the window shows to the Insulr that's open (see `app`).

// First, for the others to have its macros.
#[macro_use]
mod print;

mod app;
mod attach;
mod cli;
mod complete;
mod control;
mod events;
mod generate;
mod guide;
mod help;
mod host;
mod kept;
mod link;
mod programs;
mod reconnect;
mod remote;
mod service;
mod target;
mod workspaces;

use std::io::Read as _;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser};
use insulr_core::api::{Client, NoAnswer, NotRunning, Request};
use insulr_core::asked::Asked;
use insulr_core::printed::{Stdout, Table};
use insulr_core::report;

use crate::cli::{
    Agent, AgentCmd, AppArgs, AppCmd, Attach, Cli, Cmd, Connection, ConnectionCmd, Daemon, DaemonCmd, EventArgs,
    EventCmd, EventWait, Events, Layout, LayoutCmd, Log, Read, Script, ScriptCmd, Send, TerminalArgs, TerminalCmd,
    Wait,
};

fn main() -> ExitCode {
    // Exit quietly when piped into `head` and friends instead of panicking.
    insulr_core::signals::restore(insulr_core::signals::Signal::PIPE);
    insulr_core::crash::install("insulr", |_| {});
    let mut words = std::env::args_os();
    if words.next().is_some_and(|name| reconnect::is_ssh(&name)) {
        let Err(e) = reconnect::ssh(words.collect());
        eprintln!("insulr: {e:#}");
        return ExitCode::FAILURE;
    }
    // A shell asking what to complete.
    if std::env::var_os(complete::VAR).is_some() {
        host::for_completion();
    }
    clap_complete::CompleteEnv::with_factory(Cli::command).var(complete::VAR).complete();
    let args = host::after_the_command(std::env::args_os().collect());
    if let Some(word) = args.get(1).and_then(|word| word.to_str()).filter(|word| !word.starts_with('-'))
        && let Some(mistake) = unknown(word)
    {
        eprintln!("insulr: {mistake}");
        return ExitCode::from(2);
    }
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        // The help, or a mistake. clap's own `exit` passes over help that
        // couldn't be written.
        Err(said) => {
            if let Err(e) = said.print()
                && !said.use_stderr()
            {
                insulr_core::printed::unwritten(&e);
            }
            return ExitCode::from(said.exit_code() as u8);
        }
    };
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("insulr: {}", host::said(&e));
            match NoAnswer::is_behind(&e) {
                true => ExitCode::from(control::exit::TIMED_OUT),
                false => ExitCode::FAILURE,
            }
        }
    }
}

/// What's wrong with `word` as the first word of a command line, when it
/// names no command: with no command, what follows is a terminal's options
/// and `--`, so a mistyped command would otherwise only be "unexpected".
fn unknown(word: &str) -> Option<String> {
    let command = Cli::command();
    let names: Vec<&str> =
        command.get_subcommands().flat_map(|c| std::iter::once(c.get_name()).chain(c.get_all_aliases())).collect();
    if names.contains(&word) {
        return None;
    }
    let visible = command.get_subcommands().filter(|c| !c.is_hide_set()).map(|c| c.get_name());
    let closest = visible.map(|name| (distance(word, name), name)).min().filter(|(d, _)| *d <= 2);
    Some(match closest {
        Some((_, name)) => format!("there's no command {word}; did you mean {name}? insulr --help lists them"),
        None => format!("there's no command {word}; insulr --help lists them, and insulr -- COMMAND runs one in a tab"),
    })
}

/// How many letters `a` and `b` differ by: insertions, deletions and
/// changes.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (last + usize::from(ca != *cb)).min(row[j] + 1).min(row[j + 1] + 1);
            last = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

fn run(cli: Cli) -> Result<ExitCode> {
    host::resolve(cli.host.as_deref(), cli.subcommand.as_ref())?;
    if cli.version {
        return version();
    }
    match cli.subcommand {
        Some(command) if !command.is_the_windows() => insulrd(command),
        subcommand => {
            let (json, open) = match &subcommand {
                Some(Cmd::Open(open)) => {
                    (open.json, app::Open { focus: open.focus(), labels: open.labels.iter().cloned().collect() })
                }
                _ => (false, app::Open::default()),
            };
            let cli = Cli { subcommand, ..cli };
            // What clap can't tell is wrong is a mistake in how it's run too.
            let mut asked = match cli.asked().expect("a command for the window") {
                Ok(asked) => asked,
                Err(mistake) => {
                    eprintln!("insulr: {mistake}");
                    return Ok(ExitCode::from(2));
                }
            };
            // Where following events picks up, as it is before the window
            // lists its panes: following from there misses no change since.
            if let Asked::Panes { cursor: Some(cursor), .. } = &mut asked {
                *cursor = events::cursor_now()?.to_string();
            }
            app::ask(&asked, json, &open)
        }
    }
}

/// The commands insulrd answers, or insulr itself.
fn insulrd(command: Cmd) -> Result<ExitCode> {
    match command {
        Cmd::Terminal(TerminalArgs { command, list }) => return terminal(command.unwrap_or(TerminalCmd::List(list))),
        Cmd::App(AppArgs { command, list }) => match command.unwrap_or(AppCmd::List(list)) {
            AppCmd::List(list) => list_apps(list.json)?,
            AppCmd::Close { id } => {
                Client::connect()?.call(&Request::CloseApp { id })?;
            }
        },
        Cmd::Event(EventArgs { command, list }) => match command.unwrap_or(EventCmd::List(list)) {
            EventCmd::List(Events { follow, json, kinds, after, workspace, fields }) => {
                let workspace = workspace.as_deref().map(workspaces::existing).transpose()?;
                events::run(events::Options { follow, json, kinds, after, workspace, matching: fields })?
            }
            EventCmd::Wait(EventWait { kind, pane, fields, after, timeout }) => {
                let terminal = pane.as_deref().map(|pane| target::terminal(Some(pane))).transpose()?;
                return events::wait(&kind, terminal.as_deref(), &fields, after, timeout);
            }
        },
        Cmd::Workspace(w) => workspaces::workspace(w.command, w.list)?,
        Cmd::Profile(p) => workspaces::profile(p.command, p.list.json)?,
        Cmd::Env(e) => workspaces::env(e.command, e.list)?,
        Cmd::Connection(Connection { command: Some(ConnectionCmd::Run { spec }), .. }) => {
            let spec = serde_json::from_str(&spec).context("reading what to run")?;
            return Ok(remote::run(spec));
        }
        Cmd::Connection(c) => workspaces::connection(c.command, c.list)?,
        Cmd::Layout(Layout { command: None, list }) => workspaces::list_layouts(list.json)?,
        Cmd::Layout(Layout { command: Some(LayoutCmd::List(list)), .. }) => workspaces::list_layouts(list.json)?,
        Cmd::Agent(Agent { command: AgentCmd::Guide { install, skill, yes } }) => guide::run(install, skill, yes)?,
        Cmd::Agent(Agent {
            command: AgentCmd::State { state, waiting_for, app, title, message, message_field, pane },
        }) => {
            // It never fails an agent's hook, so a pane it can't find is said
            // and passed over.
            let terminal = match pane.as_deref().map(|pane| target::terminal(Some(pane))) {
                Some(Ok(id)) => Some(id),
                Some(Err(e)) => {
                    eprintln!("insulr: {}", host::said(&e));
                    return Ok(ExitCode::SUCCESS);
                }
                None => None,
            };
            let said = control::Reported { state, waiting_for, app, title, message, message_field, terminal };
            return Ok(control::state(said));
        }
        Cmd::Daemon(Daemon { command: DaemonCmd::Install }) => service::install()?,
        Cmd::Daemon(Daemon { command: DaemonCmd::Start }) => match service::start()? {
            service::Started::Already => println!("insulrd runs already"),
            service::Started::Service(unit) => println!("Started {unit}; insulrd answers"),
            service::Started::Detached(log) => {
                println!("Started insulrd on its own; its log is {}", log.display());
                if insulr_core::units::unbussed() {
                    println!(
                        "Its service is installed, and can't run: systemd's user manager isn't on the session bus. To have the service, {}",
                        insulr_core::units::BUS_WANTED
                    );
                }
            }
        },
        Cmd::Daemon(Daemon { command: DaemonCmd::Restart }) => return service::restart(),
        Cmd::Host(host) => return host::run(host.command, host.list),
        Cmd::Script(Script { command: ScriptCmd::UsageReporter { machine } }) => {
            let report = if machine { report::Report::Lines } else { report::Report::Terminal };
            println!("#!/bin/sh\n{}", report::script(report));
        }
        Cmd::Script(Script { command: ScriptCmd::Link }) => return link::run(),
        Cmd::Generate { dir, shell_integration: false } => generate::write(&dir)?,
        Cmd::Generate { dir, shell_integration: true } => {
            let start = insulr_core::integration::write_to(&dir)
                .with_context(|| format!("writing the shell integration in {}", dir.display()))?;
            println!("{}", start.display());
        }
        Cmd::Help { command } => help(&command)?,
        other => unreachable!("the window answers {other:?}"),
    }
    Ok(ExitCode::SUCCESS)
}

/// `insulr terminal` and its commands that insulrd answers.
fn terminal(command: TerminalCmd) -> Result<ExitCode> {
    match command {
        TerminalCmd::List(list) => list_terminals(list.json, list.cursor)?,
        TerminalCmd::Read(Read { target, scrollback, last_command, with_command, follow, json }) => {
            let id = target::terminal(target.pane.as_deref())?;
            if follow {
                return control::follow(&id, json);
            }
            return control::read(&id, scrollback, last_command, with_command, json);
        }
        TerminalCmd::Send(send) => return self::send(send),
        TerminalCmd::Wait(wait) => return self::wait(wait),
        TerminalCmd::Log(Log { target, file, off }) => {
            let id = target::terminal(target.pane.as_deref())?;
            // The file is on the machine whose insulrd writes it, where
            // this directory means nothing.
            if let (Some(host), Some(file)) = (host::current(), file.as_ref().filter(|file| file.is_relative())) {
                bail!("{} is written on {}, so it needs a full path there", file.display(), host.name);
            }
            let path = file.map(|file| std::path::absolute(&file)).transpose()?;
            match Client::connect()?.call(&Request::Log { id, on: !off, path })? {
                insulr_core::api::Reply::Log { path: Some(path) } => println!("{}", path.display()),
                insulr_core::api::Reply::Log { path: None } => {}
                _ => bail!("insulrd doesn't log terminals: restart it to have it do so"),
            }
        }
        TerminalCmd::Attach(Attach {
            id,
            scrollback,
            leave_running,
            meta,
            in_pane,
            connection,
            here,
            reconnect,
            there,
            again,
            workspace,
            directory,
            take,
            command,
        }) => attach::run(attach::Options {
            id,
            command,
            meta,
            history: scrollback,
            pane: in_pane,
            connection,
            here,
            reconnect,
            there,
            again,
            workspace,
            leave_running,
            host: host::current().cloned(),
            directory,
            take,
        })?,
        TerminalCmd::Kill(target) => {
            // A pane that shows it closes with it, and when no pane does, or
            // Insulr isn't open, insulrd hangs it up.
            let id = target::terminal(target.pane.as_deref())?;
            if app::answer(&Asked::Close { pane: Some(id.clone()), yes: true, whole: false, within_ms: None }).is_err()
            {
                Client::connect()?.call(&Request::CloseTerminal { id })?;
            }
        }
        TerminalCmd::Paste(_) => unreachable!("the window answers this"),
    }
    Ok(ExitCode::SUCCESS)
}

/// `insulr help [COMMAND...]`, as `--help` after them.
fn help(words: &[String]) -> Result<()> {
    let mut command = Cli::command();
    command.build();
    if words.is_empty() {
        print!("{}", help::top().ansi());
        return Ok(());
    }
    let mut found = &mut command;
    for word in words {
        let name = found.get_name().to_string();
        found = found.find_subcommand_mut(word).with_context(|| format!("{name} has no command {word}"))?;
    }
    if let Err(e) = found.print_help() {
        insulr_core::printed::unwritten(&e);
    }
    Ok(())
}

/// `insulr --version`: this insulr's, and the insulrd's that runs.
fn version() -> Result<ExitCode> {
    println!("insulr {}", insulr_core::version());
    match Client::connect().and_then(|mut client| client.greeting()) {
        Ok(greeting) => {
            println!("insulrd {}", greeting.version);
            if let Some(panicked) = greeting.panicked {
                println!("{}", panicked.said_of_insulrd());
            }
        }
        Err(e) if NotRunning::of(&e).is_some() => println!("{}", host::said(&e)),
        Err(e) => println!("insulrd: {}", host::said(&e)),
    }
    Ok(ExitCode::SUCCESS)
}

/// `insulr terminal send`: text typed as keys, keys pressed, or a secret
/// pasted.
fn send(send: Send) -> Result<ExitCode> {
    let Send { target, text, keys, secret, paste, when_idle, wait, timeout, confirm } = send;
    let id = target::terminal(target.pane.as_deref())?;
    if let Some(secret) = secret {
        return control::send_secret(&id, &secret);
    }
    if !keys.is_empty() {
        return control::press(&id, &keys);
    }
    let text = if text == ["-"] {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text
    } else {
        text.join(" ")
    };
    let text = match (paste || when_idle, wait) {
        (true, _) => text,
        (false, true) => command_line(&text).to_string(),
        // As a trigger types: `\n` and `\r` are Enter too.
        (false, false) => text.replace("\\n", "\n").replace("\\r", "\n"),
    };
    if wait {
        return control::run(&id, text, when_idle, timeout, confirm);
    }
    control::send(&id, text, paste, when_idle, timeout, confirm)
}

/// `text` as a command line to run with `--wait`, whose `\n` and `\r`
/// written out stay as they are, as in `printf 'a\n'`, but for those at
/// its end, which are the Enter pressed after it.
fn command_line(text: &str) -> &str {
    let mut line = text.trim_end_matches(['\r', '\n']);
    while let Some(rest) = line.strip_suffix("\\n").or_else(|| line.strip_suffix("\\r")) {
        line = rest.trim_end_matches(['\r', '\n']);
    }
    line
}

/// `insulr terminal wait`: for something in a terminal.
fn wait(wait: Wait) -> Result<ExitCode> {
    let Wait { matching, settled, state, exit, prompt, pane, timeout } = wait;
    let id = target::terminal(Some(&pane))?;
    if exit {
        return events::wait_exit(&id, timeout);
    }
    if prompt {
        return control::wait_prompt(&id, timeout);
    }
    let until = match (matching, settled, state) {
        (Some(pattern), _, _) => control::Until::Match(pattern),
        (_, Some(seconds), _) => control::Until::Settled(control::seconds_from(seconds)?),
        (_, _, Some(state)) => control::Until::State(state),
        _ => unreachable!("clap asks for one"),
    };
    control::wait(&id, until, timeout)
}

/// A row for each terminal insulrd keeps: its id, its process, whether
/// anything shows it, its size, what it runs and where, what an agent there
/// says it's doing, and where it's logged.
fn list_apps(json: bool) -> Result<()> {
    let apps = match Client::connect()?.call(&Request::Apps)? {
        insulr_core::api::Reply::Apps { apps } => apps,
        _ => bail!("insulrd doesn't list kept programs: restart it to have it do so"),
    };
    let stdout = Stdout::here();
    if json {
        print!("{}", stdout.json(&apps));
        return Ok(());
    }
    let mut table = Table::new(&["ID", "PID", "COMMAND"]);
    for app in apps {
        table.row([app.id, app.pid.to_string(), app.argv.join(" ")]);
    }
    print!("{}", stdout.table(&table));
    Ok(())
}

fn list_terminals(json: bool, cursor: bool) -> Result<()> {
    // Taken first, so that following events from it misses no change to
    // what's listed.
    let cursor = cursor.then(events::cursor_now).transpose()?.map(|cursor| cursor.to_string());
    let terminals = Client::connect()?.terminals()?;
    let stdout = Stdout::here();
    if json {
        let terminals = serde_json::to_value(&terminals)?;
        print!("{}", stdout.json(&insulr_core::events::listed_after(cursor.as_deref(), "terminals", terminals)));
        return Ok(());
    }
    let mut table = Table::new(&["ID", "PID", "STATE", "SIZE", "TITLE", "DIRECTORY", "AGENT", "LOG"]);
    for t in terminals {
        let state = match (t.ended, t.attached) {
            (Some(status), _) if status & 0x7f == 0 => format!("ended ({})", status >> 8),
            (Some(status), _) => format!("killed ({})", status & 0x7f),
            (None, 0) => "detached".to_string(),
            (None, n) => format!("attached ({n})"),
        };
        let what = if t.title.is_empty() { runs(&t.argv) } else { t.title.clone() };
        let dir = t.cwd.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
        let agent = t.state.as_ref().map(|agent| agent.state.clone()).unwrap_or_default();
        let log = t.log.as_ref().map(|log| log.display().to_string()).unwrap_or_default();
        let size = format!("{}x{}", t.size.cols, t.size.rows);
        table.row([t.id, t.pid.to_string(), state, size, what, dir, agent, log]);
    }
    print!("{}", stdout.table(&table));
    Ok(())
}

/// What a terminal started with `argv` runs: for a workspace's, what
/// `insulr workspace shell` runs for it, after `--`, or its shell.
fn runs(argv: &[String]) -> String {
    let argv = insulr_core::reconnect::runs(argv);
    match argv.get(1..4) {
        Some([noun, verb, workspace]) if noun == "workspace" && verb == "shell" => {
            match argv.iter().position(|word| word == "--") {
                Some(at) => argv[at + 1..].join(" "),
                None => format!("shell in {workspace}"),
            }
        }
        _ => argv.join(" "),
    }
}

#[cfg(test)]
mod tests;
