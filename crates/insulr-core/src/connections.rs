//! Connections: commands that open a terminal somewhere other than a
//! workspace's own shell, such as `ssh prod`, `docker exec -it app sh` or
//! `kubectl exec`. Connection panes offer them to pick from: those saved in
//! a profile's `connections.toml`, and those its sources list each time a
//! pane opens. A source is a command whose output has a line for each
//! connection, and templates that make each line's name, detail and command
//! from its fields. Built-in sources list the hosts in `~/.ssh/config`,
//! Docker's and Podman's running containers, Docker Sandboxes,
//! Kubernetes' running pods and the shells installed on this computer.
//!
//! A command's `{env}` is filled in as a pane connects, with the source's
//! `env` template once for each workspace variable the pane has, so ssh,
//! Docker and the like pass them on (see `with_env`).
//!
//! None of this needs the GUI. A `Launch` is all a pane needs to start its
//! connection again, whether after Insulr restarts or from a process that
//! keeps terminals running once their window has closed.

use std::fmt;
use std::fs;
use std::ops::Range;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::limited::{self, Failed};
use crate::{formats, paths, whole, wrapped};

/// The most connections a source lists.
const MOST_ITEMS: usize = 1000;
/// How many connections `Recents` keeps, across every workspace.
const MOST_RECENT: usize = 60;
/// How deep `Include`s in ssh's config go, as ssh allows.
const DEEPEST_INCLUDE: usize = 16;

/// The shells a container or pod's `{shell}` tries, the first it has:
/// `login` is the account's own there, unless that's sh or one that isn't
/// for typing in.
pub const DEFAULT_SHELLS: &str = "login zsh bash";
/// Where the script `{shell}` and `{login-shell}` become changes directory
/// first, once a pane knows to (see `with_directory`).
const CD: &str = "{cd}";
/// What a command says where the variables it passes on go (see
/// `with_env`).
const ENV: &str = "{env}";
/// The id of the built-in source that lists this computer's shells.
pub const SHELLS: &str = "shells";

/// `~/.config/insulr/profiles/<id>/connections.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct File {
    /// Saved connections, as `[[connection]]` tables.
    #[serde(rename = "connection", skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<Connection>,
    /// Sources, as `[[source]]` tables, listed in this order. Built-in
    /// sources it leaves out come after them.
    #[serde(rename = "source", skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
}

/// A saved connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Connection {
    pub name: String,
    /// A command line, which `sh -c` runs where the pane is.
    pub command: String,
    /// Shown under its name; its command when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// What `{env}` in its command gives for each variable (see
    /// `with_env`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub env: String,
    /// The shells `{shell}` and `{login-shell}` in its command try (see
    /// `Source::shells`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shells: String,
    /// What runs sh on the machine it reaches (see `Source::remote_sh`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote_sh: String,
    /// What keeps a SOCKS proxy through the machine it reaches (see
    /// `Source::tunnel`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tunnel: String,
    /// What keeps a socket there connected to one here (see
    /// `Source::forward`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub forward: String,
    /// Options for waypipe at both ends (see `Source::waypipe`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub waypipe: String,
    /// Programs run there play their sound here (see `Source::sound`).
    #[serde(skip_serializing_if = "is_false")]
    pub sound: bool,
    /// Where its panes' shells are kept (see `Keep`).
    #[serde(skip_serializing_if = "Keep::is_here")]
    pub keep: Keep,
    /// The color of its panes' headers while they run it, as a pane's
    /// (see `windows::is_color`); their own color when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// What a click on a file's path in its panes does (see `FileLinks`);
    /// as its source says, else the profile, when it doesn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_links: Option<FileLinks>,
}

impl Connection {
    /// With the shell in its command as `{shell}` or `{login-shell}` again,
    /// when an Insulr filled it in: a file keeps the short form, and the
    /// person who edits it sees that. One that doesn't report its usage is
    /// left, as those of saved connections do.
    pub fn folded(mut self) -> Connection {
        let filled = Filled::find(&self.command).filter(|filled| filled.report && self.shells.is_empty());
        if let Some(filled) = filled {
            self.command = filled.replaced(&self.command, if filled.login { "{login-shell}" } else { "{shell}" });
            self.shells = if filled.shells == DEFAULT_SHELLS { String::new() } else { filled.shells };
        }
        self
    }
}

/// A command whose output lists connections, a line for each. Its `name`,
/// `detail` and `command` are templates over each line's fields (see
/// `expand`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Source {
    /// The id of the built-in source this is (see `built_in`). The other
    /// fields given replace that source's own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub builtin: String,
    /// The heading its connections are listed under.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// A command line, which `sh -c` runs where the pane is.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub list: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Shown at the end of its row, such as whether it's running.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// What `{env}` in its command gives for each variable, with `{name}`
    /// for the variable's name, such as `-e {name}` (see `with_env`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub env: String,
    /// A symbolic icon's name, for its connections.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// The shells `{shell}` in its command tries, separated by spaces, the
    /// first one there is (see `shell_command`); `DEFAULT_SHELLS` when
    /// empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shells: String,
    /// `{shell}` also reports what the shell runs to the pane (see
    /// `report`).
    #[serde(skip_serializing_if = "is_true")]
    pub report: bool,
    /// A command that runs sh on the machine a connection reaches, reading
    /// what to run from its input, from the same fields as `command`: how
    /// Insulr reads that machine's usage (see `report`), copies files to
    /// and from it, and runs programs there (see `remote`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote_sh: String,
    /// A command that keeps a SOCKS proxy on `127.0.0.1:{port}` through the
    /// machine a connection reaches, until it's stopped, from the same
    /// fields as `command`: what the browser of a workspace connecting
    /// there goes through, so its `localhost` is that machine's. Insulr
    /// fills in `{port}`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tunnel: String,
    /// A command that keeps the socket `{remote}` on the machine a
    /// connection reaches connected to the socket `{local}` on this
    /// computer, until it's stopped, from the same fields as `command`:
    /// how the windows and the sound of a program an application pane
    /// runs there get here (see `remote`). Without one they go through
    /// `remote_sh`, which takes python3 or perl there.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub forward: String,
    /// Options for waypipe at both ends when an application pane runs a
    /// program there, such as `-c zstd` over a slow line.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub waypipe: String,
    /// Programs an application pane runs there play their sound on this
    /// computer. They reach its sound server for that, so they can record
    /// from it too.
    #[serde(skip_serializing_if = "is_false")]
    pub sound: bool,
    /// What ssh calls the machine a connection reaches, from the same
    /// fields as `command`: the host whose insulrd keeps the shells of the
    /// connection's panes, for a connection that keeps them there (see
    /// `Keep` and `crate::hosts`). A source without one reaches nothing
    /// that could keep them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// How long its list may take, in seconds; 0 for `LIST_TIMEOUT`.
    #[serde(skip_serializing_if = "is_zero")]
    pub list_timeout_seconds: u32,
    #[serde(skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// What a click on a file's path does in the panes of its connections
    /// (see `FileLinks`); as the profile says when it doesn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_links: Option<FileLinks>,
}

impl Default for Source {
    fn default() -> Source {
        Source {
            builtin: String::new(),
            title: String::new(),
            list: String::new(),
            name: String::new(),
            detail: String::new(),
            status: String::new(),
            command: String::new(),
            env: String::new(),
            icon: String::new(),
            shells: String::new(),
            report: true,
            remote_sh: String::new(),
            tunnel: String::new(),
            forward: String::new(),
            waypipe: String::new(),
            sound: false,
            host: String::new(),
            list_timeout_seconds: 0,
            enabled: true,
            file_links: None,
        }
    }
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// How long a source's list may take unless it says otherwise.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// What the built-in sources' tunnels give ssh: no terminal or command,
/// no password to ask for, and a SOCKS proxy on the port Insulr picks.
const TUNNEL_OPTIONS: &str = "-N -o BatchMode=yes -o ExitOnForwardFailure=yes -D 127.0.0.1:{port}";

/// What the built-in sources' forwards give ssh: no terminal or command, no
/// password to ask for, and a socket at the other end that reaches one
/// here.
const FORWARD_OPTIONS: &str = "-N -o BatchMode=yes -o ExitOnForwardFailure=yes -R {remote}:{local}";

/// The id of the built-in source that reads ssh's config.
pub const SSH: &str = "ssh";
/// The id of the built-in source that lists Docker Sandboxes, whose
/// command's output is read as `sbx ls --json`'s (see `sandbox_lines`).
pub const SBX: &str = "sbx";

/// The sources every profile has unless its file turns them off, by id.
pub fn built_in() -> Vec<Source> {
    let source = |id: &str, title: &str, list: &str, detail: &str, command: &str, icon: &str| Source {
        builtin: id.into(),
        title: title.into(),
        list: list.into(),
        name: "{1}".into(),
        detail: detail.into(),
        command: command.into(),
        icon: icon.into(),
        ..Source::default()
    };
    // `-e NAME` without a value gives the container the value it has here.
    let containers = |program: &str, title: &str| Source {
        status: "{3}".into(),
        env: "-e {name}".into(),
        remote_sh: format!("{program} exec -i {{1}} sh"),
        ..source(
            program,
            title,
            &format!(r"{program} ps --format '{{{{.Names}}}}\t{{{{.Image}}}}\t{{{{.Status}}}}'"),
            "{2}",
            &format!("{program} exec -it {{env}} {{1}} {{shell}}"),
            "package-x-generic-symbolic",
        )
    };
    vec![
        // Its list is empty: it reads ssh's config itself (see `ssh_hosts`).
        // The server only takes the variables its AcceptEnv names.
        Source {
            env: "-o SendEnv={name}".into(),
            // Nothing to ask for: it gets in with a key or not at all.
            remote_sh: "ssh -T -o BatchMode=yes {1} sh".into(),
            tunnel: format!("ssh {TUNNEL_OPTIONS} {{1}}"),
            // sshd makes the socket there, so nothing else is needed there.
            forward: format!("ssh {FORWARD_OPTIONS} {{1}}"),
            host: "{1}".into(),
            ..source(SSH, "SSH hosts", "", "{2}", "ssh -t {env} {1} {login-shell}", "network-server-symbolic")
        },
        containers("docker", "Docker containers"),
        containers("podman", "Podman containers"),
        Source {
            status: "{3}".into(),
            // Its exec takes docker exec's flags.
            env: "-e {name}".into(),
            remote_sh: "sbx exec -i {1} sh".into(),
            // Its sandboxes' ssh endpoint, which takes its own keys.
            tunnel: format!(
                "ssh -F none -o User=_default_user_ -o 'ProxyCommand=sbx ssh proxy %n' -o 'KnownHostsCommand=sbx ssh \
                 known-hosts %H' -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=yes -o IdentityAgent=none -o \
                 IdentityFile=/dev/null -o IdentitiesOnly=yes {TUNNEL_OPTIONS} {{1}}.sbx"
            ),
            ..source(
                SBX,
                "Docker Sandboxes",
                // sbx ls starts sandboxd when it isn't running; status doesn't.
                r#"sbx daemon status --json 2>/dev/null | grep -q '"status": *"running"' || exit 0; sbx ls --json"#,
                "{2}, {4}",
                // sbx exec starts a stopped sandbox first.
                "sbx exec -it {env} {1} {shell}",
                "security-high-symbolic",
            )
        },
        // kubectl exec can't set variables, and `env NAME=value` would put
        // the values on command lines here and in the pod, so it has no
        // `env`.
        Source {
            remote_sh: "kubectl exec -i -n {2} {1} -- sh".into(),
            ..source(
                "kubernetes",
                "Kubernetes pods",
                // Nothing to list without a cluster to ask.
                r#"kubectl config current-context >/dev/null 2>&1 || exit 0; kubectl get pods --all-namespaces --field-selector=status.phase=Running --request-timeout=5s -o jsonpath='{range .items[*]}{.metadata.name}{"\t"}{.metadata.namespace}{"\n"}{end}'"#,
                "{2}",
                "kubectl exec -it -n {2} {1} -- {shell}",
                "network-workgroup-symbolic",
            )
        },
        // The login shell first, then each other one /etc/shells lists
        // once, leaving out those that aren't for typing in. Each runs as a
        // terminal's shell does, in the workspace with its variables, and as
        // a login shell while the profile's terminals start those.
        Source {
            status: "{3}".into(),
            ..source(
                SHELLS,
                "Shells on this computer",
                r#"login=$(getent passwd "$(id -un)" 2>/dev/null | cut -d: -f7); { [ -n "$login" ] && echo "$login"; grep '^/' /etc/shells 2>/dev/null; } | while read -r s; do n=${s##*/}; case "$n" in git-shell|rbash|nologin|false|systemd-home-fallback-shell) continue;; esac; [ -x "$s" ] || continue; case " $seen " in *" $n "*) continue;; esac; seen="$seen $n"; if [ "$s" = "$login" ]; then printf '%s\t%s\tyour login shell\n' "$n" "$s"; else printf '%s\t%s\t\n' "$n" "$s"; fi; done"#,
                "{2}",
                "SHELL={2} exec {integration}{2} {login}",
                "utilities-terminal-symbolic",
            )
        },
    ]
}

/// What `{shell}` becomes in a command: sh running the first of `shells`
/// (see `Source::shells`) there is where the command runs, else sh itself,
/// and with `report`, reporting what it runs (see `report`).
pub fn shell_command(shells: &str, report: bool) -> String {
    shell_script(shells, report, false)
}

/// What `{login-shell}` becomes: the same, quoted as one word, for a
/// command that hands the other end a line for its shell to run, as ssh
/// does, and with the shell started as a login shell, as ssh starts one.
pub fn login_shell_command(shells: &str, report: bool) -> String {
    shell_quote(&shell_script(shells, report, true))
}

/// `command` with its `{shell}` and `{login-shell}` filled in.
pub fn with_shells(command: &str, shells: &str, report: bool) -> String {
    let mut command = command.to_string();
    if command.contains("{shell}") {
        command = command.replace("{shell}", &shell_command(shells, report));
    }
    if command.contains("{login-shell}") {
        command = command.replace("{login-shell}", &login_shell_command(shells, report));
    }
    command
}

/// Whether `words`, of a command as it's written, are what `{shell}` or
/// `{login-shell}` became in it, whichever shells it tries.
pub fn is_shell(words: &str) -> bool {
    let words = with_directory(words, None);
    let tried = words.rsplit_once("for s in ").and_then(|(_, rest)| rest.split_once("; do "));
    tried.is_some_and(|(shells, _)| {
        [false, true]
            .into_iter()
            .flat_map(|report| [shell_command(shells, report), login_shell_command(shells, report)])
            .any(|shell| with_directory(&shell, None) == words)
    })
}

fn shell_script(shells: &str, report: bool, login: bool) -> String {
    let report = if report { crate::report::start_before_exec() } else { String::new() };
    format!("sh -c '{CD}{report}{}'", shell_loop(shells, login))
}

/// The part of `shell_script` that runs the first of `shells` there is.
/// Files have it as it was when they were written, and `Filled::find` goes by
/// it, so one that changes has to be found as it was too.
fn shell_loop(shells: &str, login: bool) -> String {
    let words: Vec<&str> = shells
        .split_whitespace()
        .filter(|w| w.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./+-".contains(&b)))
        .collect();
    let words = if words.is_empty() { DEFAULT_SHELLS.split_whitespace().collect() } else { words };
    [
        format!("for s in {}; do", words.join(" ")),
        r#"if [ "$s" = login ]; then s=$(grep "^$(id -un 2>/dev/null):" /etc/passwd 2>/dev/null | cut -d: -f7); fi;"#
            .into(),
        r#"case "${s##*/}" in ""|sh|ash|dash|nologin|false) continue;; esac;"#.into(),
        if login {
            r#"command -v "$s" >/dev/null 2>&1 && exec "$s" -l; done; exec sh -l"#.into()
        } else {
            r#"command -v "$s" >/dev/null 2>&1 && exec "$s"; done; exec sh"#.into()
        },
    ]
    .join(" ")
}

/// A shell that `{shell}` or `{login-shell}` became in a command.
struct Filled {
    at: Range<usize>,
    /// Those it tries.
    shells: String,
    report: bool,
    /// It was `{login-shell}`.
    login: bool,
}

impl Filled {
    /// The one in `command`, filled in by this Insulr or by an earlier one,
    /// whose usage report was another script.
    fn find(command: &str) -> Option<Filled> {
        let quoted = [(true, r"'sh -c '\''", r"'\'''"), (false, "sh -c '", "'")];
        quoted.into_iter().find_map(|(login, open, close)| {
            command.match_indices(open).find_map(|(start, _)| {
                let from = start + open.len();
                let to = from + command[from..].find(close)?;
                let script = &command[from..to];
                let (report, tries) = script.strip_prefix(CD).unwrap_or(script).rsplit_once("for s in ")?;
                let (shells, _) = tries.split_once("; do ")?;
                let ours = report.is_empty() || crate::report::is_start_before_exec(report);
                (ours && shell_loop(shells, login) == format!("for s in {tries}")).then(|| Filled {
                    at: start..to + close.len(),
                    shells: shells.to_string(),
                    report: !report.is_empty(),
                    login,
                })
            })
        })
    }

    /// `command`, which it's in, with `with` in its place.
    fn replaced(&self, command: &str, with: &str) -> String {
        format!("{}{with}{}", &command[..self.at.start], &command[self.at.end..])
    }

    /// It as this Insulr fills it in, and with `report`, reporting usage.
    fn script(&self, report: bool) -> String {
        match self.login {
            true => login_shell_command(&self.shells, report),
            false => shell_command(&self.shells, report),
        }
    }

    /// `command`, which it's in, as ssh alone: ssh starts a login shell when
    /// it's given nothing to run, and has a terminal for it without `-t`.
    /// `None` for other commands, and for shells other than the account's.
    fn over_ssh(&self, command: &str) -> Option<String> {
        let to = command[..self.at.start].strip_prefix("ssh ")?;
        let whole = self.login && self.shells.starts_with("login") && command[self.at.end..].trim().is_empty();
        whole.then(|| format!("ssh {}", to.strip_prefix("-t ").unwrap_or(to).trim_end()))
    }
}

/// `command` with the shell filled in in it as this Insulr does it, when an
/// earlier one did: a connection kept in a file is then still the one its
/// source lists, and its shell gets what's been mended since.
fn renewed(command: String) -> String {
    match Filled::find(&command) {
        Some(filled) => filled.replaced(&command, &filled.script(filled.report)),
        None => command,
    }
}

/// Reads a command as `renewed` has it.
fn read_renewed<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    String::deserialize(deserializer).map(renewed)
}

/// `command` as a person would type it, to show: without what Insulr fills
/// in as it starts, and with the shell it finds there as `sh`, or for ssh,
/// which starts one by itself, left out.
pub fn shown(command: &str) -> String {
    let command = with_start(&with_env(&with_directory(command, None), "", &[]), ShellStart::default());
    let command = with_shells(&command, "", false);
    let Some(filled) = Filled::find(&command) else { return command };
    filled.over_ssh(&command).unwrap_or_else(|| {
        let first = filled.shells.split(' ').next().filter(|shell| *shell != "login");
        filled.replaced(&command, first.unwrap_or("sh"))
    })
}

/// `command` to run by hand: ssh alone where that's the same, and else
/// without the report, which only a pane reads.
pub fn by_hand(command: &str) -> String {
    let Some(filled) = Filled::find(command) else { return command.to_string() };
    let plain = || with_directory(&filled.replaced(command, &filled.script(false)), None);
    filled.over_ssh(command).unwrap_or_else(plain)
}

impl Source {
    /// Whether it lists the hosts in ssh's config rather than running a
    /// command.
    /// How long its list may take.
    pub fn list_timeout(&self) -> Duration {
        match self.list_timeout_seconds {
            0 => LIST_TIMEOUT,
            seconds => Duration::from_secs(seconds.min(600).into()),
        }
    }

    pub fn reads_ssh_config(&self) -> bool {
        self.builtin == SSH && self.list.trim().is_empty()
    }

    /// The source as it applies: a built-in one with the fields given here
    /// in place of its own, else this one. `None` for a built-in id there
    /// is no source for.
    pub fn resolved(&self) -> Option<Source> {
        if self.builtin.is_empty() {
            return Some(self.clone());
        }
        let mut base = built_in().into_iter().find(|s| s.builtin == self.builtin)?;
        for (field, own) in [
            (&mut base.title, &self.title),
            (&mut base.list, &self.list),
            (&mut base.name, &self.name),
            (&mut base.detail, &self.detail),
            (&mut base.status, &self.status),
            (&mut base.command, &self.command),
            (&mut base.env, &self.env),
            (&mut base.icon, &self.icon),
            (&mut base.shells, &self.shells),
            (&mut base.remote_sh, &self.remote_sh),
            (&mut base.tunnel, &self.tunnel),
            (&mut base.forward, &self.forward),
            (&mut base.waypipe, &self.waypipe),
            (&mut base.host, &self.host),
        ] {
            if !own.is_empty() {
                field.clone_from(own);
            }
        }
        base.enabled = self.enabled;
        base.report = self.report;
        base.sound = self.sound;
        if self.file_links.is_some() {
            base.file_links = self.file_links;
        }
        if self.list_timeout_seconds != 0 {
            base.list_timeout_seconds = self.list_timeout_seconds;
        }
        Some(base)
    }

    /// What a file keeps of `resolved`, a built-in source changed: the
    /// fields that differ from the built-in's.
    pub fn changes(resolved: &Source) -> Source {
        let Some(base) = built_in().into_iter().find(|s| s.builtin == resolved.builtin) else {
            return resolved.clone();
        };
        let differs = |own: &String, theirs: &String| if own == theirs { String::new() } else { own.clone() };
        Source {
            builtin: base.builtin.clone(),
            title: differs(&resolved.title, &base.title),
            list: differs(&resolved.list, &base.list),
            name: differs(&resolved.name, &base.name),
            detail: differs(&resolved.detail, &base.detail),
            status: differs(&resolved.status, &base.status),
            command: differs(&resolved.command, &base.command),
            env: differs(&resolved.env, &base.env),
            icon: differs(&resolved.icon, &base.icon),
            shells: differs(&resolved.shells, &base.shells),
            remote_sh: differs(&resolved.remote_sh, &base.remote_sh),
            tunnel: differs(&resolved.tunnel, &base.tunnel),
            forward: differs(&resolved.forward, &base.forward),
            waypipe: differs(&resolved.waypipe, &base.waypipe),
            sound: resolved.sound,
            host: differs(&resolved.host, &base.host),
            list_timeout_seconds: match resolved.list_timeout_seconds == base.list_timeout_seconds {
                true => 0,
                false => resolved.list_timeout_seconds,
            },
            report: resolved.report,
            enabled: resolved.enabled,
            file_links: if resolved.file_links == base.file_links { None } else { resolved.file_links },
        }
    }
}

impl File {
    pub fn path(profile: &str) -> PathBuf {
        paths::profile_dir(profile).join("connections.toml")
    }

    /// The profile's file; with none, no saved connections and the built-in
    /// sources.
    pub fn load(profile: &str) -> Result<File> {
        let path = File::path(profile);
        match fs::read_to_string(&path) {
            Ok(text) => {
                let mut file: File = formats::read(&formats::CONNECTIONS, &path, &text)?;
                file.connections = file.connections.into_iter().map(Connection::folded).collect();
                Ok(file)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(&self, profile: &str) -> Result<()> {
        formats::write(&formats::CONNECTIONS, &File::path(profile), &formats::text(&formats::CONNECTIONS, self)?)
    }

    /// Every source, turned off or not, in the order they're listed: the
    /// file's, with built-in ones filled in, then the built-in ones it
    /// leaves out.
    pub fn sources(&self) -> Vec<Source> {
        let mut sources: Vec<Source> = self.sources.iter().filter_map(Source::resolved).collect();
        for builtin in built_in() {
            if !self.sources.iter().any(|s| s.builtin == builtin.builtin) {
                sources.push(builtin);
            }
        }
        sources
    }

    /// Keeps `sources`, in their order, as `sources` gives them back:
    /// built-in ones as only what's changed in them, and those unchanged at
    /// the end left out while that keeps the order, so they follow
    /// changes to the built-in ones.
    pub fn set_sources(&mut self, sources: &[Source]) {
        let order = |kept: &[Source]| -> Vec<String> {
            let file = File { connections: Vec::new(), sources: kept.to_vec() };
            file.sources().into_iter().map(|s| format!("{}/{}", s.builtin, s.title)).collect()
        };
        let mut kept: Vec<Source> =
            sources.iter().map(|s| if s.builtin.is_empty() { s.clone() } else { Source::changes(s) }).collect();
        let wanted = order(&kept);
        while let Some(last) = kept.last() {
            let unchanged = Source { builtin: last.builtin.clone(), ..Source::default() };
            if last.builtin.is_empty() || *last != unchanged || order(&kept[..kept.len() - 1]) != wanted {
                break;
            }
            kept.pop();
        }
        self.sources = kept;
    }

    /// Saves `connection` in place of the saved one called the same, or
    /// after the others when there's none.
    pub fn keep_connection(&mut self, connection: Connection) {
        match self.connections.iter_mut().find(|c| c.name == connection.name) {
            Some(there) => *there = connection,
            None => self.connections.push(connection),
        }
    }

    /// The saved connection a pane running `command` runs, which a source
    /// may list too.
    pub fn saved_running(&self, command: &str) -> Option<&Connection> {
        self.connections.iter().find(|c| c.command == command || Item::saved(c).command == command)
    }

    /// The saved connection that's listed as `item`, else one that runs the
    /// same command.
    pub fn saved_as(&self, item: &Item) -> Option<&Connection> {
        self.connections.iter().find(|c| Item::saved(c) == *item).or_else(|| self.saved_running(&item.command))
    }

    /// What a click on a file's path does in a pane running `launch`, as
    /// the saved connection it runs says, else the source it could have
    /// come from: `None` when neither says, for the profile's preference.
    pub fn file_links_of(&self, launch: &Launch) -> Option<FileLinks> {
        let saved = self.saved_running(&launch.command).and_then(|saved| saved.file_links);
        saved.or_else(|| self.source_of(launch)?.file_links)
    }

    /// What keeps the choice of `file_links_of` for a pane running
    /// `launch`: the saved connection it runs, else the first source it
    /// could have come from, else nothing, as for a command typed out that
    /// no source has.
    pub fn file_links_kept_by(&self, launch: &Launch) -> Option<LinksKept> {
        if let Some(saved) = self.saved_running(&launch.command) {
            return Some(LinksKept::Saved(saved.name.clone()));
        }
        self.source_of(launch).map(|source| LinksKept::Source(source.title))
    }

    /// The first enabled source that could have listed `launch`.
    fn source_of(&self, launch: &Launch) -> Option<Source> {
        self.sources()
            .into_iter()
            .filter(|s| s.enabled && !s.command.trim().is_empty())
            .find(|source| came_from(source, launch).is_some())
    }

    /// Keeps `links` as the choice for panes running `launch`, where
    /// `file_links_kept_by` says, and says where.
    pub fn remember_file_links(&mut self, launch: &Launch, links: FileLinks) -> Option<LinksKept> {
        let kept = self.file_links_kept_by(launch)?;
        match &kept {
            LinksKept::Saved(name) => {
                self.connections.iter_mut().find(|c| &c.name == name)?.file_links = Some(links);
            }
            LinksKept::Source(title) => {
                let mut sources = self.sources();
                sources.iter_mut().find(|s| &s.title == title)?.file_links = Some(links);
                self.set_sources(&sources);
            }
        }
        Some(kept)
    }

    /// Deletes the saved connection called `name`, saying whether there
    /// was one.
    pub fn forget_connection(&mut self, name: &str) -> bool {
        let Some(at) = self.connections.iter().position(|c| c.name == name) else { return false };
        self.connections.remove(at);
        true
    }

    /// Turns a source on or off, as its switch in Sources… does: a
    /// built-in one by its id, else one by its title. Gives its title.
    pub fn enable_source(&mut self, wanted: &str, enabled: bool) -> Result<String> {
        let wanted = wanted.trim();
        let mut sources = self.sources();
        let by_id = built_in().iter().any(|s| s.builtin == wanted);
        let found: Vec<usize> = (0..sources.len())
            .filter(|&i| match by_id {
                true => sources[i].builtin == wanted,
                false => sources[i].title.eq_ignore_ascii_case(wanted),
            })
            .collect();
        let at = match found.as_slice() {
            [at] => *at,
            [] => {
                let titles: Vec<&str> = sources.iter().map(|s| s.title.as_str()).collect();
                bail!("there's no source {wanted}; there are {}", titles.join(", "));
            }
            several => {
                let titles: Vec<&str> = several.iter().map(|&i| sources[i].title.as_str()).collect();
                bail!("several sources are {wanted}: {}; say which by its title", titles.join(", "));
            }
        };
        sources[at].enabled = enabled;
        self.set_sources(&sources);
        Ok(sources[at].title.clone())
    }
}

/// A connection to pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub detail: String,
    pub status: String,
    pub command: String,
    /// What `{env}` in the command gives for each variable.
    pub env: String,
    /// The title of the source that listed it; empty for a saved one.
    pub source: String,
    pub icon: String,
    /// What runs sh on the machine it reaches (see `Source::remote_sh`).
    pub remote_sh: String,
    /// What keeps a SOCKS proxy through that machine (see
    /// `Source::tunnel`).
    pub tunnel: String,
    /// What keeps a socket there connected to one here (see
    /// `Source::forward`).
    pub forward: String,
    /// Options for waypipe at both ends (see `Source::waypipe`).
    pub waypipe: String,
    /// Programs run there play their sound here (see `Source::sound`).
    pub sound: bool,
    /// Where its pane's shell is kept: a saved connection says.
    pub keep: Keep,
}

impl Item {
    pub fn saved(connection: &Connection) -> Item {
        let detail = match connection.detail.is_empty() {
            true => shown(&connection.command),
            false => connection.detail.clone(),
        };
        Item {
            name: connection.name.clone(),
            detail,
            status: String::new(),
            command: with_shells(&connection.command, &connection.shells, true),
            env: connection.env.clone(),
            source: String::new(),
            icon: String::new(),
            remote_sh: connection.remote_sh.clone(),
            tunnel: connection.tunnel.clone(),
            forward: connection.forward.clone(),
            waypipe: connection.waypipe.clone(),
            sound: connection.sound,
            keep: connection.keep,
        }
    }

    /// Saved as it's listed: under its name, what it was listed with, or
    /// the title of the source that listed it.
    pub fn to_saved(self) -> Connection {
        let detail = match self.detail.is_empty() {
            true => self.source,
            false => self.detail,
        };
        Connection {
            name: self.name,
            command: self.command,
            detail,
            env: self.env,
            remote_sh: self.remote_sh,
            tunnel: self.tunnel,
            forward: self.forward,
            waypipe: self.waypipe,
            sound: self.sound,
            keep: self.keep,
            ..Default::default()
        }
        .folded()
    }

    pub fn launch(&self) -> Launch {
        Launch {
            name: self.name.clone(),
            command: self.command.clone(),
            env: self.env.clone(),
            source: self.source.clone(),
            remote_sh: self.remote_sh.clone(),
            tunnel: self.tunnel.clone(),
            forward: self.forward.clone(),
            waypipe: self.waypipe.clone(),
            sound: self.sound,
            keep: self.keep,
        }
    }
}

/// Where the shell of a connection's pane is kept running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Keep {
    /// On this machine: its insulrd keeps the connection's program, and
    /// what that reached ends when the connection does.
    #[default]
    Here,
    /// On the machine the connection reaches (see `host_of`): the insulrd
    /// there keeps the shell, which the pane shows through a link, and a
    /// connection that drops leaves it running. That machine needs
    /// Insulr, which is why it isn't the default.
    There,
}

impl Keep {
    pub fn is_here(&self) -> bool {
        *self == Keep::Here
    }

    /// Its name, as `connections.toml` and `--keep` give it.
    pub fn name(self) -> &'static str {
        match self {
            Keep::Here => "here",
            Keep::There => "there",
        }
    }

    /// The one called `name`.
    pub fn named(name: &str) -> Option<Keep> {
        [Keep::Here, Keep::There].into_iter().find(|keep| keep.name() == name)
    }
}

/// What a click on a file's path does in the pane of a connection to
/// another machine, where the path names a file there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileLinks {
    /// Asks which of the others, and whether to remember it.
    #[default]
    Ask,
    /// Copies the file here, through the connection's `remote_sh`, and opens
    /// the copy.
    Fetch,
    /// Opens the same path on this computer, as in a terminal here.
    Here,
    /// Copies the path.
    Copy,
}

impl FileLinks {
    pub const ALL: [FileLinks; 4] = [FileLinks::Ask, FileLinks::Fetch, FileLinks::Here, FileLinks::Copy];

    /// Its name, as `connections.toml` and `--file-links` give it.
    pub fn name(self) -> &'static str {
        match self {
            FileLinks::Ask => "ask",
            FileLinks::Fetch => "fetch",
            FileLinks::Here => "here",
            FileLinks::Copy => "copy",
        }
    }

    /// The one called `name`.
    pub fn named(name: &str) -> Option<FileLinks> {
        FileLinks::ALL.into_iter().find(|links| links.name() == name)
    }
}

/// What keeps the choice of what a click on a file's path does, for a
/// connection (see `File::file_links_kept_by`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinksKept {
    /// The saved connection of this name.
    Saved(String),
    /// The source of this title, for each connection it lists.
    Source(String),
}

/// What a connection pane runs: all it takes to start it again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    /// What the pane is called until the program sets a title.
    pub name: String,
    /// A command line, which `sh -c` runs where the pane is.
    #[serde(deserialize_with = "read_renewed")]
    pub command: String,
    /// What `{env}` in the command gives for each variable.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub env: String,
    /// The title of the source that listed it, if one did.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// What runs sh on the machine it reaches, if its source says (see
    /// `Source::remote_sh`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remote_sh: String,
    /// What keeps a SOCKS proxy through that machine, if its source says
    /// (see `Source::tunnel`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tunnel: String,
    /// What keeps a socket there connected to one here, if its source says
    /// (see `Source::forward`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub forward: String,
    /// Options for waypipe at both ends, if its source has any (see
    /// `Source::waypipe`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub waypipe: String,
    /// Programs run there play their sound here, if its source says (see
    /// `Source::sound`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub sound: bool,
    /// Where its pane's shell is kept.
    #[serde(default, skip_serializing_if = "Keep::is_here")]
    pub keep: Keep,
}

impl Launch {
    /// Its command as a person reads it (see `shown`).
    pub fn shown(&self) -> String {
        shown(&self.command)
    }

    /// `command` as a connection called after it, as one typed out is, or
    /// one named by its command in a file.
    pub fn typed(command: &str) -> Launch {
        Launch { name: command.to_string(), command: renewed(command.to_string()), ..Launch::default() }
    }

    /// The program and its arguments, passing on the variables called
    /// `names`, which its environment has, and starting a shell as `start`
    /// says (see `with_start`), in directory `dir` at the other end when the
    /// command starts one there (see `with_directory`).
    pub fn words_in(&self, names: &[String], start: ShellStart, dir: Option<&str>) -> Vec<String> {
        let command = with_directory(&self.command_anywhere(names, start), dir);
        vec!["sh".into(), "-c".into(), command]
    }

    /// Its command, as `command_with` has it, still with the placeholder
    /// where a shell at the other end is told its directory.
    pub fn command_anywhere(&self, names: &[String], start: ShellStart) -> String {
        with_start(&with_env(&self.command, &self.env, names), start)
    }

    /// Its command, passing on the variables called `names`, with `start`
    /// as for `words_in`.
    pub fn command_with(&self, names: &[String], start: ShellStart) -> String {
        with_directory(&self.command_anywhere(names, start), None)
    }
}

/// `command` with the shell `{shell}` or `{login-shell}` became starting in
/// `dir` on the machine it runs on, or where it would have without `dir`,
/// as it does when `dir` isn't there. Only an absolute path that needs no
/// escaping between double quotes is taken, as the script has been quoted
/// once or twice by then, and a login shell at the other end of ssh, which
/// may be fish, reads it once more.
pub fn with_directory(command: &str, dir: Option<&str>) -> String {
    let plain = |c: char| !c.is_control() && !"'\"\\$`!".contains(c);
    match dir.filter(|dir| dir.starts_with('/') && dir.chars().all(plain)) {
        Some(dir) => command.replace(CD, &format!("cd \"{dir}\" 2>/dev/null; ")),
        None => command.replace(CD, ""),
    }
}

/// How a shell on this computer that a connection starts is started, as
/// the profile's terminals start theirs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShellStart {
    /// As a login shell.
    pub login: bool,
    /// With the shell integration (see `integration`).
    pub integration: bool,
}

/// `command` with `{login}` replaced by `-l` when `start` says to start a
/// login shell, and `{integration}` by the script that starts a shell with
/// the shell integration (see `integration::start_script`), and a space,
/// when it says to start one with it; each else left out, `{login}` with the
/// space before it.
pub fn with_start(command: &str, start: ShellStart) -> String {
    let command = match start.login {
        true => command.replace("{login}", "-l"),
        false => command.replace(" {login}", "").replace("{login}", ""),
    };
    if !command.contains("{integration}") {
        return command;
    }
    let script = start.integration.then(crate::integration::start_script).flatten();
    let script = script.map(|path| format!("{} ", shell_quote(&path.to_string_lossy()))).unwrap_or_default();
    command.replace("{integration}", &script)
}

/// `command` with `{env}` replaced by `template` once for each of the
/// environment variables `names`, `{name}` in it being the variable's name,
/// separated by spaces: `-e {name}` gives `-e GH_TOKEN -e NPM_TOKEN`. The
/// values stay in the environment, out of the command line, for programs
/// that pass a variable on by name. Names that aren't a shell variable's
/// are left out. With none, the placeholder goes, with a space after it.
pub fn with_env(command: &str, template: &str, names: &[String]) -> String {
    let variable = |n: &&String| {
        n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let given: Vec<String> = match template.trim().is_empty() {
        true => Vec::new(),
        false => names.iter().filter(variable).map(|n| template.trim().replace("{name}", n)).collect(),
    };
    match given.is_empty() {
        true => command.replace(&format!("{ENV} "), "").replace(ENV, ""),
        false => command.replace(ENV, &given.join(" ")),
    }
}

/// `template` with its placeholders filled in from `line`: `{}` is the
/// whole line, `{2}` its second field and `{2..}` the second and those
/// after it, joined by spaces. Fields are separated by tabs, or when the
/// line has none, by runs of spaces; a field it doesn't have is empty.
/// Anything else in braces stays as it is.
pub fn expand(template: &str, line: &str) -> String {
    fill(template, line, |out, value, _| out.push_str(value))
}

/// `expand`, for a command: each value is quoted for the shell unless its
/// placeholder starts with `r` (`{r}`, `{r2}`, `{r2..}`). A value that
/// starts a word with a dash would be an option of the command's, whoever
/// chose it, and is the error. Few commands take a `--` before every value,
/// so none is given one.
pub fn expand_command(template: &str, line: &str) -> Result<String, String> {
    let mut option = None;
    let command = fill(template, line, |out, value, raw| {
        if !raw && value.starts_with('-') && !out.chars().next_back().is_some_and(needs_no_quotes) {
            option.get_or_insert_with(|| value.to_string());
        }
        out.push_str(&if raw { value.to_string() } else { shell_quote(value) });
    });
    option.map_or(Ok(command), Err)
}

/// `template` with `put` adding the value of each of its placeholders to
/// what's before it, told whether it's a raw one.
fn fill(template: &str, line: &str, mut put: impl FnMut(&mut String, &str, bool)) -> String {
    let fields: Vec<&str> =
        if line.contains('\t') { line.split('\t').collect() } else { line.split_whitespace().collect() };
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some((value, raw, used)) = after.find('}').and_then(|close| {
            let inner = &after[..close];
            let (raw, spec) = match inner.strip_prefix('r') {
                Some(spec) => (true, spec),
                None => (false, inner),
            };
            let value = if spec.is_empty() {
                line.to_string()
            } else {
                let (number, onward) = match spec.strip_suffix("..") {
                    Some(number) => (number, true),
                    None => (spec, false),
                };
                let n: usize = number.parse().ok().filter(|n| *n > 0 && number.bytes().all(|b| b.is_ascii_digit()))?;
                match onward {
                    true => fields.get(n - 1..).map(|f| f.join(" ")).unwrap_or_default(),
                    false => fields.get(n - 1).map(|f| f.to_string()).unwrap_or_default(),
                }
            };
            Some((value, raw, close + 1))
        }) else {
            out.push('{');
            rest = after;
            continue;
        };
        put(&mut out, &value, raw);
        rest = &after[used..];
    }
    out.push_str(rest);
    out
}

/// `s` as one word for the shell, quoted only when it needs to be.
pub fn shell_quote(s: &str) -> String {
    let plain = !s.is_empty() && s.chars().all(needs_no_quotes);
    if plain { s.to_string() } else { format!("'{}'", s.replace('\'', r"'\''")) }
}

/// Whether `c` is only a character of the word it's in to the shell.
fn needs_no_quotes(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_./:@%+=,".contains(c)
}

/// What runs sh on the machine `launch` reaches (see `Source::remote_sh`):
/// its own, or for one without, as one typed out is, that of the first of
/// `sources` whose command it could have come from.
pub fn remote_sh_of(launch: &Launch, sources: &[Source]) -> Option<String> {
    own_or_sources(&launch.remote_sh, launch, sources, |source| &source.remote_sh)
}

/// What keeps a SOCKS proxy through the machine `launch` reaches (see
/// `Source::tunnel`), with `{port}` still to fill in: its own, or as for
/// `remote_sh_of`, its source's.
pub fn tunnel_of(launch: &Launch, sources: &[Source]) -> Option<String> {
    own_or_sources(&launch.tunnel, launch, sources, |source| &source.tunnel)
}

/// What keeps a socket on the machine `launch` reaches connected to one
/// here (see `Source::forward`), with `{remote}` and `{local}` still to fill
/// in: its own, or as for `remote_sh_of`, its source's.
pub fn forward_of(launch: &Launch, sources: &[Source]) -> Option<String> {
    own_or_sources(&launch.forward, launch, sources, |source| &source.forward)
}

/// The options waypipe gets at both ends for a program run on the machine
/// `launch` reaches (see `Source::waypipe`): its own, or as for
/// `remote_sh_of`, its source's.
pub fn waypipe_of(launch: &Launch, sources: &[Source]) -> Option<String> {
    own_or_sources(&launch.waypipe, launch, sources, |source| &source.waypipe)
}

/// Whether programs run on the machine `launch` reaches play their sound
/// here (see `Source::sound`): when it says so, or the first of `sources`
/// its command could have come from does.
pub fn sound_of(launch: &Launch, sources: &[Source]) -> bool {
    launch.sound
        || sources
            .iter()
            .filter(|s| s.enabled && !s.command.trim().is_empty())
            .find_map(|source| came_from(source, launch))
            .is_some_and(|source| source.sound)
}

/// What ssh calls the machine `launch` reaches (see `Source::host`): what
/// the first of `sources` its command could have come from says, when
/// that's something ssh could take for a machine.
pub fn host_of(launch: &Launch, sources: &[Source]) -> Option<String> {
    let host = sources.iter().filter(|s| s.enabled && !s.host.trim().is_empty()).find_map(|source| {
        let fields = source_fields(source, launch)?;
        Some(expand(&source.host, &format!("{}\t", fields.join("\t"))))
    })?;
    let host = host.trim().to_string();
    crate::hosts::check_destination(&host).is_ok().then_some(host)
}

/// Whether `connection` says how to pass variables on, find a shell or reach
/// its machine otherwise than the first of `sources` its command could have
/// come from does.
pub fn has_its_own(connection: &Connection, sources: &[Source]) -> bool {
    let launch = Launch { name: String::new(), command: connection.command.clone(), ..Launch::default() };
    let env = sources.iter().filter(|s| s.enabled).find_map(|source| came_from(source, &launch));
    let theirs = [
        (&connection.shells, None),
        (&connection.env, env.map(|source| source.env.clone())),
        (&connection.remote_sh, remote_sh_of(&launch, sources)),
        (&connection.tunnel, tunnel_of(&launch, sources)),
        (&connection.forward, forward_of(&launch, sources)),
        (&connection.waypipe, waypipe_of(&launch, sources)),
    ];
    theirs.into_iter().any(|(own, theirs)| !own.is_empty() && theirs.as_ref() != Some(own))
}

/// `forward`, a source's forward for a connection, keeping the socket
/// `remote` there connected to `local` here.
pub fn forward_on(forward: &str, remote: &str, local: &str) -> String {
    forward.replace("{remote}", &shell_quote(remote)).replace("{local}", &shell_quote(local))
}

/// `tunnel`, a source's tunnel for a connection, keeping its proxy on
/// `port`.
pub fn tunnel_on(tunnel: &str, port: u16) -> String {
    tunnel.replace("{port}", &port.to_string())
}

/// `own`, when `launch` has it, else the template `field` of the first of
/// `sources` that has one and whose command `launch`'s could have come
/// from, filled in from the fields that give it.
fn own_or_sources(own: &str, launch: &Launch, sources: &[Source], field: fn(&Source) -> &String) -> Option<String> {
    if !own.trim().is_empty() {
        return Some(own.to_string());
    }
    sources.iter().filter(|s| s.enabled && !field(s).trim().is_empty()).find_map(|source| {
        let fields = source_fields(source, launch)?;
        // Tabs between them, and after, so a field with spaces stays one.
        expand_command(field(source), &format!("{}\t", fields.join("\t"))).ok()
    })
}

/// The fields of the line `source` would have listed for `launch`'s
/// command to come from it, when it could have.
fn source_fields(source: &Source, launch: &Launch) -> Option<Vec<String>> {
    // SSH hosts connected with `ssh {env} {1}` until `{shell}`.
    let former = (source.builtin == SSH).then_some("ssh {env} {1}");
    std::iter::once(source.command.as_str()).chain(former).find_map(|template| fields_of(template, &launch.command))
}

/// `source`, when `launch`'s command could have come from it.
fn came_from<'a>(source: &'a Source, launch: &Launch) -> Option<&'a Source> {
    source_fields(source, launch).map(|_| source)
}

/// The fields of the line that make `template` into `command`, as `expand`
/// fills it in, when it can: a word of the template that's `{1}` or `{r1}`,
/// or one with a literal part before or after it, gives that field,
/// `{shell}` or `{2..}` at the end stands for the rest, and `{env}` may be
/// left out, as it is from a command typed without variables to pass.
fn fields_of(template: &str, command: &str) -> Option<Vec<String>> {
    let (template, command) = (split_words(template)?, split_words(command)?);
    let mut fields: Vec<String> = Vec::new();
    let mut set = |n: usize, value: &str| {
        if fields.len() < n {
            fields.resize(n, String::new());
        }
        fields[n - 1] = value.to_string();
    };
    let field = |inner: &str| -> Option<usize> {
        let number = inner.strip_prefix('r').unwrap_or(inner);
        // No line has more fields than this.
        number.parse().ok().filter(|n| (1..=1000).contains(n))
    };
    let mut at = 0;
    for (i, word) in template.iter().enumerate() {
        let last = i + 1 == template.len();
        if (word == "{shell}" || word == "{login-shell}") && last {
            at = command.len();
            break;
        }
        if let Some(n) = word.strip_prefix('{').and_then(|w| w.strip_suffix("..}")).and_then(field)
            && last
        {
            set(n, &command.get(at..)?.join(" "));
            at = command.len();
            break;
        }
        if word == ENV {
            if command.get(at).is_some_and(|said| said == ENV) {
                at += 1;
            }
            continue;
        }
        let said = command.get(at)?;
        match word.find('{').zip(word.rfind('}')) {
            Some((open, close)) if open < close => {
                let n = field(&word[open + 1..close])?;
                let (before, after) = (&word[..open], &word[close + 1..]);
                let value = said.strip_prefix(before)?.strip_suffix(after)?;
                set(n, value);
            }
            _ if word == said => {}
            _ => return None,
        }
        at += 1;
    }
    (at == command.len()).then_some(fields)
}

/// `line` split into words as sh splits them, quotes taken away; `None`
/// when a quote isn't closed.
fn split_words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                words.extend(word.take());
            }
            '\'' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => w.push(chars.next()?),
                        c => w.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_with(String::new).push(chars.next()?),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(word);
    Some(words)
}

/// The connections `output`, from `source`'s command, lists: one for each
/// line that isn't blank. After them, why each of those that can't be
/// connected to was left out.
pub fn items(source: &Source, output: &str) -> (Vec<Item>, Vec<LeftOut>) {
    let (mut items, mut left_out) = (Vec::new(), Vec::new());
    let converted = (source.builtin == SBX).then(|| sandbox_lines(output)).flatten();
    converted
        .as_deref()
        .unwrap_or(output)
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.trim().is_empty())
        .take(MOST_ITEMS)
        .for_each(|line| match item(source, line) {
            Ok(item) => items.push(item),
            Err(why) => left_out.push(why),
        });
    (items, left_out)
}

/// The connection `line`, of what `source`'s command lists, is, or why it
/// can't be one.
fn item(source: &Source, line: &str) -> Result<Item, LeftOut> {
    let name = expand(&source.name, line).trim().to_string();
    let name = if name.is_empty() { line.trim().to_string() } else { name };
    let command =
        |template: &str| expand_command(template, line).map_err(|value| LeftOut { name: name.clone(), value });
    Ok(Item {
        detail: tidy(&expand(&source.detail, line)),
        status: tidy(&expand(&source.status, line)),
        command: with_shells(&command(&source.command)?, &source.shells, source.report),
        env: source.env.clone(),
        source: source.title.clone(),
        icon: source.icon.clone(),
        remote_sh: command(&source.remote_sh)?,
        tunnel: command(&source.tunnel)?,
        forward: command(&source.forward)?,
        waypipe: source.waypipe.clone(),
        sound: source.sound,
        keep: Keep::Here,
        name,
    })
}

/// A detail without the parts between `, ` that came out empty, as when a
/// field is.
fn tidy(detail: &str) -> String {
    detail.split(", ").filter(|part| !part.trim().is_empty()).collect::<Vec<_>>().join(", ").trim().to_string()
}

/// `sbx ls --json`'s sandboxes as lines of fields: name, agent, status and
/// workspace. Its shape has changed between versions, so the list may be
/// the whole of it or under one of several keys, and each field under one
/// of several names, as Crabbox reads it. `None` when `output` isn't JSON,
/// for a command of your own printing lines.
pub fn sandbox_lines(output: &str) -> Option<String> {
    use serde_json::Value;
    let value: Value = serde_json::from_str(output.trim()).ok()?;
    let records = match &value {
        Value::Array(records) => records.clone(),
        Value::Object(wrapper) => ["sandboxes", "items", "data", "results"]
            .iter()
            .find_map(|key| wrapper.get(*key)?.as_array().cloned())
            .unwrap_or_default(),
        _ => return None,
    };
    fn text(value: &Value) -> Option<String> {
        let text = match value {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Array(items) => items.iter().filter_map(text).collect::<Vec<_>>().join(", "),
            Value::Object(object) => ["path", "name"].iter().find_map(|k| text(object.get(*k)?))?,
            _ => return None,
        };
        let text = text.replace(['\t', '\n', '\r'], " ").trim().to_string();
        (!text.is_empty()).then_some(text)
    }
    let lines: Vec<String> = records
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|record| {
            let field = |names: &[&str]| names.iter().find_map(|n| text(record.get(*n)?));
            let name = field(&["name", "Name", "sandboxName", "sandbox_name"])
                .or_else(|| field(&["id", "ID", "sandboxId", "sandbox_id"]))?;
            let agent = field(&["agent", "Agent"]).unwrap_or_default();
            let status = field(&["status", "state", "Status", "State"]).unwrap_or_default();
            let workspace = field(&["workspace", "workspaces", "workdir", "workingDir", "working_dir"]);
            Some(format!("{name}\t{agent}\t{status}\t{}", workspace.unwrap_or_default()))
        })
        .collect();
    Some(lines.join("\n"))
}

/// What a source listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    /// The connections, and those it left out.
    Items(Vec<Item>, Vec<LeftOut>),
    /// Its command isn't installed where it ran: the shell couldn't find it
    /// (exit status 127).
    Missing,
    /// Why it listed nothing.
    Failed(Unlisted),
}

/// A connection called `name` that a source left out, as its `value` starts
/// with a dash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub name: String,
    pub value: String,
}

impl fmt::Display for LeftOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let LeftOut { name, value } = self;
        let which = if value == name { "it".to_string() } else { format!("{value:?}") };
        write!(f, "{name:?} is left out: {which} starts with a dash, so its command would take it for an option")
    }
}

/// Why a source listed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unlisted {
    /// Its command couldn't be run, or what it printed read.
    Unread(String),
    /// It took longer than this many seconds.
    Slow(u64),
    /// It printed more than this many MB.
    TooMuch(usize),
    /// What it said as it failed.
    Said(String),
    /// It said nothing, and ended with this exit status.
    Ended(i32),
}

impl fmt::Display for Unlisted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unlisted::Unread(e) => write!(f, "Couldn't run it: {e}"),
            Unlisted::Slow(seconds) => write!(f, "It took longer than {seconds} seconds."),
            Unlisted::TooMuch(most) => write!(f, "It printed more than {most} MB, which is too much to list."),
            Unlisted::Said(why) => f.write_str(why),
            Unlisted::Ended(status) => write!(f, "It ended with exit status {status}."),
        }
    }
}

/// Where a pane is, for running commands there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// `None` for this computer.
    pub workspace: Option<String>,
    /// The folder commands start in; the workspace's source folder, or
    /// your home folder, when it's `None` or isn't there.
    pub dir: Option<String>,
}

impl Place {
    /// `sh -c command` run there: in a workspace through `insulr workspace
    /// shell`, which starts it when needed and gives the command the
    /// workspace's default variables.
    pub fn command(&self, insulr: &str, command: &str) -> Command {
        match &self.workspace {
            Some(workspace) => {
                let mut cmd = Command::new(insulr);
                cmd.args(["workspace", "shell", workspace]);
                if let Some(dir) = &self.dir {
                    cmd.args(["--directory", dir]);
                }
                cmd.args(["--", "sh", "-c", command]);
                cmd
            }
            None => {
                let mut cmd = Command::new("sh");
                cmd.args(["-c", command]);
                let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
                let dir = self.dir.as_ref().map(PathBuf::from).filter(|d| d.is_dir()).unwrap_or(home);
                cmd.current_dir(dir);
                cmd
            }
        }
    }
}

/// Lists `source`'s connections, running its command where `place` is and
/// stopping it after `timeout`. `insulr` is insulr's path, for workspaces.
pub fn list(source: &Source, place: &Place, insulr: &str, timeout: Duration) -> Listing {
    if source.reads_ssh_config() {
        let lines: Vec<String> =
            ssh_hosts(&ssh_config()).into_iter().map(|(host, detail)| format!("{host}\t{detail}")).collect();
        let (items, left_out) = items(source, &lines.join("\n"));
        return Listing::Items(items, left_out);
    }
    let mut command = place.command(insulr, &source.list);
    wrapped::undo(&mut command);
    let ran = match limited::run(command, None, timeout, limited::MOST) {
        Ok(ran) => ran,
        Err(Failed::Unread(e)) => return Listing::Failed(Unlisted::Unread(e.to_string())),
        Err(Failed::Slow) => return Listing::Failed(Unlisted::Slow(timeout.as_secs())),
        Err(Failed::TooMuch(most)) => return Listing::Failed(Unlisted::TooMuch(most >> 20)),
    };
    match ran.status.code().unwrap_or_else(|| 128 + ran.status.signal().unwrap_or(0)) {
        0 => {
            let (items, left_out) = items(source, &ran.out);
            Listing::Items(items, left_out)
        }
        127 => Listing::Missing,
        status => match ran.why() {
            Some(why) => Listing::Failed(Unlisted::Said(why.to_string())),
            None => Listing::Failed(Unlisted::Ended(status)),
        },
    }
}

/// Your ssh config.
fn ssh_config() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".ssh/config")
}

/// The hosts ssh's config at `path` names, without patterns, in the order
/// it names them, each with where it goes (`user@hostname:port`, as much
/// of that as the config gives) when that isn't just its name. Its
/// `Include`s are read where they are.
pub fn ssh_hosts(path: &Path) -> Vec<(String, String)> {
    let base = path.parent().map(Path::to_owned).unwrap_or_default();
    let mut hosts: Vec<SshHost> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    read_ssh_config(path, &base, 0, &mut hosts, &mut current);
    hosts
        .into_iter()
        .map(|h| {
            let mut to = h.hostname.clone().unwrap_or_default();
            if let Some(user) = &h.user {
                to = format!("{user}@{}", if to.is_empty() { &h.name } else { &to });
            }
            if let Some(port) = &h.port {
                to = format!("{}:{port}", if to.is_empty() { &h.name } else { &to });
            }
            (h.name, to)
        })
        .collect()
}

#[derive(Default)]
struct SshHost {
    name: String,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<String>,
}

/// Reads ssh's config at `path` into `hosts`. `current` is the hosts the
/// last `Host` line named, which the options after it are for; a `Match`
/// line is for no host of its own.
fn read_ssh_config(path: &Path, base: &Path, depth: usize, hosts: &mut Vec<SshHost>, current: &mut Vec<usize>) {
    let Ok(text) = fs::read_to_string(path) else { return };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (keyword, args) = match line.find(|c: char| c.is_whitespace() || c == '=') {
            Some(at) => (&line[..at], line[at..].trim_start_matches(|c: char| c.is_whitespace() || c == '=')),
            None => (line, ""),
        };
        let words = ssh_words(args);
        match keyword.to_ascii_lowercase().as_str() {
            "host" => {
                current.clear();
                for name in words.iter().filter(|w| !w.contains(['*', '?', '!'])) {
                    let at = match hosts.iter().position(|h| &h.name == name) {
                        Some(at) => at,
                        None => {
                            hosts.push(SshHost { name: name.clone(), ..SshHost::default() });
                            hosts.len() - 1
                        }
                    };
                    current.push(at);
                }
            }
            "match" => current.clear(),
            "include" if depth < DEEPEST_INCLUDE => {
                for pattern in &words {
                    for file in glob(&ssh_path(pattern, base)) {
                        read_ssh_config(&file, base, depth + 1, hosts, current);
                    }
                }
            }
            // The first value given for a host is the one ssh uses.
            option @ ("hostname" | "user" | "port") => {
                let Some(value) = words.first() else { continue };
                for &at in current.iter() {
                    let field = match option {
                        "hostname" => &mut hosts[at].hostname,
                        "user" => &mut hosts[at].user,
                        _ => &mut hosts[at].port,
                    };
                    field.get_or_insert_with(|| value.clone());
                }
            }
            _ => {}
        }
    }
}

/// An ssh config line's arguments: words separated by spaces, or in double
/// quotes.
fn ssh_words(args: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = args.trim();
    while !rest.is_empty() {
        if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            words.push(quoted[..end].to_string());
            rest = quoted.get(end + 1..).unwrap_or("").trim_start();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            words.push(rest[..end].to_string());
            rest = rest[end..].trim_start();
        }
    }
    words
}

/// An `Include`d path: `~` is your home folder, and a relative one is in
/// `base` (`~/.ssh`).
fn ssh_path(pattern: &str, base: &Path) -> PathBuf {
    if let Some(rest) = pattern.strip_prefix("~/") {
        return std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest);
    }
    let path = PathBuf::from(pattern);
    if path.is_absolute() { path } else { base.join(path) }
}

/// The files `pattern` names, its `*` and `?` matched in each part of it,
/// in order.
fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::from("/")];
    for part in pattern.components().skip_while(|c| matches!(c, std::path::Component::RootDir)) {
        let part = part.as_os_str().to_string_lossy();
        if !part.contains(['*', '?']) {
            found = found.into_iter().map(|dir| dir.join(&*part)).collect();
            continue;
        }
        let mut next = Vec::new();
        for dir in found {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            let mut names: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| !name.starts_with('.') && wildcard(&part, name))
                .collect();
            names.sort();
            next.extend(names.into_iter().map(|name| dir.join(name)));
        }
        found = next;
    }
    found.into_iter().filter(|p| p.is_file()).collect()
}

/// Whether `name` matches `pattern`, where `*` is any run of characters
/// and `?` any one.
fn wildcard(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// A connection used lately, where it was used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recent {
    /// `None` for this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(flatten)]
    pub launch: Launch,
}

/// The connections a profile's panes used last, newest first, in
/// `~/.local/state/insulr/profiles/<id>/recent-connections.json`. One
/// this Insulr can't read, as a newer Insulr's with a field it doesn't
/// know, is kept as it was, after the rest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recents(pub Vec<Recent>, Vec<serde_json::Value>);

impl Serialize for Recents {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.0.len() + self.1.len()))?;
        for recent in &self.0 {
            seq.serialize_element(recent)?;
        }
        for kept in &self.1 {
            seq.serialize_element(kept)?;
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for Recents {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut recents = Recents::default();
        for entry in Vec::<serde_json::Value>::deserialize(deserializer)? {
            match Recent::deserialize(&entry) {
                Ok(recent) => recents.0.push(recent),
                Err(_) => recents.1.push(entry),
            }
        }
        Ok(recents)
    }
}

impl Recents {
    fn path(profile: &str) -> PathBuf {
        paths::profile_state_dir(profile).join("recent-connections.json")
    }

    /// Missing or unreadable, there are none.
    pub fn load(profile: &str) -> Recents {
        let text = fs::read_to_string(Recents::path(profile)).ok();
        text.and_then(|t| serde_json::from_str(&t).ok()).map(Recents::each_once).unwrap_or_default()
    }

    /// Each connection once where it was used, the newest: two of the same
    /// can have been kept by Insulrs that filled in its shell differently.
    fn each_once(mut self) -> Recents {
        let mut seen = std::collections::HashSet::new();
        self.0.retain(|r| seen.insert((r.workspace.clone(), r.launch.command.clone())));
        self
    }

    pub fn save(&self, profile: &str) -> Result<()> {
        let path = Recents::path(profile);
        whole::write_private(&path, &serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Puts `launch` first for `workspace`.
    pub fn used(&mut self, workspace: Option<&str>, launch: &Launch) {
        self.forget(workspace, &launch.command);
        self.0.insert(0, Recent { workspace: workspace.map(String::from), launch: launch.clone() });
        self.0.truncate(MOST_RECENT);
    }

    /// Those used in workspace `from` count as used in `to`, which it was
    /// renamed to.
    pub fn rename_workspace(&mut self, from: &str, to: &str) {
        for recent in &mut self.0 {
            if recent.workspace.as_deref() == Some(from) {
                recent.workspace = Some(to.to_string());
            }
        }
    }

    pub fn forget(&mut self, workspace: Option<&str>, command: &str) {
        self.0.retain(|r| r.workspace.as_deref() != workspace || r.launch.command != command);
    }

    /// Those used in `workspace`, newest first.
    pub fn of<'a>(&'a self, workspace: Option<&'a str>) -> impl Iterator<Item = &'a Launch> + 'a {
        self.0.iter().filter(move |r| r.workspace.as_deref() == workspace).map(|r| &r.launch)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::child::tests::write_script;
    use crate::formats::fixtures::{self, every};

    /// Each place a connection's shell can be kept.
    pub(crate) fn every_keep() -> Vec<Keep> {
        every(|keep| match keep {
            None => Some(Keep::Here),
            Some(Keep::Here) => Some(Keep::There),
            Some(Keep::There) => None,
        })
    }

    /// Each thing a click on a file's path in a connection pane can do.
    pub(crate) fn every_file_links() -> Vec<FileLinks> {
        every(|links| match links {
            None => Some(FileLinks::Ask),
            Some(FileLinks::Ask) => Some(FileLinks::Fetch),
            Some(FileLinks::Fetch) => Some(FileLinks::Here),
            Some(FileLinks::Here) => Some(FileLinks::Copy),
            Some(FileLinks::Copy) => None,
        })
    }

    /// A launch with every field written, kept as `keep` says.
    pub(crate) fn launch(keep: Keep) -> Launch {
        Launch {
            name: "devbox".into(),
            command: "ssh -t {env} devbox {login-shell}".into(),
            env: "-o SendEnv={name}".into(),
            source: "SSH hosts".into(),
            remote_sh: "ssh -T devbox sh".into(),
            tunnel: "ssh -N -D 127.0.0.1:{port} devbox".into(),
            forward: "ssh -N -R {remote}:{local} devbox".into(),
            waypipe: "-c zstd".into(),
            sound: true,
            keep,
        }
    }

    #[test]
    fn every_released_version_loads() {
        fixtures::released::<File>(env!("CARGO_MANIFEST_DIR"), &formats::CONNECTIONS);
    }

    /// Every key and variant, each with a value that's written.
    #[test]
    fn every_key_and_variant_is_in_the_current_version() {
        let keeps = every_keep();
        let connections = every_file_links()
            .into_iter()
            .enumerate()
            .map(|(i, file_links)| (keeps[i % keeps.len()], file_links))
            .map(|(keep, file_links)| Connection {
                name: format!("devbox {} {}", keep.name(), file_links.name()),
                command: "ssh -t {env} devbox {login-shell}".into(),
                detail: "the build machine".into(),
                env: "-o SendEnv={name}".into(),
                shells: "zsh bash".into(),
                remote_sh: "ssh -T devbox sh".into(),
                tunnel: "ssh -N -D 127.0.0.1:{port} devbox".into(),
                forward: "ssh -N -R {remote}:{local} devbox".into(),
                waypipe: "-c zstd".into(),
                sound: true,
                keep,
                color: "teal".into(),
                file_links: Some(file_links),
            })
            .collect();
        let source = Source {
            builtin: "ssh".into(),
            title: "Build machines".into(),
            list: "cat ~/.machines".into(),
            name: "{1}".into(),
            detail: "{2}".into(),
            status: "{3}".into(),
            command: "ssh -t {env} {1} {login-shell}".into(),
            env: "-o SendEnv={name}".into(),
            icon: "network-server-symbolic".into(),
            shells: "zsh bash".into(),
            report: false,
            remote_sh: "ssh -T {1} sh".into(),
            tunnel: "ssh -N -D 127.0.0.1:{port} {1}".into(),
            forward: "ssh -N -R {remote}:{local} {1}".into(),
            waypipe: "-c zstd".into(),
            sound: true,
            host: "{1}".into(),
            list_timeout_seconds: 30,
            enabled: false,
            file_links: Some(FileLinks::Fetch),
        };
        let file = File { connections, sources: vec![source] };
        fixtures::current(env!("CARGO_MANIFEST_DIR"), &formats::CONNECTIONS, &[file]);
    }

    #[test]
    fn file_links_are_the_saved_connections_else_its_sources() {
        let mut file: File = toml::from_str(
            r#"
            [[connection]]
            name = "prod"
            command = "ssh -t prod"
            file_links = "copy"
            "#,
        )
        .unwrap();
        let prod = Item::saved(&file.connections[0]).launch();
        assert_eq!(file.file_links_of(&prod), Some(FileLinks::Copy));
        let ssh = file.sources().into_iter().find(|s| s.builtin == SSH).unwrap();
        let devbox = items(&ssh, "devbox\n").0[0].launch();
        assert_eq!(file.file_links_of(&devbox), None);
        // kept on the source, as only what differs from the built-in one
        let kept = file.remember_file_links(&devbox, FileLinks::Fetch);
        assert_eq!(kept, Some(LinksKept::Source(ssh.title.clone())));
        assert_eq!(file.file_links_of(&devbox), Some(FileLinks::Fetch));
        assert_eq!(
            file.sources,
            [Source { builtin: SSH.into(), file_links: Some(FileLinks::Fetch), ..Source::default() }]
        );
        // a saved connection keeps its own, whatever its source says
        assert_eq!(file.remember_file_links(&prod, FileLinks::Here), Some(LinksKept::Saved("prod".into())));
        assert_eq!(file.file_links_of(&prod), Some(FileLinks::Here));
        // and goes by its source's while it has none
        file.connections.push(Connection {
            name: "box".into(),
            command: devbox.command.clone(),
            ..Connection::default()
        });
        assert_eq!(file.file_links_kept_by(&devbox), Some(LinksKept::Saved("box".into())));
        assert_eq!(file.file_links_of(&devbox), Some(FileLinks::Fetch));
        // a command no source could have made has nothing to keep it
        let typed = Launch { name: "mosh x".into(), command: "mosh x".into(), ..Launch::default() };
        assert_eq!((file.file_links_kept_by(&typed), file.remember_file_links(&typed, FileLinks::Copy)), (None, None));
    }

    #[test]
    fn expands_fields() {
        let line = "app-db-1\tpostgres:16\tUp 2 hours";
        assert_eq!(expand("{1}", line), "app-db-1");
        assert_eq!(expand("{2} · {3}", line), "postgres:16 · Up 2 hours");
        assert_eq!(expand("{2..}", line), "postgres:16 Up 2 hours");
        assert_eq!(expand("{9}", line), "");
        // quoted only when needed, unless raw
        assert_eq!(expand_command("docker exec -it {1} sh", line).unwrap(), "docker exec -it app-db-1 sh");
        assert_eq!(expand_command("echo {3}", line).unwrap(), "echo 'Up 2 hours'");
        assert_eq!(expand_command("echo {r3}", line).unwrap(), "echo Up 2 hours");
        assert_eq!(expand_command("x {9}", line).unwrap(), "x ''");
        assert_eq!(expand_command("echo {}", "it's").unwrap(), r"echo 'it'\''s'");
        // without tabs, runs of spaces separate fields
        assert_eq!(expand("{2}/{1}", "web-7d9   default  Running"), "default/web-7d9");
        // other braces stay
        assert_eq!(expand("{{.Names}} {a} {1x} {0} {", "one"), "{{.Names}} {a} {1x} {0} {");
        assert_eq!(expand_command("awk '{print $1}' {1}", "f").unwrap(), "awk '{print $1}' f");
        // one that starts a word with a dash would be an option, however it's
        // quoted, and stays fine where it's part of a word, or shown
        let dashed = "-oProxyCommand=sh x\t-";
        assert_eq!(expand_command("ssh {2}", "devbox\t-"), Err("-".into()));
        for template in ["ssh {1}", "ssh {}", "ssh {1..}", "{1}", "sh -c 'ssh '{1}", "x {9}{1}", "a;{1}", "ssh -- {1}"]
        {
            assert!(expand_command(template, dashed).is_err(), "{template}");
        }
        assert_eq!(expand_command("ssh --name={2} me@{2}", dashed).unwrap(), "ssh --name=- me@-");
        assert_eq!(expand_command("ssh {r1}", dashed).unwrap(), "ssh -oProxyCommand=sh x");
        assert_eq!(expand("{1} {2}", dashed), "-oProxyCommand=sh x -");
    }

    #[test]
    fn lists_lines() {
        let docker = built_in().into_iter().find(|s| s.builtin == "docker").unwrap();
        let (items, left_out) = items(&docker, "app-db-1\tpostgres:16\tUp 2 hours\n\n web \tnginx\tUp\r\n");
        assert_eq!((items.len(), left_out.len()), (2, 0));
        assert_eq!(items[0].name, "app-db-1");
        assert_eq!((items[0].detail.as_str(), items[0].status.as_str()), ("postgres:16", "Up 2 hours"));
        let shell = shell_command(DEFAULT_SHELLS, true);
        assert_eq!(items[0].command, format!("docker exec -it {{env}} app-db-1 {shell}"));
        let launch = items[0].launch();
        let secrets = ["GH_TOKEN".to_string(), "NPM_TOKEN".into()];
        // with no directory to start in, the place for one goes
        let shell = with_directory(&shell, None);
        assert!(!shell.contains(CD));
        assert_eq!(
            launch.words_in(&secrets, ShellStart::default(), None)[2],
            format!("docker exec -it -e GH_TOKEN -e NPM_TOKEN app-db-1 {shell}")
        );
        assert_eq!(launch.words_in(&[], ShellStart::default(), None)[2], format!("docker exec -it app-db-1 {shell}"));
        assert_eq!(items[0].source, "Docker containers");
        // a name template giving nothing falls back to the line
        let bare = Source { name: "{5}".into(), command: "x".into(), ..Source::default() };
        assert_eq!(super::items(&bare, "only").0[0].name, "only");
    }

    #[test]
    fn a_listed_value_is_never_an_option() {
        let of = |id: &str| built_in().into_iter().find(|s| s.builtin == id).unwrap();
        // nothing is wrong with a dash that's only shown
        let (items, left_out) = super::items(&of("docker"), "-v/:/host\tpostgres:16\tUp\nweb\t-\t-\n");
        assert_eq!(items.iter().map(|i| (i.name.as_str(), i.detail.as_str())).collect::<Vec<_>>(), [("web", "-")]);
        assert_eq!(
            left_out.iter().map(LeftOut::to_string).collect::<Vec<_>>(),
            ["\"-v/:/host\" is left out: it starts with a dash, so its command would take it for an option"]
        );
        let (items, left_out) = super::items(&of("kubernetes"), "web\t--kubeconfig=/tmp/x\n");
        assert!(
            items.is_empty() && left_out[0].to_string().starts_with("\"web\" is left out: \"--kubeconfig=/tmp/x\"")
        );
        for source in built_in().iter().filter(|s| s.builtin != SHELLS) {
            let (items, left_out) = super::items(source, "-oProxyCommand=sh\tx\ty\n");
            assert_eq!((items.len(), left_out.len()), (0, 1), "{}", source.title);
        }
        // nor is one taken from a command that's typed out
        let typed = |command: &str| Launch { command: command.into(), ..Launch::default() };
        let reaches = |command: &str| remote_sh_of(&typed(command), &built_in());
        assert!(reaches("ssh devbox").is_some());
        assert_eq!((reaches("ssh -v"), host_of(&typed("ssh -v"), &built_in())), (None, None));
    }

    #[test]
    fn built_in_sources_change_and_come_back() {
        let mut file: File = toml::from_str(
            r#"
            [[connection]]
            name = "prod db"
            command = "ssh -t prod psql"

            [[source]]
            builtin = "docker"
            enabled = false

            [[source]]
            title = "Toolbx"
            list = "toolbox list -c"
            name = "{2}"
            command = "toolbox enter {2}"

            [[source]]
            builtin = "ssh"
            command = "mosh {1}"
            "#,
        )
        .unwrap();
        let sources = file.sources();
        let ids: Vec<&str> =
            sources.iter().map(|s| if s.builtin.is_empty() { s.title.as_str() } else { s.builtin.as_str() }).collect();
        assert_eq!(ids, ["docker", "Toolbx", "ssh", "podman", "sbx", "kubernetes", "shells"]);
        assert!(!sources[0].enabled);
        assert_eq!(sources[0].list, built_in()[1].list);
        assert_eq!((sources[2].command.as_str(), sources[2].title.as_str()), ("mosh {1}", "SSH hosts"));
        assert!(sources[2].reads_ssh_config());

        // kept as changes; unchanged ones at the end are left out
        file.set_sources(&sources);
        let kept: Vec<String> = file.sources.iter().map(|s| format!("{}{}", s.builtin, s.title)).collect();
        assert_eq!(kept, ["docker", "Toolbx", "ssh"]);
        assert_eq!(file.sources[2], Source { builtin: "ssh".into(), command: "mosh {1}".into(), ..Source::default() });
        let text = toml::to_string_pretty(&file).unwrap();
        assert_eq!(toml::from_str::<File>(&text).unwrap(), file);

        // nothing changed: nothing kept
        let mut plain = File::default();
        plain.set_sources(&plain.sources());
        assert!(plain.sources.is_empty());
        assert!(!toml::to_string_pretty(&plain).unwrap().contains("source"));
        // a built-in one moved first stays, with those before it in order
        let mut moved = File::default();
        let mut order = moved.sources();
        order.rotate_left(2);
        moved.set_sources(&order);
        let kept: Vec<&str> = moved.sources.iter().map(|s| s.builtin.as_str()).collect();
        assert_eq!(kept, ["podman", "sbx", "kubernetes", "shells"]);
        let ids: Vec<String> = moved.sources().into_iter().map(|s| s.builtin).collect();
        assert_eq!(ids, ["podman", "sbx", "kubernetes", "shells", "ssh", "docker"]);
    }

    #[test]
    fn copies_of_built_in_sources() {
        let mut file = File::default();
        let mut sources = file.sources();
        let mut copy = sources[0].clone();
        copy.title = "SSH over mosh".into();
        copy.command = "mosh {1}".into();
        sources.insert(1, copy);
        file.set_sources(&sources);
        let kept: Vec<(&str, &str)> = file.sources.iter().map(|s| (s.builtin.as_str(), s.title.as_str())).collect();
        assert_eq!(kept, [("ssh", ""), ("ssh", "SSH over mosh")]);
        let back: File = toml::from_str(&toml::to_string_pretty(&file).unwrap()).unwrap();
        let again = back.sources();
        let titles: Vec<&str> = again.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "SSH hosts",
                "SSH over mosh",
                "Docker containers",
                "Podman containers",
                "Docker Sandboxes",
                "Kubernetes pods",
                "Shells on this computer"
            ]
        );
        // it still reads ssh's config, with its own command
        assert!(again[1].reads_ssh_config());
        assert_eq!(again[1].command, "mosh {1}");
    }

    #[test]
    fn connections_saved_and_sources_turned_off_by_name() {
        let mut file = File::default();
        let prod = |command: &str| Connection { name: "prod".into(), command: command.into(), ..Connection::default() };
        file.keep_connection(prod("ssh prod"));
        file.keep_connection(Connection { name: "db".into(), ..prod("ssh -t db psql") });
        // one of the same name is replaced where it is
        file.keep_connection(Connection { detail: "the new one".into(), ..prod("ssh prod2") });
        let kept: Vec<(&str, &str)> = file.connections.iter().map(|c| (c.name.as_str(), c.command.as_str())).collect();
        assert_eq!(kept, [("prod", "ssh prod2"), ("db", "ssh -t db psql")]);
        assert_eq!(file.connections[0].detail, "the new one");
        assert!(file.forget_connection("prod"));
        assert!(!file.forget_connection("prod"));
        assert_eq!(file.connections.len(), 1);

        // a built-in source by its id, kept as Sources… keeps it
        assert_eq!(file.enable_source("podman", false).unwrap(), "Podman containers");
        let kept: Vec<&str> = file.sources.iter().map(|s| s.builtin.as_str()).collect();
        assert_eq!(kept, ["ssh", "docker", "podman"]);
        assert_eq!(file.sources[2], Source { builtin: "podman".into(), enabled: false, ..Source::default() });
        let text = toml::to_string_pretty(&file).unwrap();
        assert!(text.ends_with("[[source]]\nbuiltin = \"podman\"\nenabled = false\n"), "{text}");
        // or by its title, in capitals or not; on again, nothing is kept
        file.enable_source("podman CONTAINERS", true).unwrap();
        assert!(file.sources.is_empty());

        // a copy has its built-in one's id, so it's named by its title
        let mut sources = file.sources();
        sources.insert(1, Source { title: "SSH over mosh".into(), command: "mosh {1}".into(), ..sources[0].clone() });
        file.set_sources(&sources);
        let refused = file.enable_source("ssh", false).unwrap_err().to_string();
        assert!(refused.contains("SSH hosts, SSH over mosh"), "{refused}");
        file.enable_source("SSH over mosh", false).unwrap();
        let off: Vec<String> = file.sources().into_iter().filter(|s| !s.enabled).map(|s| s.title).collect();
        assert_eq!(off, ["SSH over mosh"]);
        assert!(file.enable_source("Toolbx", false).is_err());
    }

    /// `{shell}` run here: the shell it picks reports what it runs, the
    /// reporter left out.
    #[test]
    fn container_shells_report() {
        use std::io::{Read, Write};
        use std::process::Stdio;
        use std::time::{Duration, Instant};
        let mut child = Command::new("sh")
            .args(["-c", &with_directory(&shell_command("bash", true), None)])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // cat reads on from where bash did, and so runs until that's closed.
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"cat\n").unwrap();
        let mut out = child.stdout.take().unwrap();
        let mut next = || {
            // It can take over a minute to come on a busy machine.
            let until = Instant::now() + Duration::from_secs(300);
            let (mut seen, mut byte) = (Vec::new(), [0]);
            while !seen.ends_with(b"\x1b\\") {
                let left = until.saturating_duration_since(Instant::now());
                let comes = !left.is_zero() && crate::fds::wait_readable(&out, Some(left)).unwrap();
                if !comes || out.read(&mut byte).unwrap() == 0 {
                    break;
                }
                seen.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&seen);
            let value = text.split_once("usage=").and_then(|(_, v)| v.strip_suffix("\x1b\\"))?;
            Some(crate::report::Reading::parse(value).unwrap().processes)
        };
        let mut counted = Vec::new();
        // The first reports can come before bash has started cat.
        while counted.len() < 20 && counted.last().is_none_or(|processes| *processes < 2) {
            let Some(processes) = next() else { break };
            counted.push(processes);
        }
        drop(input);
        let _ = child.kill();
        let _ = child.wait();
        assert!(!counted.is_empty(), "no usage report came");
        // bash and its cat
        assert_eq!(counted.last(), Some(&2), "{counted:?}");
    }

    #[test]
    fn remote_sh_from_commands_kept_without_it() {
        let sources = built_in();
        let launch = |command: &str| Launch { name: "x".into(), command: command.into(), ..Launch::default() };
        // as SSH hosts connected before `{shell}`, and as they do now
        assert_eq!(remote_sh_of(&launch("ssh {env} devbox"), &sources).unwrap(), "ssh -T -o BatchMode=yes devbox sh");
        let now = items(sources.iter().find(|s| s.builtin == SSH).unwrap(), "devbox").0[0].launch();
        assert_eq!(
            remote_sh_of(&Launch { remote_sh: String::new(), ..now }, &sources).unwrap(),
            "ssh -T -o BatchMode=yes devbox sh"
        );
        // a container's, with the shell it ran before
        let old = "docker exec -it {env} 'my box' sh -c 'command -v bash >/dev/null && exec bash || exec sh'";
        assert_eq!(remote_sh_of(&launch(old), &sources).unwrap(), "docker exec -i 'my box' sh");
        let pod = format!("kubectl exec -it -n web api-1 -- {}", shell_command("", true));
        assert_eq!(remote_sh_of(&launch(&pod), &sources).unwrap(), "kubectl exec -i -n web api-1 -- sh");
        // typed without {env}, as a source's command would be without any
        assert_eq!(remote_sh_of(&launch("ssh devbox"), &sources).unwrap(), "ssh -T -o BatchMode=yes devbox sh");
        assert_eq!(remote_sh_of(&launch("ssh -t devbox"), &sources).unwrap(), "ssh -T -o BatchMode=yes devbox sh");
        assert_eq!(remote_sh_of(&launch("docker exec -it box bash"), &sources).unwrap(), "docker exec -i box sh");
        // its own wins, and a command no source makes has none
        let own = Launch { remote_sh: "ssh other sh".into(), ..launch("ssh {env} devbox") };
        assert_eq!(remote_sh_of(&own, &sources).unwrap(), "ssh other sh");
        assert_eq!(remote_sh_of(&launch("mosh devbox"), &sources), None);
        assert_eq!(remote_sh_of(&launch("ssh {env} a b"), &sources), None);
    }

    #[test]
    fn a_listed_connection_is_found_among_the_saved_ones() {
        let saved = |name: &str, command: &str| Connection {
            name: name.into(),
            command: command.into(),
            ..Connection::default()
        };
        let connections =
            vec![saved("db", "docker exec -it db {shell}"), saved("one", "ssh devbox"), saved("other", "ssh devbox")];
        let file = File { connections, ..File::default() };
        for connection in &file.connections {
            assert_eq!(file.saved_as(&Item::saved(connection)), Some(connection));
        }
        // As one used lately is listed, by a name of its own.
        let recent = Item { name: "lately".into(), ..Item::saved(&file.connections[0]) };
        assert_eq!(file.saved_as(&recent), Some(&file.connections[0]));
        assert_eq!(file.saved_as(&Item::saved(&saved("db", "docker exec -it web {shell}"))), None);
    }

    /// `command` as an earlier Insulr wrote it in a file, whose usage report
    /// was another script.
    fn as_before(command: &str) -> String {
        let before = command.replace("LC_ALL=C exec awk", "exec awk").replace("lastidle = idle;", "");
        assert_ne!(before, command);
        before
    }

    #[test]
    fn a_shell_an_earlier_insulr_filled_in_is_still_that_shell() {
        // The loop is as 0.1.0 has it in files. One that changes has to be
        // found as it is here as well.
        let tries = r#"for s in login zsh bash; do if [ "$s" = login ]; then s=$(grep "^$(id -un 2>/dev/null):" /etc/passwd 2>/dev/null | cut -d: -f7); fi; case "${s##*/}" in ""|sh|ash|dash|nologin|false) continue;; esac; command -v "$s" >/dev/null 2>&1 && exec "$s""#;
        assert_eq!(shell_command("", false), format!("sh -c '{CD}{tries}; done; exec sh'"));
        assert_eq!(login_shell_command("", false), shell_quote(&format!("sh -c '{CD}{tries} -l; done; exec sh -l'")));

        let read = |command: &str| {
            let said = serde_json::json!({ "name": "x", "command": command });
            serde_json::from_value::<Launch>(said).unwrap().command
        };
        let saved = |command: &str| Connection { command: command.into(), ..Connection::default() }.folded();
        for command in ["ssh -t {env} devbox {login-shell}", "docker exec -it {env} web {shell}", "a {shell} b"] {
            for shells in ["", "fish login"] {
                let now = with_shells(command, shells, true);
                assert_eq!(read(&as_before(&now)), now);
                let quiet = with_shells(command, shells, false);
                let own = format!("ssh devbox {}", shell_quote("sh -c 'for s in a; do b; done'"));
                for as_is in [now.as_str(), &quiet, "ssh devbox", &own] {
                    assert_eq!(read(as_is), as_is);
                }
                // A saved one keeps the short form.
                let short = Connection { command: command.into(), shells: shells.into(), ..Connection::default() };
                assert_eq!((&saved(&as_before(&now)), &saved(&now)), (&short, &short));
                assert_eq!((short.clone().folded(), saved(&quiet).command), (short, quiet));
                // One changed by hand is a command like any other.
                for (was, is) in
                    [("for s in ", "reboot; for s in "), ("exec sh", "reboot; exec sh"), ("$$;", "$$; id;")]
                {
                    let changed = as_before(&now).replace(was, is);
                    assert_eq!((read(&changed), saved(&changed).command), (changed.clone(), changed));
                }
            }
        }
    }

    #[test]
    fn a_connection_saved_before_is_the_one_its_source_lists() {
        let sources = built_in();
        let listed = items(sources.iter().find(|s| s.builtin == SSH).unwrap(), "devbox").0.remove(0);
        // As a file has it from when saving one wrote the whole script.
        let saved = Connection { detail: String::new(), ..listed.clone().to_saved() };
        let written = Connection { command: as_before(&listed.command), ..saved.clone() };
        assert_eq!(written.folded(), saved);
        assert_eq!((saved.command.as_str(), saved.shells.as_str()), ("ssh -t {env} devbox {login-shell}", ""));

        // It has all that its source gave it, and nothing else.
        assert!(!saved.remote_sh.is_empty() && !has_its_own(&saved, &sources));
        for own in [
            Connection { waypipe: "-c zstd".into(), ..saved.clone() },
            Connection { shells: "fish".into(), ..saved.clone() },
            Connection { env: "-o SetEnv={name}".into(), ..saved.clone() },
            Connection { command: "mosh devbox".into(), ..saved.clone() },
        ] {
            assert!(has_its_own(&own, &sources), "{own:?}");
        }
        assert!(!has_its_own(&Connection { command: "mosh devbox".into(), ..Connection::default() }, &sources));

        let item = Item::saved(&saved);
        assert_eq!((item.command.as_str(), item.detail.as_str()), (listed.command.as_str(), "ssh devbox"));
        let file = File { connections: vec![saved.clone()], ..File::default() };
        assert_eq!(file.saved_as(&listed), Some(&saved));
        // so it's connected again when it drops, as the one listed is
        let command = item.launch().command_anywhere(&[], ShellStart::default());
        assert_eq!(crate::reconnect::reaches(&command).as_deref(), Some("devbox"));

        // Used before and since, it was used once.
        let launch = |command: String| Launch { command, ..listed.launch() };
        let used = [launch(listed.command.clone()), launch(as_before(&listed.command)), launch("ssh other".into())];
        let used = used.map(|launch| Recent { workspace: None, launch });
        let recents: Recents = serde_json::from_str(&serde_json::to_string(&used).unwrap()).unwrap();
        let commands: Vec<_> = recents.each_once().0.into_iter().map(|r| r.launch.command).collect();
        assert_eq!(commands, [listed.command, "ssh other".into()]);
    }

    #[test]
    fn commands_are_shown_as_they_would_be_typed() {
        let sources = built_in();
        let listed = |id: &str, line: &str| {
            let source = sources.iter().find(|s| s.builtin == id).unwrap();
            items(source, line).0.remove(0).command
        };
        for (command, short) in [
            (listed(SSH, "devbox"), "ssh devbox"),
            (as_before(&listed(SSH, "devbox")), "ssh devbox"),
            (listed("docker", "web\tnginx\tUp"), "docker exec -it web sh"),
            (listed("kubernetes", "api-1\tweb"), "kubectl exec -it -n web api-1 -- sh"),
            (listed(SHELLS, "zsh\t/bin/zsh\t"), "SHELL=/bin/zsh exec /bin/zsh"),
            ("ssh -t {env} -p 22 devbox {login-shell}".into(), "ssh -p 22 devbox"),
            ("ssh -t devbox htop".into(), "ssh -t devbox htop"),
            ("mosh devbox -- {shell}".into(), "mosh devbox -- sh"),
            // a shell of its own is part of what it does
            (with_shells("ssh -t devbox {login-shell}", "fish", true), "ssh -t devbox fish"),
        ] {
            assert_eq!(shown(&command), short);
        }
        // to run by hand, a container's still finds the shell there is
        assert_eq!(by_hand(&listed(SSH, "devbox").replace("{env}", "-o SendEnv=A")), "ssh -o SendEnv=A devbox");
        let web = "docker exec -it web {shell}";
        assert_eq!(by_hand(&with_shells(web, "", true)), with_directory(&with_shells(web, "", false), None));
        assert_eq!(by_hand("ssh -t devbox htop"), "ssh -t devbox htop");
    }

    #[test]
    fn a_command_with_odd_braces_gives_no_fields() {
        for template in ["run }x{", "run {50000000}", "run {0}", "run {}"] {
            assert_eq!(fields_of(template, "run now"), None, "{template}");
        }
        assert_eq!(fields_of("run a{2}b", "run axb"), Some(vec![String::new(), "x".into()]));
    }

    #[test]
    fn programs_are_run_as_the_source_says() {
        let mut sources = built_in();
        let launch = |command: &str| Launch { name: "x".into(), command: command.into(), ..Launch::default() };
        // over ssh a socket has a channel of its own, and nowhere else
        let forward = forward_of(&launch("ssh devbox"), &sources).unwrap();
        assert_eq!(forward, "ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes -R {remote}:{local} devbox");
        assert_eq!(
            forward_on(&forward, "/tmp/insulr-00/wp", "/run/user/1000/it's/wp"),
            r"ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes -R /tmp/insulr-00/wp:'/run/user/1000/it'\''s/wp' devbox"
        );
        assert_eq!(forward_of(&launch("docker exec -it box bash"), &sources), None);
        // options and sound are the source's until the connection has its own
        assert_eq!(waypipe_of(&launch("ssh devbox"), &sources), None);
        assert!(!sound_of(&launch("ssh devbox"), &sources));
        let ssh = sources.iter_mut().find(|s| s.builtin == SSH).unwrap();
        (ssh.waypipe, ssh.sound) = ("-c zstd".into(), true);
        assert_eq!(waypipe_of(&launch("ssh devbox"), &sources).unwrap(), "-c zstd");
        assert!(sound_of(&launch("ssh devbox"), &sources));
        assert!(!sound_of(&launch("docker exec -it box bash"), &sources));
        let own = Launch { waypipe: "--no-gpu".into(), forward: "fwd {remote} {local}".into(), ..launch("ssh devbox") };
        assert_eq!(waypipe_of(&own, &sources).unwrap(), "--no-gpu");
        assert_eq!(forward_of(&own, &sources).unwrap(), "fwd {remote} {local}");
        assert!(sound_of(&Launch { sound: true, ..launch("mosh devbox") }, &sources));
    }

    #[test]
    fn a_connection_says_which_host_keeps_its_shells() {
        let mut sources = built_in();
        let launch = |command: &str| Launch { name: "x".into(), command: command.into(), ..Launch::default() };
        // ssh's destination is the host, however the connection came about
        let listed = &items(sources.iter().find(|s| s.builtin == SSH).unwrap(), "devbox\tme@devbox.example.org").0[0];
        assert_eq!(host_of(&listed.launch(), &sources).as_deref(), Some("devbox"));
        assert_eq!(host_of(&launch("ssh me@build.example.org"), &sources).as_deref(), Some("me@build.example.org"));
        assert_eq!(host_of(&launch("ssh -t devbox bash -l"), &sources).as_deref(), Some("devbox"));
        assert_eq!(host_of(&launch("docker exec -it box bash"), &sources), None);
        assert_eq!(host_of(&launch("ssh -oProxyCommand=id"), &sources), None);
        // a source of one's own names it from its fields
        let own = Source { command: "mosh {1}".into(), host: "{1}.lan".into(), ..Source::default() };
        sources.insert(0, own);
        assert_eq!(host_of(&launch("mosh build"), &sources).as_deref(), Some("build.lan"));
        // nothing is kept there unless the connection says so
        let kept: Launch = serde_json::from_str(r#"{"name":"x","command":"ssh devbox","keep":"there"}"#).unwrap();
        assert_eq!((kept.keep, launch("ssh devbox").keep), (Keep::There, Keep::Here));
        assert!(!serde_json::to_string(&launch("ssh devbox")).unwrap().contains("keep"));
        assert!(serde_json::to_string(&kept).unwrap().contains(r#""keep":"there""#));
        // the built-in source keeps its host unless the file changes it
        let ssh = Source { builtin: SSH.into(), ..Source::default() }.resolved().unwrap();
        assert_eq!(ssh.host, "{1}");
        assert_eq!(Source::changes(&ssh).host, "");
        let changed = Source { host: "{1}.lan".into(), ..ssh };
        assert_eq!(Source::changes(&changed).host, "{1}.lan");
        let file: File = toml::from_str("[[source]]\nbuiltin = \"ssh\"\nhost = \"{1}.lan\"\n").unwrap();
        assert_eq!(file.sources[0].resolved().unwrap().host, "{1}.lan");
    }

    #[test]
    fn tunnels_come_from_the_source() {
        let sources = built_in();
        let launch = |command: &str| Launch { name: "x".into(), command: command.into(), ..Launch::default() };
        let ssh = "ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes -D 127.0.0.1:{port} devbox";
        // a host listed, one typed out, and one kept from before tunnels
        let listed = items(sources.iter().find(|s| s.builtin == SSH).unwrap(), "devbox").0[0].launch();
        assert_eq!(listed.tunnel, ssh);
        assert_eq!(tunnel_of(&launch("ssh -t devbox"), &sources).unwrap(), ssh);
        assert_eq!(tunnel_of(&launch("ssh {env} devbox"), &sources).unwrap(), ssh);
        assert_eq!(tunnel_on(ssh, 41000), ssh.replace("{port}", "41000"));
        // a sandbox, through its ssh endpoint, its name quoted
        let sbx = sources.iter().find(|s| s.builtin == SBX).unwrap();
        let tunnel = &items(sbx, "my box\tclaude\trunning\t/src").0[0].tunnel;
        assert!(tunnel.starts_with("ssh -F none -o User=_default_user_ -o 'ProxyCommand=sbx ssh proxy %n' "));
        assert!(tunnel.ends_with(" -D 127.0.0.1:{port} 'my box'.sbx"), "{tunnel}");
        // none for a source without one, and a connection's own wins
        assert_eq!(tunnel_of(&launch("docker exec -it box bash"), &sources), None);
        let own = Launch { tunnel: "my-tunnel {port}".into(), ..launch("ssh devbox") };
        assert_eq!(tunnel_of(&own, &sources).unwrap(), "my-tunnel {port}");
        // a built-in source's, changed, is kept as a change
        let changed = Source { tunnel: "autossh -N -D 127.0.0.1:{port} {1}".into(), ..sbx.clone() };
        assert_eq!(Source::changes(&changed).tunnel, changed.tunnel);
        assert_eq!(Source::changes(sbx).tunnel, "");
        let resolved = Source { builtin: SBX.into(), tunnel: changed.tunnel.clone(), ..Source::default() }.resolved();
        assert_eq!(resolved.unwrap().tunnel, changed.tunnel);
    }

    /// Runs `command` with sh, with `here`, which prints the directory it
    /// runs in, as the shell to start, and says what it printed.
    fn ran_in(command: &str) -> String {
        let bin = std::env::temp_dir().join(format!("insulr-cd-test-{}", std::process::id()));
        fs::create_dir_all(&bin).unwrap();
        write_script(&bin.join("here"), "#!/bin/sh\npwd\n");
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out = Command::new("sh").args(["-c", command]).env("PATH", path).current_dir("/").output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn shells_start_in_the_directory_given() {
        let dir = std::env::temp_dir().join(format!("insulr-cd-test-{} a b", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_str().unwrap();
        // Without the report, which would wait on the shell until the test
        // has reaped it.
        let shell = with_shells("{shell}", "here", false);
        assert_eq!(ran_in(&with_directory(&shell, Some(dir))), dir);
        assert_eq!(ran_in(&with_directory(&shell, None)), "/");
        // as ssh hands a login shell's command to the shell at the other end
        let login = with_shells("eval {login-shell}", "here", false).replace(" -l", "");
        assert_eq!(ran_in(&with_directory(&login, Some(dir))), dir);
        // with it, the directory comes first all the same
        let cd = format!("sh -c 'cd \"{dir}\" 2>/dev/null; (set -- $$;");
        assert!(with_directory(&with_shells("{shell}", "", true), Some(dir)).starts_with(&cd));
        // one that's gone, or relative, or that would need escaping, isn't
        // changed to, and the shell starts where it would have
        assert_eq!(ran_in(&with_directory(&shell, Some("/no/such/directory"))), "/");
        assert_eq!(with_directory(&shell, Some("tmp")), with_directory(&shell, None));
        for odd in ["/tmp/it's", "/tmp/a\"b", "/tmp/$(id)", "/tmp/`id`", "/tmp/a\\b", "/tmp/a!b", "/tmp/a\nb"] {
            assert_eq!(with_directory(&shell, Some(odd)), with_directory(&shell, None), "{odd}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn container_shells() {
        // only words that are safe between the script's quotes
        assert!(shell_command("zsh fish", false).contains("for s in zsh fish;"));
        assert!(shell_command("zsh 'x;", false).contains("for s in zsh;"));
        assert_eq!(shell_command("", true), shell_command(DEFAULT_SHELLS, true));
        // a source's own shells take the built-in one's place
        let sbx = Source { builtin: SBX.into(), shells: "fish".into(), ..Source::default() }.resolved().unwrap();
        assert!(items(&sbx, "box").0[0].command.ends_with(&shell_command("fish", true)));
        assert_eq!(Source::changes(&sbx).shells, "fish");
    }

    #[test]
    fn reads_docker_sandboxes() {
        // as sbx 0.47 prints none
        assert_eq!(sandbox_lines("{\n  \"sandboxes\": []\n}\n").as_deref(), Some(""));
        let wrapped = r#"{"sandboxes": [
            {"name": "claude-app", "agent": "claude", "status": "running", "workspace": "/home/me/src/app", "ports": []},
            {"id": "sbx_1", "state": "stopped"},
            {"agent": "nameless"}
        ]}"#;
        assert_eq!(
            sandbox_lines(wrapped).unwrap(),
            "claude-app\tclaude\trunning\t/home/me/src/app\nsbx_1\t\tstopped\t"
        );
        let bare = r#"[{"Name": "s", "Agent": "codex", "Status": "running", "workspaces": ["/a", {"path": "/b"}]}]"#;
        assert_eq!(sandbox_lines(bare).unwrap(), "s\tcodex\trunning\t/a, /b");
        assert_eq!(sandbox_lines(r#"{"data": [{"sandbox_name": "d"}]}"#).unwrap(), "d\t\t\t");
        assert_eq!(sandbox_lines("NAME   AGENT\nbox    claude"), None);

        let sbx = built_in().into_iter().find(|s| s.builtin == SBX).unwrap();
        let listed = items(&sbx, wrapped).0;
        let shown: Vec<(&str, &str, &str)> =
            listed.iter().map(|i| (i.name.as_str(), i.detail.as_str(), i.status.as_str())).collect();
        // parts of the detail that came out empty are left out
        assert_eq!(shown, [("claude-app", "claude, /home/me/src/app", "running"), ("sbx_1", "", "stopped")]);
        assert_eq!(
            listed[0].command,
            format!("sbx exec -it {{env}} claude-app {}", shell_command(DEFAULT_SHELLS, true))
        );
        // a command of your own in its place may print lines
        assert_eq!(items(&sbx, "mine\tagent").0[0].name, "mine");
    }

    #[test]
    fn unknown_fields_are_refused() {
        assert!(toml::from_str::<File>("[[source]]\ntittle = \"x\"").is_err());
        // A connection a workspace keeps, or a request carries, too.
        let launch = r#"{"name":"box","command":"ssh box""#;
        assert!(serde_json::from_str::<Launch>(&format!("{launch}}}")).is_ok());
        assert!(serde_json::from_str::<Launch>(&format!(r#"{launch},"relay":"far"}}"#)).is_err());
        assert!(serde_json::from_str::<Recent>(&format!(r#"{launch},"workspace":"app1"}}"#)).is_ok());
        assert!(serde_json::from_str::<Recent>(&format!(r#"{launch},"relay":"far"}}"#)).is_err());
    }

    #[test]
    fn reads_ssh_hosts() {
        let dir = std::env::temp_dir().join(format!("insulr-ssh-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("config.d")).unwrap();
        fs::write(
            dir.join("config"),
            "Include config.d/*\n\
             # a comment\n\
             Host prod staging\n  HostName 10.0.0.5\n  User deploy\n\
             Host *.internal !bastion\n  User me\n\
             Host bastion\n  Port=2222\n\
             Match host foo\n  User nobody\n\
             Host \"quoted\" prod\n  User other\n",
        )
        .unwrap();
        fs::write(dir.join("config.d/work"), "Host work-box\n  HostName box.example.com\n").unwrap();
        fs::write(dir.join("config.d/.hidden"), "Host hidden\n").unwrap();
        let hosts = ssh_hosts(&dir.join("config"));
        assert_eq!(
            hosts,
            [
                ("work-box".to_string(), "box.example.com".to_string()),
                ("prod".into(), "deploy@10.0.0.5".into()),
                ("staging".into(), "deploy@10.0.0.5".into()),
                ("bastion".into(), "bastion:2222".into()),
                ("quoted".into(), "other@quoted".into()),
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("*", "work"));
        assert!(wildcard("*.conf", "a.conf"));
        assert!(!wildcard("*.conf", "a.conf.bak"));
        assert!(wildcard("w?rk*", "work-box"));
        assert!(!wildcard("w?rk", "wrk"));
    }

    #[test]
    fn shells_are_login_shells_when_asked() {
        let shells = built_in().into_iter().find(|s| s.builtin == SHELLS).unwrap();
        let launch = items(&shells, "zsh\t/bin/zsh\tyour login shell").0[0].launch();
        let login = ShellStart { login: true, ..ShellStart::default() };
        assert_eq!(launch.words_in(&[], ShellStart::default(), None)[2], "SHELL=/bin/zsh exec /bin/zsh");
        assert_eq!(launch.words_in(&[], login, None)[2], "SHELL=/bin/zsh exec /bin/zsh -l");
        assert_eq!(with_start("ssh -t box {login-shell}", login), "ssh -t box {login-shell}");
    }

    #[test]
    fn passes_variables_on_by_name() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let ssh = built_in().into_iter().find(|s| s.builtin == SSH).unwrap();
        let launch = Launch { command: "ssh {env} devbox".into(), env: ssh.env, ..Launch::default() };
        let login = ShellStart { login: true, integration: true };
        assert_eq!(launch.command_with(&names(&["MYTEST"]), ShellStart::default()), "ssh -o SendEnv=MYTEST devbox");
        assert_eq!(launch.command_with(&[], login), "ssh devbox");
        // the template can use the name more than once
        let env = "kubectl exec -it pod -- env {env} sh";
        assert_eq!(
            with_env(env, r#"{name}="${name}""#, &names(&["A", "B_2"])),
            r#"kubectl exec -it pod -- env A="$A" B_2="$B_2" sh"#
        );
        // names that would be shell syntax are left out
        assert_eq!(with_env("x {env}", "-e {name}", &names(&["$(id)", "a b", "1A", "OK"])), "x -e OK");
        // with none, `{env}` goes with the space after it
        assert_eq!(with_env("ssh {env} prod", "-o SendEnv={name}", &names(&["A"])), "ssh -o SendEnv=A prod");
        assert_eq!(with_env("ssh {env} prod", "-o SendEnv={name}", &[]), "ssh prod");
        // without a template, or a placeholder, nothing is added
        assert_eq!(with_env("docker exec {env} app", "", &names(&["A"])), "docker exec app");
        assert_eq!(with_env("ssh prod", "-o SendEnv={name}", &names(&["A"])), "ssh prod");
        // a saved connection keeps its template, and shows its command without the placeholder
        let saved: File = toml::from_str(
            "[[connection]]\nname = \"box\"\ncommand = \"docker exec -it {env} box sh\"\nenv = \"-e {name}\"\n",
        )
        .unwrap();
        let item = Item::saved(&saved.connections[0]);
        assert_eq!(item.detail, "docker exec -it box sh");
        assert_eq!(item.launch().command_with(&names(&["A"]), ShellStart::default()), "docker exec -it -e A box sh");
        // and a launch without a template passes nothing on
        let plain: Launch = serde_json::from_str(r#"{"name": "a", "command": "ssh a"}"#).unwrap();
        assert_eq!(plain.words_in(&names(&["A"]), ShellStart::default(), None), ["sh", "-c", "ssh a"]);
    }

    #[test]
    fn details_leave_out_empty_parts() {
        let commas = Source { detail: "{2}, {3}".into(), command: "x".into(), ..Source::default() };
        assert_eq!(items(&commas, "a\t\tUp, healthy").0[0].detail, "Up, healthy");
    }

    #[test]
    fn quotes_for_the_shell() {
        assert_eq!(shell_quote("web-1"), "web-1");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("$(x)"), "'$(x)'");
    }

    #[test]
    fn runs_and_times_out() {
        let place = Place::default();
        let source = |list: &str| Source { list: list.into(), command: "c {1}".into(), ..Source::default() };
        let listed = list(&source("printf 'a\\tb\\nc\\n'"), &place, "insulr", Duration::from_secs(5));
        let Listing::Items(items, _) = listed else { panic!("{listed:?}") };
        assert_eq!(items.iter().map(|i| i.command.as_str()).collect::<Vec<_>>(), ["c a", "c c"]);
        assert_eq!(list(&source("no-such-program-here"), &place, "x", Duration::from_secs(5)), Listing::Missing);
        assert_eq!(
            list(&source("echo nope >&2; exit 3"), &place, "x", Duration::from_secs(5)),
            Listing::Failed(Unlisted::Said("nope".into()))
        );
        let started = std::time::Instant::now();
        let slow = list(&source("sleep 5 & sleep 5"), &place, "x", Duration::from_millis(300));
        assert!(matches!(slow, Listing::Failed(_)), "{slow:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        let endless = list(&source("yes"), &place, "x", Duration::from_secs(60));
        assert_eq!(endless, Listing::Failed(Unlisted::TooMuch(16)));
        assert_eq!(Unlisted::TooMuch(16).to_string(), "It printed more than 16 MB, which is too much to list.");
    }

    #[test]
    fn runs_in_a_workspace_through_insulr() {
        let place = Place { workspace: Some("app1".into()), dir: Some("/src/app1".into()) };
        let cmd = place.command("/bin/insulr", "docker ps --format '{{.Names}}'");
        assert_eq!(cmd.get_program(), "/bin/insulr");
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "workspace",
                "shell",
                "app1",
                "--directory",
                "/src/app1",
                "--",
                "sh",
                "-c",
                "docker ps --format '{{.Names}}'"
            ]
        );
    }

    #[test]
    fn recents_per_workspace() {
        let launch = |c: &str| Launch { name: c.into(), command: c.into(), ..Launch::default() };
        let mut recents = Recents::default();
        recents.used(None, &launch("a"));
        recents.used(Some("app1"), &launch("b"));
        recents.used(None, &launch("c"));
        recents.used(None, &launch("a"));
        let names = |recents: &Recents, w| recents.of(w).map(|l| l.command.clone()).collect::<Vec<_>>();
        assert_eq!(names(&recents, None), ["a", "c"]);
        assert_eq!(names(&recents, Some("app1")), ["b"]);
        recents.forget(None, "a");
        assert_eq!(names(&recents, None), ["c"]);
        let text = serde_json::to_string(&recents).unwrap();
        assert_eq!(serde_json::from_str::<Recents>(&text).unwrap(), recents);
        // one this Insulr can't read, as a newer one's, is kept as it was
        let newer = r#"{"name":"box","command":"ssh box","relay":"far"}"#;
        let text = format!(r#"[{newer},{{"workspace":"app1","name":"b","command":"b"}}]"#);
        let read: Recents = serde_json::from_str(&text).unwrap();
        assert_eq!(names(&read, Some("app1")), ["b"]);
        assert_eq!(read.of(None).count(), 0);
        let again: Vec<serde_json::Value> = serde_json::from_str(&serde_json::to_string(&read).unwrap()).unwrap();
        assert_eq!(again.last(), Some(&serde_json::from_str(newer).unwrap()));
    }
}
