//! What each pane's programs use, from the process tree: the CPU and the
//! resident memory of the processes a pane started and everything they
//! started, and the ports they listen on, added up for each tab and
//! workspace, in a tree that opens down to the processes and a treemap of
//! the same. Built-in browser panes and viewers count the processes WebKit
//! runs their pages in (see `follow_web_process`); WebKit's shared
//! processes count with Insulr's own.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};
use webkit::prelude::*;

use crate::data::Key;
use crate::i18n::{self, Said, gettext, ngettext, pgettext};
use crate::settings::Layout;
use crate::treemap::{self, Map};
use crate::window::asking;

/// A machine's memory, CPU and root filesystem: this computer's, or
/// another's as a script there reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HostUsage {
    pub memory_total_mib: u64,
    /// MemTotal - MemAvailable.
    pub memory_used_mib: u64,
    pub cpus: u32,
    /// CPU time used over the last sample, in cores.
    pub cpu_cores: f32,
    pub disk_total_mib: u64,
    pub disk_used_mib: u64,
}

impl HostUsage {
    /// The machine's part of a reading from a script running on it.
    pub fn of_reading(reading: &insulr_core::report::Reading) -> HostUsage {
        HostUsage {
            memory_total_mib: reading.mem_total >> 20,
            memory_used_mib: reading.mem_used >> 20,
            cpus: reading.cpus,
            cpu_cores: reading.load as f32,
            disk_total_mib: reading.disk_total >> 20,
            disk_used_mib: reading.disk_used >> 20,
        }
    }

    /// Its memory and disk used, each as a share of what there is.
    pub fn memory_share(&self) -> f64 {
        share(self.memory_used_mib, self.memory_total_mib)
    }

    pub fn disk_share(&self) -> f64 {
        share(self.disk_used_mib, self.disk_total_mib)
    }

    /// Such as `21.3/31.0 GiB, 0.8/20 CPUs`.
    pub fn summary(&self) -> String {
        let gib = |mib: u64| mib as f64 / 1024.0;
        ngettext!(
            // Translators: The memory used of all there is, then how many of
            // its {n} CPUs are busy.
            "{used}/{total} GiB, {busy}/{n} CPU",
            "{used}/{total} GiB, {busy}/{n} CPUs",
            self.cpus as usize,
            used = i18n::decimal(gib(self.memory_used_mib), 1),
            total = i18n::decimal(gib(self.memory_total_mib), 1),
            busy = i18n::decimal(self.cpu_cores.into(), 1)
        )
    }

    /// Such as `Disk 709/937 GiB, 76%`.
    pub fn disk_summary(&self) -> String {
        let gib = |mib: u64| mib as f64 / 1024.0;
        gettext!(
            // Translators: The room used on a disk of all it has, then the
            // same in percent.
            "Disk {used}/{total} GiB, {percent}%",
            used = format!("{:.0}", gib(self.disk_used_mib)),
            total = format!("{:.0}", gib(self.disk_total_mib)),
            percent = format!("{:.0}", self.disk_share() * 100.0)
        )
    }
}

fn share(used: u64, total: u64) -> f64 {
    if total == 0 { 0.0 } else { (used as f64 / total as f64).min(1.0) }
}

/// The root filesystem's size and what's used of it, in MiB.
fn root_disk() -> Option<(u64, u64)> {
    let stat = rustix::fs::statvfs("/").ok()?;
    let total = stat.f_blocks * stat.f_frsize;
    let free = stat.f_bfree * stat.f_frsize;
    Some((total >> 20, total.saturating_sub(free) >> 20))
}

/// Host memory from /proc/meminfo and CPU from /proc/stat (busy jiffies
/// since the previous sample, which `prev` holds).
pub fn host_usage(prev: &mut Option<(u64, u64)>) -> Option<HostUsage> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |key: &str| {
        meminfo.lines().find_map(|l| l.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
    };
    let (total, available) = (field("MemTotal:")?, field("MemAvailable:")?);
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let cpu: Vec<u64> = stat.lines().next()?.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
    let all: u64 = cpu.iter().sum();
    let idle = cpu.get(3).copied().unwrap_or(0) + cpu.get(4).copied().unwrap_or(0);
    let cpus =
        stat.lines().filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit)).count();
    let cpu_cores = match prev.replace((all, idle)) {
        Some((pall, pidle)) if all > pall => {
            let busy = (all - pall).saturating_sub(idle.saturating_sub(pidle));
            busy as f32 / (all - pall) as f32 * cpus as f32
        }
        _ => 0.0,
    };
    let (disk_total_mib, disk_used_mib) = root_disk().unwrap_or_default();
    Some(HostUsage {
        memory_total_mib: total >> 10,
        memory_used_mib: total.saturating_sub(available) >> 10,
        cpus: cpus as u32,
        cpu_cores,
        disk_total_mib,
        disk_used_mib,
    })
}

thread_local! {
    /// How often the figures are read again, as Preferences say.
    static EVERY: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::from_secs(2)) };
}

/// Takes how often the figures are read again.
pub fn set_every(every: Duration) {
    EVERY.set(every.max(Duration::from_secs(1)));
}

/// How often the figures are read again.
pub fn every() -> Duration {
    EVERY.get()
}

thread_local! {
    /// The CPU and memory of everything shown, which the bars are shares of.
    static TOTALS: Cell<(f64, u64)> = const { Cell::new((0.0, 0)) };
    /// The web processes the web views have claimed (see
    /// `follow_web_process`), by process id.
    static CLAIMED: RefCell<HashMap<i32, glib::WeakRef<webkit::WebView>>> = RefCell::default();
}

/// On a web view: the processes it claimed (see `follow_web_process`).
const WEB_PIDS: Key<Vec<i32>> = Key::new("insulr-web-pids");
/// On a widget whose tooltip is a breakdown (see `set_breakdown`).
const BREAKDOWN: Key<Option<Breakdown>> = Key::new("insulr-breakdown");

/// On a row of the names: what follows it being unfolded, until the item
/// shows another.
const EXPANDED_HANDLER: Key<(glib::WeakRef<gtk::TreeListRow>, glib::SignalHandlerId)> =
    Key::new("insulr-expanded-handler");

/// A pane, where it is and the processes it started (see `App::usage_panes`).
pub struct PaneRecord {
    /// The view's key and its name for people.
    pub workspace: (String, String),
    /// The tab's key while it's open, its title, and which window it's in
    /// while there's more than one.
    pub tab: (usize, String, String),
    pub pane: (u64, String),
    pub leaf: glib::WeakRef<gtk::Widget>,
    pub started: Started,
}

/// The processes a pane started, as its widgets know them.
#[derive(Debug, Clone, Default)]
pub struct Started {
    /// The processes of the terminal the pane shares with others, when it
    /// shows one: of the shells under them, the pane's are those started
    /// with its number as `INSULR_PANE`, which a reading finds.
    pub shared: Vec<i32>,
    /// Those known by their process ids.
    pub pids: Vec<i32>,
}

/// One process, as `/proc` has it.
struct Process {
    parent: i32,
    /// The session it's in, and its terminal's device number, 0 for none.
    session: i32,
    tty: i32,
    /// The process group in the foreground of that terminal.
    foreground: i32,
    /// CPU time used so far, in clock ticks.
    ticks: u64,
    /// Resident memory, in bytes.
    rss: u64,
    name: String,
}

fn read_processes() -> HashMap<i32, Process> {
    let page = rustix::param::page_size() as u64;
    let Ok(entries) = std::fs::read_dir("/proc") else { return HashMap::new() };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter_map(|pid| Some((pid, parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?, page)?)))
        .collect()
}

/// A process from its `/proc/<pid>/stat`, where memory comes in pages of
/// `page` bytes.
fn parse_stat(stat: &str, page: u64) -> Option<Process> {
    // The name, in parentheses, can hold spaces and parentheses itself.
    let (head, rest) = stat.rsplit_once(')')?;
    let name = head.split_once(" (")?.1.to_string();
    // From the state on: state, ppid, pgrp, session, tty_nr, tpgid ...
    // utime is the 12th, stime the 13th, rss the 22nd.
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let id = |i: usize| fields.get(i).and_then(|f| f.parse::<i32>().ok());
    let field = |i: usize| fields.get(i).and_then(|f| f.parse::<u64>().ok());
    Some(Process {
        parent: id(1)?,
        session: id(3)?,
        tty: id(4)?,
        foreground: id(5)?,
        ticks: field(11)? + field(12)?,
        rss: field(21)? * page,
        name,
    })
}

/// Those each process started.
fn children_of(processes: &HashMap<i32, Process>) -> HashMap<i32, Vec<i32>> {
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for (pid, p) in processes {
        children.entry(p.parent).or_default().push(*pid);
    }
    children
}

/// The shells that terminals among `roots` and their descendants started:
/// descendants that lead a session with a terminal of its own, the one
/// started first first.
fn shells_under(processes: &HashMap<i32, Process>, children: &HashMap<i32, Vec<i32>>, roots: &[i32]) -> Vec<i32> {
    let mut inside: Vec<i32> = Vec::new();
    let mut seen = HashSet::new();
    inside.extend(roots.iter().filter(|pid| seen.insert(**pid)));
    let mut i = 0;
    while let Some(&parent) = inside.get(i) {
        inside.extend(children.get(&parent).into_iter().flatten().filter(|pid| seen.insert(**pid)));
        i += 1;
    }
    inside.retain(|pid| processes.get(pid).is_some_and(|p| p.session == *pid && p.tty != 0));
    inside.sort_unstable();
    inside
}

/// The pane a process was started for, from the `INSULR_PANE` in the
/// environment it started with (`environ`, from `/proc/<pid>/environ`).
fn pane_number(environ: &[u8]) -> Option<u64> {
    let var = environ.split(|b| *b == 0).find_map(|v| v.strip_prefix(b"INSULR_PANE="))?;
    std::str::from_utf8(var).ok()?.parse().ok()
}

/// The pane process `pid` was started for.
fn started_for(pid: i32) -> Option<u64> {
    pane_number(&std::fs::read(format!("/proc/{pid}/environ")).ok()?)
}

/// A shell a terminal started.
pub struct Shell {
    pub pid: i32,
    /// The process group in the foreground of its terminal.
    pub foreground: i32,
}

/// The shells of the terminal whose processes are `terminal` (see
/// `shells_under`), as they are now. Given `pane`, only those started with
/// that pane's number as `INSULR_PANE`, as the Kitty or Ghostty a profile's
/// terminal panes share has every one's.
pub fn shells(terminal: &[i32], pane: Option<u64>) -> Vec<Shell> {
    let processes = read_processes();
    shells_under(&processes, &children_of(&processes), terminal)
        .into_iter()
        .filter(|pid| pane.is_none_or(|pane| started_for(*pid) == Some(pane)))
        .filter_map(|pid| Some(Shell { pid, foreground: processes.get(&pid)?.foreground }))
        .collect()
}

/// The processes' CPU use since the last reading, as a share of one core.
struct Sampler {
    last: HashMap<i32, u64>,
    at: Instant,
}

impl Sampler {
    fn new() -> Sampler {
        Sampler { last: HashMap::new(), at: Instant::now() }
    }

    fn read(&mut self) -> (HashMap<i32, Process>, HashMap<i32, f64>) {
        let processes = read_processes();
        let ticks_per_second = rustix::param::clock_ticks_per_second().max(1) as f64;
        let elapsed = self.at.elapsed().as_secs_f64().max(0.001);
        let cpu = processes
            .iter()
            .map(|(pid, p)| {
                let before = self.last.get(pid).copied().unwrap_or(p.ticks);
                (*pid, (p.ticks.saturating_sub(before)) as f64 / ticks_per_second / elapsed * 100.0)
            })
            .collect();
        self.last = processes.iter().map(|(pid, p)| (*pid, p.ticks)).collect();
        self.at = Instant::now();
        (processes, cpu)
    }
}

/// A socket a process listens on: a TCP one listening for connections, or
/// a UDP one bound to a port and not connected anywhere.
#[derive(Debug, Clone, PartialEq)]
pub struct Port {
    pub address: SocketAddr,
    pub udp: bool,
    /// The process listening, and its name.
    pub pid: i32,
    pub name: String,
}

impl Port {
    pub fn protocol(&self) -> &'static str {
        if self.udp { "UDP" } else { "TCP" }
    }

    /// The process listening, as `name (pid)`.
    pub fn process(&self) -> String {
        format!("{} ({})", self.name, self.pid)
    }

    /// As `insulr pane list --usage --json` has it.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "port": self.address.port(),
            "address": self.address.ip().to_string(),
            "protocol": if self.udp { "udp" } else { "tcp" },
            "pid": self.pid,
            "process": self.name,
        })
    }
}

/// The listening sockets of a network namespace, by inode, and whether
/// each is UDP.
type Sockets = HashMap<u64, (SocketAddr, bool)>;

/// The sockets listening in each network namespace, read the first time a
/// process in it is, and those the processes read so far claimed.
struct Listening {
    namespaces: HashMap<String, Sockets>,
    claimed: HashSet<u64>,
    /// The ports the kernel picks from for a socket that sends before it
    /// binds, which a UDP socket bound to is almost always a client.
    ephemeral: RangeInclusive<u16>,
}

impl Listening {
    fn new() -> Listening {
        let range = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap_or_default();
        let mut bounds = range.split_whitespace().filter_map(|b| b.parse::<u16>().ok());
        let ephemeral = match (bounds.next(), bounds.next()) {
            (Some(low), Some(high)) => low..=high,
            _ => 32768..=60999,
        };
        Listening { namespaces: HashMap::new(), claimed: HashSet::new(), ephemeral }
    }

    /// The sockets process `pid`, named `name`, listens on that no process
    /// read before it claimed, which it then claims. Its open files say
    /// which they are, and another user's process's can't be read.
    fn claim(&mut self, pid: i32, name: &str) -> Option<Vec<Port>> {
        let namespace = std::fs::read_link(format!("/proc/{pid}/ns/net")).ok()?.to_string_lossy().into_owned();
        let sockets = match self.namespaces.entry(namespace) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => new.insert(listening_sockets(pid, &self.ephemeral)?),
        };
        if sockets.is_empty() {
            return None;
        }
        let mut ports = Vec::new();
        for fd in std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else { continue };
            let Some(inode) = link.to_str().and_then(|l| l.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok())
            else {
                continue;
            };
            if let Some(&(address, udp)) = sockets.get(&inode)
                && self.claimed.insert(inode)
            {
                ports.push(Port { address, udp, pid, name: name.to_string() });
            }
        }
        Some(ports)
    }
}

/// The sockets listening in process `pid`'s network namespace.
fn listening_sockets(pid: i32, ephemeral: &RangeInclusive<u16>) -> Option<Sockets> {
    let mut sockets = Sockets::new();
    for (table, udp) in [("tcp", false), ("tcp6", false), ("udp", true), ("udp6", true)] {
        match std::fs::read_to_string(format!("/proc/{pid}/net/{table}")) {
            Ok(text) => listening_in(&text, udp, ephemeral, &mut sockets),
            // Without IPv6 there are no tables for it.
            Err(_) if table.ends_with('6') => {}
            Err(_) => return None,
        }
    }
    Some(sockets)
}

/// Adds the sockets of a `/proc/net/{tcp,udp}{,6}` table that listen to
/// `sockets`: TCP ones in LISTEN, and UDP ones that aren't connected
/// (TCP_CLOSE, to the kernel) on a port outside `ephemeral`.
fn listening_in(table: &str, udp: bool, ephemeral: &RangeInclusive<u16>, sockets: &mut Sockets) {
    for line in table.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(state), Some(inode)) = (fields.get(1), fields.get(3), fields.get(9)) else { continue };
        let Some(address) = parse_address(local).filter(|a| a.port() != 0) else { continue };
        let listens = match udp {
            false => *state == "0A",
            true => *state == "07" && !ephemeral.contains(&address.port()),
        };
        if listens && let Ok(inode) = inode.parse() {
            sockets.insert(inode, (address, udp));
        }
    }
}

/// An address as `/proc/net` writes it, such as `0100007F:1F90` for
/// 127.0.0.1:8080: the address's bytes in network order, as native 32-bit
/// words in hex, then the port in hex.
fn parse_address(field: &str) -> Option<SocketAddr> {
    let (address, port) = field.split_once(':')?;
    if address.len() != 8 && address.len() != 32 {
        return None;
    }
    let bytes = (0..address.len())
        .step_by(8)
        .map(|at| u32::from_str_radix(address.get(at..at + 8)?, 16).ok().map(u32::to_ne_bytes))
        .collect::<Option<Vec<[u8; 4]>>>()?
        .concat();
    let ip = match <[u8; 4]>::try_from(bytes.as_slice()) {
        Ok(v4) => IpAddr::from(v4),
        Err(_) => IpAddr::from(<[u8; 16]>::try_from(bytes.as_slice()).ok()?),
    };
    Some(SocketAddr::new(ip, u16::from_str_radix(port, 16).ok()?))
}

/// The port numbers in `ports`, each once, the lowest first.
fn port_numbers(ports: &[Port]) -> Vec<u16> {
    let mut numbers: Vec<u16> = ports.iter().map(|p| p.address.port()).collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// The ports `ports` listen on in as few characters as reads well:
/// `5173`, `5173 8080`, `3000 +2`.
pub fn ports_label(ports: &[Port]) -> String {
    let numbers = port_numbers(ports);
    match numbers.len() {
        0..=2 => numbers.iter().map(u16::to_string).collect::<Vec<_>>().join(" "),
        n => format!("{} +{}", numbers[0], n - 1),
    }
}

/// Each of `ports`, the lowest port first.
fn sorted_ports(ports: &[Port]) -> Vec<Port> {
    let mut sorted = ports.to_vec();
    sorted.sort_by_key(|p| (p.address.port(), p.udp, p.address.ip()));
    sorted
}

/// The web processes this process started that still run, the one WebKit
/// started first first, as `(pid, WebKit's own number for it)`. With
/// WebKit's sandbox, each is the bubblewrap that runs one.
fn web_processes() -> Vec<(i32, u64)> {
    let own = std::process::id() as i32;
    let children: Vec<i32> = match std::fs::read_dir("/proc/self/task") {
        Ok(tasks) => tasks
            .flatten()
            .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
            .flat_map(|list| list.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<i32>>())
            .collect(),
        Err(_) => read_processes().into_iter().filter(|(_, p)| p.parent == own).map(|(pid, _)| pid).collect(),
    };
    let mut found: Vec<(i32, u64)> = children
        .into_iter()
        .filter_map(|pid| {
            let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let words: Vec<&[u8]> = line.split(|b| *b == 0).collect();
            let at = words.iter().position(|w| w.ends_with(b"WebKitWebProcess"))?;
            let number = std::str::from_utf8(words.get(at + 1)?).ok()?.parse().ok()?;
            Some((pid, number))
        })
        .collect();
    found.sort_by_key(|(_, number)| *number);
    found
}

/// Gives `view` the oldest web process no web view has claimed: WebKit
/// starts a view's process as its first page starts to load, and each view
/// gets its own, so the processes come in the order the views claim them.
fn claim_web_process(view: &webkit::WebView) {
    let running = web_processes();
    let pid = CLAIMED.with(|claimed| {
        let mut claimed = claimed.borrow_mut();
        claimed.retain(|pid, view| view.upgrade().is_some() && running.iter().any(|(p, _)| p == pid));
        let pid = running.iter().map(|(pid, _)| *pid).find(|pid| !claimed.contains_key(pid))?;
        claimed.insert(pid, view.downgrade());
        Some(pid)
    });
    if let Some(pid) = pid {
        let mut pids = WEB_PIDS.take(view).unwrap_or_default();
        pids.retain(|p| running.iter().any(|(r, _)| r == p));
        pids.push(pid);
        WEB_PIDS.set(view, pids);
    }
}

/// Follows which of WebKit's processes runs `view`'s pages, for its pane's
/// figures: the one started as its first page started to load, and on
/// later pages any started since, as WebKit gives a page from another site
/// a process of its own. Views opened from another share its process.
pub fn follow_web_process(view: &webkit::WebView) {
    view.connect_load_changed(|view, event| {
        let has = WEB_PIDS.get(view).is_some_and(|pids| !pids.is_empty());
        match event {
            webkit::LoadEvent::Started if !has => claim_web_process(view),
            webkit::LoadEvent::Committed if has => claim_web_process(view),
            _ => {}
        }
    });
    view.connect_web_process_terminated(|view, _| WEB_PIDS.remove(view));
}

/// The web processes of the web views in `leaf`, as `follow_web_process`
/// found them.
pub fn web_pids(leaf: &gtk::Widget) -> Vec<i32> {
    fn collect(w: &gtk::Widget, out: &mut Vec<i32>) {
        if w.is::<webkit::WebView>() {
            for pid in WEB_PIDS.get(w).unwrap_or_default() {
                if !out.contains(&pid) {
                    out.push(pid);
                }
            }
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            collect(&c, out);
            child = c.next_sibling();
        }
    }
    let mut pids = Vec::new();
    collect(leaf, &mut pids);
    pids
}

/// A row of the tree as read now.
#[derive(Clone)]
struct Fresh {
    key: String,
    name: String,
    detail: String,
    icon: &'static str,
    cpu: f64,
    mem: u64,
    processes: usize,
    ports: Vec<Port>,
    leaf: Option<glib::WeakRef<gtk::Widget>>,
    children: Vec<Fresh>,
}

impl Fresh {
    fn group(key: String, name: String, icon: &'static str, children: Vec<Fresh>) -> Fresh {
        let mut group = Fresh {
            key,
            name,
            detail: String::new(),
            icon,
            cpu: 0.0,
            mem: 0,
            processes: 0,
            ports: Vec::new(),
            leaf: None,
            children,
        };
        group.add_up();
        group
    }

    /// A process's row, with those of the processes it started under it.
    fn process(proc: Proc) -> Fresh {
        Fresh {
            key: format!("process:{}", proc.pid),
            name: proc.label(),
            detail: proc.command,
            icon: "application-x-executable-symbolic",
            cpu: proc.total_cpu,
            mem: proc.total_mem,
            processes: proc.processes,
            ports: proc.ports,
            leaf: None,
            children: proc.children.into_iter().map(Fresh::process).collect(),
        }
    }

    fn add_up(&mut self) {
        self.cpu = self.children.iter().fold(0.0, |sum, c| sum + c.cpu);
        self.mem = self.children.iter().map(|c| c.mem).sum();
        self.processes = self.children.iter().map(|c| c.processes).sum();
        self.ports = self.children.iter().flat_map(|c| c.ports.iter().cloned()).collect();
    }
}

/// One reading of every process, which the panes claim theirs from.
struct Reading {
    processes: HashMap<i32, Process>,
    children: HashMap<i32, Vec<i32>>,
    cpu: HashMap<i32, f64>,
    claimed: HashSet<i32>,
    /// The sockets they listen on, when those are read.
    listening: Option<Listening>,
    /// The shells of each terminal that panes share, by the terminal's
    /// processes, each with the pane it was started for.
    shared: HashMap<Vec<i32>, Vec<(i32, Option<u64>)>>,
}

impl Reading {
    /// Reads them now, and the ports they listen on if `ports`.
    fn new(sampler: &mut Sampler, ports: bool) -> Reading {
        let (processes, cpu) = sampler.read();
        let children = children_of(&processes);
        Reading {
            processes,
            children,
            cpu,
            claimed: HashSet::new(),
            listening: ports.then(Listening::new),
            shared: HashMap::new(),
        }
    }

    /// The processes pane `pane` started: in the terminal it shares with
    /// others, the shells started for it, then those it knows of.
    fn started(&mut self, pane: u64, started: &Started) -> Vec<i32> {
        let mut pids = Vec::new();
        if !started.shared.is_empty() {
            let shells = match self.shared.entry(started.shared.clone()) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(new) => {
                    let shells = shells_under(&self.processes, &self.children, &started.shared);
                    new.insert(shells.into_iter().map(|pid| (pid, started_for(pid))).collect())
                }
            };
            pids.extend(shells.iter().filter(|(_, of)| *of == Some(pane)).map(|(pid, _)| *pid));
        }
        pids.extend(&started.pids);
        pids
    }

    /// What pane `pane`'s processes and everything under them use, leaving
    /// out those claimed already.
    fn figures(&mut self, pane: u64, started: &Started) -> Figures {
        let tree: Vec<Proc> = self.started(pane, started).into_iter().filter_map(|pid| self.tree(pid)).collect();
        Figures {
            cpu: tree.iter().fold(0.0, |sum, p| sum + p.total_cpu),
            mem: tree.iter().map(|p| p.total_mem).sum(),
            processes: tree.iter().map(|p| p.processes).sum(),
            ports: tree.iter().flat_map(|p| p.ports.iter().cloned()).collect(),
            tree,
            host: None,
        }
    }

    /// The process `pid` and those under it, leaving out those claimed
    /// already, which it then claims.
    fn tree(&mut self, pid: i32) -> Option<Proc> {
        let process = self.processes.get(&pid)?;
        if !self.claimed.insert(pid) {
            return None;
        }
        let (name, mem) = (process.name.clone(), process.rss);
        let cpu = self.cpu.get(&pid).copied().unwrap_or(0.0);
        // Before those under it, which often share its sockets.
        let mut ports = self.listening.as_mut().and_then(|l| l.claim(pid, &name)).unwrap_or_default();
        let mut children: Vec<Proc> =
            self.children.get(&pid).cloned().unwrap_or_default().into_iter().filter_map(|c| self.tree(c)).collect();
        children.sort_by_key(|c| std::cmp::Reverse(c.total_mem));
        ports.extend(children.iter().flat_map(|c| c.ports.iter().cloned()));
        let command = std::fs::read(format!("/proc/{pid}/cmdline"))
            .map(|c| {
                c.split(|b| *b == 0).map(|w| String::from_utf8_lossy(w).into_owned()).collect::<Vec<_>>().join(" ")
            })
            .unwrap_or_default();
        Some(Proc {
            pid,
            name,
            command: command.trim().to_string(),
            cpu,
            mem,
            total_cpu: children.iter().fold(cpu, |sum, c| sum + c.total_cpu),
            total_mem: mem + children.iter().map(|c| c.total_mem).sum::<u64>(),
            processes: 1 + children.iter().map(|c| c.processes).sum::<usize>(),
            ports,
            children,
        })
    }
}

/// What a pane's processes use: in all, and each by itself.
#[derive(Debug, Clone, Default)]
pub struct Figures {
    pub cpu: f64,
    pub mem: u64,
    pub processes: usize,
    pub ports: Vec<Port>,
    /// Every one of them, each under the one that started it.
    pub tree: Vec<Proc>,
    /// Those inside the pane's connection instead, as a script there
    /// reported them: the machine they're on, by name, and what it uses.
    pub host: Option<(String, HostUsage)>,
}

impl Figures {
    /// As `insulr pane list --usage --json` has it: CPU as a percentage of one
    /// core, memory in bytes.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "cpu": tenths(self.cpu),
            "memory": self.mem,
            "processes": self.processes,
            "ports": sorted_ports(&self.ports).iter().map(Port::to_json).collect::<Vec<_>>(),
            "tree": self.tree.iter().map(Proc::to_json).collect::<Vec<_>>(),
        })
    }

    /// What `parts`, such as the panes of a stack, use together. They say
    /// where they are only when each is on the same machine.
    pub fn sum<'a>(parts: impl IntoIterator<Item = &'a Figures>) -> Figures {
        let parts: Vec<&Figures> = parts.into_iter().collect();
        let first_host = parts.first().and_then(|p| p.host.as_ref());
        let same_host = parts.iter().all(|p| p.host.as_ref().map(|(h, _)| h) == first_host.map(|(h, _)| h));
        let mut ports: Vec<Port> = Vec::new();
        for port in parts.iter().flat_map(|p| p.ports.iter()) {
            if !ports.contains(port) {
                ports.push(port.clone());
            }
        }
        Figures {
            cpu: parts.iter().map(|p| p.cpu).sum(),
            mem: parts.iter().map(|p| p.mem).sum(),
            processes: parts.iter().map(|p| p.processes).sum(),
            ports,
            tree: parts.iter().flat_map(|p| p.tree.iter().cloned()).collect(),
            host: first_host.filter(|_| same_host).cloned(),
        }
    }

    /// What a script inside a pane's connection reported.
    pub fn reported(reading: &insulr_core::report::Reading) -> Figures {
        Figures {
            cpu: reading.cpu,
            mem: reading.mem,
            processes: reading.processes,
            host: Some((reading.host.clone(), HostUsage::of_reading(reading))),
            ..Figures::default()
        }
    }
}

/// One of a pane's processes, with what it uses itself, and those it
/// started.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proc {
    pub pid: i32,
    pub name: String,
    pub command: String,
    pub cpu: f64,
    pub mem: u64,
    /// What it and those under it use, how many they are, and the ports
    /// they listen on.
    pub total_cpu: f64,
    pub total_mem: u64,
    pub processes: usize,
    pub ports: Vec<Port>,
    /// Those it started, the one using the most memory first.
    pub children: Vec<Proc>,
}

impl Proc {
    /// As `insulr pane list --usage --json` has it: what it uses itself, and
    /// those it started.
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "pid": self.pid,
            "name": self.name,
            "command": self.command,
            "cpu": tenths(self.cpu),
            "memory": self.mem,
            "children": self.children.iter().map(Proc::to_json).collect::<Vec<_>>(),
        })
    }

    /// As `name (pid)`.
    fn label(&self) -> String {
        format!("{} ({})", self.name, self.pid)
    }
}

/// What a reading takes: the panes by their numbers (see `panes::id`),
/// with the processes each started.
#[derive(Default)]
pub struct Asked {
    pub panes: Vec<(u64, Started)>,
    /// Whether to read the ports the processes listen on.
    pub ports: bool,
    /// Whether to read Insulr itself, with what's left of its processes.
    pub own: bool,
}

/// What was read.
pub struct Read {
    /// What each pane's processes and everything under them use, by the
    /// pane's number, a process two panes share counted in the first.
    /// Panes without processes of their own use nothing.
    pub panes: HashMap<u64, Figures>,
    /// Insulr itself, if asked for.
    own: Option<Proc>,
}

fn read(asked: &Asked, sampler: &mut Sampler) -> Read {
    let mut reading = Reading::new(sampler, asked.ports);
    let panes = asked.panes.iter().map(|(id, started)| (*id, reading.figures(*id, started))).collect();
    let own = asked.own.then(|| reading.tree(std::process::id() as i32)).flatten();
    Read { panes, own }
}

/// What `panes` use, and the ports they listen on if `ports`, read here
/// and now, the windows waiting meanwhile: for what has to be there as it
/// opens. What shows it again and again has a `Reader` read it.
pub fn measure(panes: Vec<(u64, Started)>, ports: bool) -> HashMap<u64, Figures> {
    read(&Asked { panes, ports, own: false }, &mut Sampler::new()).panes
}

/// How long `measure_apart` takes CPU use over.
const SAMPLED_OVER: Duration = Duration::from_millis(500);

/// What `panes` use and the ports they listen on, read on another thread
/// twice, `SAMPLED_OVER` apart, so the CPU use is what it is now: for
/// what asks once, as `insulr pane list --usage` does.
pub async fn measure_apart(panes: Vec<(u64, Started)>) -> HashMap<u64, Figures> {
    let reading = gio::spawn_blocking(move || {
        let mut sampler = Sampler::new();
        sampler.read();
        std::thread::sleep(SAMPLED_OVER);
        read(&Asked { panes, ports: true, own: false }, &mut sampler).panes
    });
    reading.await.unwrap_or_default()
}

/// `cpu` to a tenth of a percent.
fn tenths(cpu: f64) -> f64 {
    (cpu * 10.0).round() / 10.0
}

/// Reads what panes use on another thread, one reading at a time, as
/// reading every process of a machine with thousands of them takes long
/// enough to keep the windows waiting.
pub struct Reader {
    /// The CPU time each process had used at the last reading. Away with
    /// the reading while one is under way.
    sampler: Cell<Option<Sampler>>,
    /// Asked for during a reading: another follows it.
    again: Cell<bool>,
    /// What to read, asked as each reading starts.
    ask: Box<dyn Fn() -> Asked>,
    /// Takes each reading.
    done: Box<dyn Fn(Read)>,
}

impl Reader {
    pub fn new(ask: impl Fn() -> Asked + 'static, done: impl Fn(Read) + 'static) -> Rc<Reader> {
        Rc::new(Reader {
            sampler: Cell::new(Some(Sampler::new())),
            again: Cell::new(false),
            ask: Box::new(ask),
            done: Box::new(done),
        })
    }

    /// Reads now, or once the reading under way is done.
    pub fn read(self: &Rc<Self>) {
        let Some(mut sampler) = self.sampler.take() else {
            self.again.set(true);
            return;
        };
        let asked = (self.ask)();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let reading = gio::spawn_blocking(move || {
                let read = read(&asked, &mut sampler);
                (read, sampler)
            });
            let result = reading.await;
            let Some(reader) = weak.upgrade() else { return };
            match result {
                Ok((read, sampler)) => {
                    reader.sampler.set(Some(sampler));
                    (reader.done)(read);
                }
                // The reading panicked: the next starts afresh.
                Err(_) => reader.sampler.set(Some(Sampler::new())),
            }
            if reader.again.replace(false) {
                reader.read();
            }
        });
    }
}

/// A workspace's or profile's figures as their rows and the header bar show
/// them, such as `2.5% 140.2 MB`: those `layout` shows, if any.
pub fn short(cpu: f64, mem: u64, layout: &Layout) -> Option<String> {
    let parts: Vec<String> =
        [layout.usage_cpu.then(|| percent(cpu)), layout.usage_memory.then(|| glib::format_size(mem).to_string())]
            .into_iter()
            .flatten()
            .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

pub fn percent(cpu: f64) -> String {
    i18n::percent(cpu, if cpu < 10.0 { 1 } else { 0 })
}

/// `cpu` as `percent` has it in English, as what `insulr` prints is the same
/// in every language.
pub fn plain_percent(cpu: f64) -> String {
    if cpu < 10.0 { format!("{cpu:.1}%") } else { format!("{cpu:.0}%") }
}

/// `bytes` as `glib::format_size` has it in English, for what `insulr`
/// prints. GLib's has the decimals and units of the user's language.
pub fn plain_size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} {}", if bytes == 1 { "byte" } else { "bytes" });
    }
    let mut size = bytes as f64 / 1000.0;
    let mut units = ["kB", "MB", "GB", "TB", "PB", "EB"].into_iter();
    let mut unit = units.next();
    while size >= 1000.0 {
        size /= 1000.0;
        unit = units.next();
    }
    format!("{size:.1}\u{a0}{}", unit.unwrap_or_default())
}

/// Memory in as few characters as reads well: `512K`, `140M`, `1.2G`.
pub fn compact_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["K", "M", "G", "T"];
    let mut size = bytes as f64 / 1000.0;
    let mut unit = 0;
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    match size < 10.0 && unit > 1 {
        true => i18n::decimal(size, 1) + UNITS[unit],
        false => i18n::decimal(size, 0) + UNITS[unit],
    }
}

/// What a pane's or tab's processes use, in a pane's header or a tab's
/// row: the CPU and memory, an icon for what's counted and how many, then
/// the ports they listen on. Hovering it shows the breakdown (see
/// `show_badge`).
pub fn badge(class: &str, icon: &str) -> gtk::Box {
    let badge = gtk::Box::builder()
        .spacing(4)
        .visible(false)
        .valign(gtk::Align::Center)
        .css_classes([class, "usage-badge"])
        .build();
    let label = || gtk::Label::builder().css_classes(["caption", "numeric"]).build();
    badge.append(&label());
    badge.append(&gtk::Image::builder().icon_name(icon).pixel_size(12).build());
    badge.append(&label());
    badge.append(&gtk::Image::builder().icon_name("network-server-symbolic").pixel_size(12).build());
    badge.append(&label());
    badge
}

/// What a badge shows, as the window is set to show it: the CPU and
/// memory, how many of what it counts, and the ports listened on, an
/// empty string showing only their icon.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Badge {
    figures: Option<String>,
    count: Option<String>,
    ports: Option<String>,
}

impl Badge {
    /// A pane's `figures` as `layout` says, with how many processes it has
    /// and the ports they listen on.
    pub fn of_pane(figures: &Figures, layout: &Layout) -> Badge {
        let ports = (!figures.ports.is_empty()).then(|| ports_label(&figures.ports));
        let mut badge = Badge::of(figures, figures.processes, ports, layout);
        // Reported from inside its connection, they say where.
        if let (Some((host, _)), Some(shown)) = (&figures.host, &badge.figures) {
            badge.figures = Some(format!("{host} {shown}"));
        }
        badge
    }

    /// A tab's `figures` as `layout` says, with how many `panes` it has, and
    /// only the ports' icon while they listen on any, as a tab's row has
    /// less room.
    pub fn of_tab(figures: &Figures, panes: usize, layout: &Layout) -> Badge {
        Badge::of(figures, panes, (!figures.ports.is_empty()).then(String::new), layout)
    }

    /// `figures`, with `count` of what the badge counts and `ports` as it
    /// shows them, as `layout` says.
    fn of(figures: &Figures, count: usize, ports: Option<String>, layout: &Layout) -> Badge {
        let cpu = if figures.cpu < 0.05 { i18n::percent(0.0, 0) } else { percent(figures.cpu) };
        let shown: Vec<String> =
            [layout.usage_cpu.then_some(cpu), layout.usage_memory.then(|| compact_size(figures.mem))]
                .into_iter()
                .flatten()
                .collect();
        Badge {
            figures: (!shown.is_empty()).then(|| shown.join(" ")),
            count: layout.usage_processes.then(|| count.to_string()),
            ports: ports.filter(|_| layout.usage_ports),
        }
    }
}

/// Shows `shown` in `badge`, and in its tooltip `breakdown`, or with
/// `None`, or nothing to show, hides it.
pub fn show_badge(badge: &gtk::Widget, shown: Option<Badge>, breakdown: Option<Breakdown>) {
    let shown = shown.filter(|b| *b != Badge::default());
    // Its popover, if it has one, isn't among its parts (see `details`).
    let parts: Vec<gtk::Widget> =
        std::iter::successors(badge.first_child(), |c| c.next_sibling()).filter(|c| !c.is::<gtk::Popover>()).collect();
    if let (Some(shown), [figures, count_icon, count, ports_icon, ports]) = (&shown, parts.as_slice()) {
        let show = |label: &gtk::Widget, icon: Option<&gtk::Widget>, text: Option<&String>| {
            if let (Some(label), Some(text)) = (label.downcast_ref::<gtk::Label>(), text) {
                label.set_label(text);
            }
            label.set_visible(text.is_some_and(|t| !t.is_empty()));
            if let Some(icon) = icon {
                icon.set_visible(text.is_some());
            }
        };
        show(figures, None, shown.figures.as_ref());
        show(count, Some(count_icon), shown.count.as_ref());
        show(ports, Some(ports_icon), shown.ports.as_ref());
    }
    badge.set_visible(shown.is_some());
    set_breakdown(badge, breakdown.filter(|_| shown.is_some()));
}

/// "1 process", "3 processes".
pub fn processes(n: usize) -> String {
    ngettext!("{n} process", "{n} processes", n)
}

/// What a widget's tooltip lists: sections of a heading and a row for each
/// part, its name and its figures, then a line under them.
#[derive(Clone)]
pub struct Breakdown {
    pub sections: Vec<(String, Vec<Vec<String>>)>,
    pub footer: Option<String>,
}

/// Makes `widget`'s tooltip `breakdown` in a table, or with `None` takes
/// it away.
pub fn set_breakdown(widget: &impl IsA<gtk::Widget>, breakdown: Option<Breakdown>) {
    let widget = widget.upcast_ref::<gtk::Widget>();
    let first = !BREAKDOWN.is_set(widget);
    widget.set_has_tooltip(breakdown.is_some());
    BREAKDOWN.set(widget, breakdown);
    if !first {
        return;
    }
    widget.connect_query_tooltip(|widget, _, _, _, tooltip| {
        let kept = BREAKDOWN.shared(widget);
        let Some(breakdown) = kept.as_deref().and_then(Option::as_ref) else { return false };
        tooltip.set_custom(Some(&breakdown_table(breakdown)));
        true
    });
}

fn breakdown_table(breakdown: &Breakdown) -> gtk::Widget {
    let grid = gtk::Grid::builder().row_spacing(2).column_spacing(12).build();
    let rows = breakdown.sections.iter().flat_map(|(_, rows)| rows);
    let columns = rows.map(Vec::len).max().unwrap_or(1).max(1) as i32;
    let mut row = 0;
    for (i, (heading, cells_of)) in breakdown.sections.iter().enumerate() {
        let heading = gtk::Label::builder()
            .label(heading)
            .xalign(0.0)
            .margin_top(if i > 0 { 6 } else { 0 })
            .css_classes(["heading"])
            .build();
        grid.attach(&heading, 0, row, columns, 1);
        row += 1;
        for cells in cells_of {
            for (column, cell) in cells.iter().enumerate() {
                let label = gtk::Label::builder()
                    .label(cell)
                    .xalign(if column == 0 { 0.0 } else { 1.0 })
                    .max_width_chars(if column == 0 { 40 } else { -1 })
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .build();
                if column > 0 {
                    label.add_css_class("numeric");
                }
                grid.attach(&label, column as i32, row, 1, 1);
            }
            row += 1;
        }
    }
    if let Some(footer) = &breakdown.footer {
        let footer = gtk::Label::builder().label(footer).xalign(0.0).css_classes(["dim-label"]).build();
        grid.attach(&footer, 0, row, columns, 1);
    }
    grid.upcast()
}

/// What the tree is sorted by, the column whose heading was clicked, and
/// which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sort {
    by: By,
    descending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Name,
    Cpu,
    Memory,
    Processes,
    Ports,
}

impl By {
    const ALL: [By; 5] = [By::Name, By::Cpu, By::Memory, By::Processes, By::Ports];

    /// Its column's id.
    fn id(self) -> &'static str {
        match self {
            By::Name => "name",
            By::Cpu => "cpu",
            By::Memory => "memory",
            By::Processes => "processes",
            By::Ports => "ports",
        }
    }
}

/// The tree of `panes` as `read`: the panes under their tabs under their
/// workspaces, then Insulr itself and what's left of its processes.
fn build(panes: &[PaneRecord], mut read: Read) -> Vec<Fresh> {
    let mut rows: Vec<Row> = Vec::new();
    for pane in panes {
        let processes = read.panes.remove(&pane.pane.0).map(|figures| figures.tree).unwrap_or_default();
        let trees: Vec<Fresh> = processes.into_iter().map(Fresh::process).collect();
        let mut fresh = Fresh::group(format!("pane:{}", pane.pane.0), pane.pane.1.clone(), "view-grid-symbolic", trees);
        if fresh.children.is_empty() {
            // Translators: Its is a pane's.
            fresh.detail = gettext("No processes of its own");
        }
        fresh.leaf = Some(pane.leaf.clone());
        let workspace = Group {
            key: format!("workspace:{}", pane.workspace.0),
            name: pane.workspace.1.clone(),
            icon: "computer-symbolic",
            detail: String::new(),
        };
        let tab = Group {
            key: format!("tab:{}", pane.tab.0),
            name: pane.tab.1.clone(),
            icon: "view-paged-symbolic",
            detail: pane.tab.2.clone(),
        };
        rows.push((vec![workspace, tab], fresh));
    }
    let mut top = group_rows(rows, String::new());
    if let Some(mut insulr) = read.own.map(Fresh::process) {
        insulr.key = "insulr".into();
        insulr.name = gettext("Insulr, with WebKit's shared processes");
        insulr.icon = "applications-system-symbolic";
        top.push(insulr);
    }
    top
}

/// A group a row is in.
#[derive(Clone)]
struct Group {
    key: String,
    name: String,
    icon: &'static str,
    detail: String,
}

/// A row, under the groups it's in, outermost first.
type Row = (Vec<Group>, Fresh);

/// Rows grouped by the first part of their paths, in the order first seen.
fn group_rows(rows: Vec<Row>, prefix: String) -> Vec<Fresh> {
    let mut order: Vec<Group> = Vec::new();
    let mut groups: HashMap<String, Vec<Row>> = HashMap::new();
    let mut out = Vec::new();
    for (mut path, fresh) in rows {
        if path.is_empty() {
            out.push(fresh);
            continue;
        }
        let head = path.remove(0);
        if !groups.contains_key(&head.key) {
            order.push(head.clone());
        }
        groups.entry(head.key.clone()).or_default().push((path, fresh));
    }
    for group in order {
        let key = format!("{prefix}{}/", group.key);
        let rows = groups.remove(&group.key).unwrap_or_default();
        let children = group_rows(rows, key.clone());
        let mut fresh = Fresh::group(key, group.name, group.icon, children);
        fresh.detail = group.detail;
        out.push(fresh);
    }
    out
}

/// The treemap of the tree: each workspace with its panes inside it, as
/// big as the memory they use and as strong as the CPU.
fn map_items(fresh: &[Fresh]) -> Vec<treemap::Item> {
    let figures = |f: &Fresh| {
        // Translators: How much of the CPU it uses, such as 12% CPU.
        let cpu = gettext!("{percent} CPU", percent = percent(f.cpu));
        let mut figures = format!("{cpu}\n{}\n{}", glib::format_size(f.mem), processes(f.processes));
        let ports = port_numbers(&f.ports);
        if !ports.is_empty() {
            let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
            // Translators: {ports} are the numbers of ports.
            let listening = gettext!("Listening on {ports}", ports = i18n::list(&ports));
            figures.push_str(&format!("\n{listening}"));
        }
        figures
    };
    fresh
        .iter()
        .map(|top| {
            let color = if top.key == "insulr" { (0.5, 0.5, 0.5) } else { treemap::color_for(&top.name) };
            let panes = top
                .children
                .iter()
                .flat_map(|tab| tab.children.iter().map(move |pane| (tab, pane)))
                .filter(|(_, pane)| pane.leaf.is_some())
                .map(|(tab, pane)| treemap::Item {
                    label: pane.name.clone(),
                    tooltip: format!("{} › {} › {}\n{}", top.name, tab.name, pane.name, figures(pane)),
                    size: pane.mem as f64,
                    heat: pane.cpu / 100.0,
                    color,
                    leaf: pane.leaf.clone(),
                    children: Vec::new(),
                })
                .collect();
            treemap::Item {
                label: top.name.clone(),
                tooltip: format!("{}\n{}", top.name, figures(top)),
                size: top.mem as f64,
                heat: top.cpu / 100.0,
                color,
                leaf: None,
                children: panes,
            }
        })
        .collect()
}

/// A row of the tree as shown, kept across readings so the rows opened
/// stay open.
struct Node {
    key: String,
    name: RefCell<String>,
    detail: RefCell<String>,
    icon: Cell<&'static str>,
    cpu: Cell<f64>,
    mem: Cell<u64>,
    processes: Cell<usize>,
    ports: RefCell<Vec<Port>>,
    leaf: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    children: gio::ListStore,
    /// The widgets showing it now, to update in place.
    shown: RefCell<Vec<Shown>>,
}

/// A cell showing part of a node.
#[derive(Clone)]
enum Shown {
    Name(glib::WeakRef<gtk::Label>, glib::WeakRef<gtk::Image>, glib::WeakRef<gtk::TreeExpander>),
    Cpu(glib::WeakRef<gtk::Label>, glib::WeakRef<gtk::LevelBar>),
    Memory(glib::WeakRef<gtk::Label>, glib::WeakRef<gtk::LevelBar>),
    Processes(glib::WeakRef<gtk::Label>),
    Ports(glib::WeakRef<gtk::Label>),
}

fn node_of(item: &glib::Object) -> Option<Rc<Node>> {
    let row = item.downcast_ref::<gtk::TreeListRow>()?;
    let item = row.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
    let node = item.borrow::<Rc<Node>>().clone();
    Some(node)
}

impl Node {
    fn new(fresh: &Fresh) -> Rc<Node> {
        Rc::new(Node {
            key: fresh.key.clone(),
            name: RefCell::default(),
            detail: RefCell::default(),
            icon: Cell::new(fresh.icon),
            cpu: Cell::default(),
            mem: Cell::default(),
            processes: Cell::default(),
            ports: RefCell::default(),
            leaf: RefCell::default(),
            children: gio::ListStore::new::<glib::BoxedAnyObject>(),
            shown: RefCell::default(),
        })
    }

    /// Takes the figures read now, and its children's.
    fn update(&self, fresh: Fresh, sort: Sort) {
        *self.name.borrow_mut() = fresh.name;
        *self.detail.borrow_mut() = fresh.detail;
        self.icon.set(fresh.icon);
        self.cpu.set(fresh.cpu);
        self.mem.set(fresh.mem);
        self.processes.set(fresh.processes);
        *self.ports.borrow_mut() = fresh.ports;
        *self.leaf.borrow_mut() = fresh.leaf;
        reconcile(&self.children, fresh.children, sort);
        self.show();
    }

    fn show(&self) {
        let totals = TOTALS.get();
        let share = |part: f64, whole: f64| if whole > 0.0 { (part / whole).clamp(0.0, 1.0) } else { 0.0 };
        self.shown.borrow_mut().retain(|shown| match shown {
            Shown::Name(label, icon, expander) => {
                let (Some(label), Some(icon), Some(expander)) = (label.upgrade(), icon.upgrade(), expander.upgrade())
                else {
                    return false;
                };
                label.set_label(&self.name.borrow());
                let detail = self.detail.borrow();
                label.set_tooltip_text((!detail.is_empty()).then_some(detail.as_str()));
                icon.set_icon_name(Some(self.icon.get()));
                expander.set_hide_expander(self.children.n_items() == 0);
                true
            }
            Shown::Cpu(label, bar) => {
                let (Some(label), Some(bar)) = (label.upgrade(), bar.upgrade()) else { return false };
                label.set_label(&i18n::percent(self.cpu.get(), 1));
                bar.set_value(share(self.cpu.get(), totals.0));
                true
            }
            Shown::Memory(label, bar) => {
                let (Some(label), Some(bar)) = (label.upgrade(), bar.upgrade()) else { return false };
                label.set_label(&glib::format_size(self.mem.get()));
                bar.set_value(share(self.mem.get() as f64, totals.1 as f64));
                true
            }
            Shown::Processes(label) => {
                let Some(label) = label.upgrade() else { return false };
                label.set_label(&self.processes.get().to_string());
                true
            }
            Shown::Ports(label) => {
                let Some(label) = label.upgrade() else { return false };
                let ports = self.ports.borrow();
                label.set_label(&ports_label(&ports));
                let each: Vec<String> = sorted_ports(&ports)
                    .iter()
                    .map(|p| i18n::list(&[format!("{} {}", p.address, p.protocol()), p.process()]))
                    .collect();
                label.set_tooltip_text((!each.is_empty()).then(|| each.join("\n")).as_deref());
                true
            }
        });
    }
}

/// Makes `store` hold `fresh`, sorted, keeping the nodes it already has for
/// the same rows.
fn reconcile(store: &gio::ListStore, mut fresh: Vec<Fresh>, sort: Sort) {
    let order = |a: &Fresh, b: &Fresh| match sort.by {
        By::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        By::Cpu => a.cpu.total_cmp(&b.cpu).then(a.mem.cmp(&b.mem)),
        By::Memory => a.mem.cmp(&b.mem).then(a.cpu.total_cmp(&b.cpu)),
        By::Processes => a.processes.cmp(&b.processes).then(a.mem.cmp(&b.mem)),
        By::Ports => port_numbers(&a.ports).len().cmp(&port_numbers(&b.ports).len()).then(a.mem.cmp(&b.mem)),
    };
    fresh.sort_by(|a, b| if sort.descending { order(b, a) } else { order(a, b) });
    let existing: HashMap<String, glib::BoxedAnyObject> = (0..store.n_items())
        .filter_map(|i| store.item(i).and_downcast::<glib::BoxedAnyObject>())
        .map(|item| {
            let key = item.borrow::<Rc<Node>>().key.clone();
            (key, item)
        })
        .collect();
    let mut items = Vec::with_capacity(fresh.len());
    for f in fresh {
        let item = existing.get(&f.key).cloned().unwrap_or_else(|| glib::BoxedAnyObject::new(Node::new(&f)));
        item.borrow::<Rc<Node>>().update(f, sort);
        items.push(item);
    }
    let same = items.len() == store.n_items() as usize
        && items.iter().enumerate().all(|(i, item)| store.item(i as u32).as_ref() == Some(item.upcast_ref()));
    if !same {
        store.splice(0, store.n_items(), &items);
    }
}

/// The dialog, while it's open.
struct Usage {
    store: gio::ListStore,
    /// The panes as they were when the reading under way started, and the
    /// rows last read, to sort another way.
    asked: RefCell<Vec<PaneRecord>>,
    rows: RefCell<Vec<Fresh>>,
    sort: Cell<Sort>,
    /// The keys of the rows opened, to open them again when they're shown
    /// anew.
    expanded: RefCell<HashSet<String>>,
    total: gtk::Label,
    map: Rc<Map>,
    panes: Box<dyn Fn() -> Vec<PaneRecord>>,
    /// This computer and the others, each a card.
    machines: gtk::FlowBox,
    hosts: Box<dyn Fn() -> Vec<Machine>>,
    cards: RefCell<Vec<(Shape, Card)>>,
    /// Insulr's own processes are listed too.
    own: bool,
}

/// What this computer is called among the machines, in the settings too, as
/// the others are called by their names, which can't have a space.
/// Resource Usage shows it in the user's language (see `Machine::called`).
pub const THIS_COMPUTER: &str = "This computer";

/// A machine Resource Usage shows: this computer, or another as it
/// reported, or why it hasn't.
pub struct Machine {
    pub name: String,
    pub usage: Option<HostUsage>,
    pub problem: Option<String>,
    /// For a machine hidden from the sidebar's meters: shows it there again.
    pub show: Option<Rc<dyn Fn()>>,
}

impl Machine {
    /// What its card says it is.
    fn called(&self) -> String {
        match self.name.as_str() {
            THIS_COMPUTER => gettext("This computer"),
            name => name.to_string(),
        }
    }
}

/// What tells one machine's card from another's: its name, whether it
/// has figures or what it says in their place, and whether it's hidden
/// from the sidebar. A card stays while this does, and its figures change.
#[derive(Debug, Clone, PartialEq)]
struct Shape {
    name: String,
    said: Option<String>,
    hidden: bool,
}

impl Shape {
    fn of(machine: &Machine) -> Shape {
        let said = match machine.usage {
            Some(_) => None,
            None => Some(machine.problem.clone().unwrap_or_else(|| gettext("Waiting for it to report"))),
        };
        Shape { name: machine.name.clone(), said, hidden: machine.show.is_some() }
    }
}

/// A machine's card: its name, then its CPU, memory and disk, each with a
/// bar, which `show` changes as it reads them again.
struct Card {
    root: gtk::Box,
    /// What each of CPU, memory and disk comes to, and its bar.
    figures: Vec<(gtk::Label, gtk::LevelBar)>,
}

impl Card {
    fn new(machine: &Machine) -> Card {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .width_request(220)
            .css_classes(["card", "machine-card"])
            .build();
        root.append(&gtk::Label::builder().label(machine.called()).xalign(0.0).css_classes(["heading"]).build());
        let mut figures = Vec::new();
        match machine.usage {
            Some(usage) => {
                for (what, said, share) in figures_of(&usage) {
                    let line = gtk::Box::builder().spacing(8).build();
                    line.append(
                        &gtk::Label::builder().label(what).xalign(0.0).hexpand(true).css_classes(["caption"]).build(),
                    );
                    let said =
                        gtk::Label::builder().label(said).css_classes(["caption", "dim-label", "numeric"]).build();
                    line.append(&said);
                    root.append(&line);
                    let bar = gtk::LevelBar::builder()
                        .min_value(0.0)
                        .max_value(1.0)
                        .value(share)
                        .accessible_role(gtk::AccessibleRole::Presentation)
                        .build();
                    root.append(&bar);
                    figures.push((said, bar));
                }
            }
            None => {
                let said = Shape::of(machine).said.unwrap_or_default();
                root.append(
                    &gtk::Label::builder().label(said).xalign(0.0).wrap(true).css_classes(["dim-label"]).build(),
                );
            }
        }
        if let Some(show) = machine.show.clone() {
            let line = gtk::Box::builder().spacing(8).margin_top(4).build();
            line.append(
                &gtk::Label::builder()
                    .label(gettext("Hidden from the sidebar"))
                    .xalign(0.0)
                    .hexpand(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            let button = gtk::Button::builder()
                .label(pgettext("an action", "Show"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let hidden = line.downgrade();
            button.connect_clicked(move |_| {
                show();
                if let Some(line) = hidden.upgrade() {
                    line.set_visible(false);
                }
            });
            line.append(&button);
            root.append(&line);
        }
        Card { root, figures }
    }

    /// Shows what `machine` uses now.
    fn show(&self, machine: &Machine) {
        let Some(usage) = machine.usage else { return };
        for ((label, bar), (_, said, share)) in self.figures.iter().zip(figures_of(&usage)) {
            label.set_label(&said);
            bar.set_value(share);
        }
    }
}

/// What a machine's CPU, memory and disk each come to, and as a share of
/// what it has.
fn figures_of(usage: &HostUsage) -> [(String, String, f64); 3] {
    let gib = |mib: u64| mib as f64 / 1024.0;
    let of_gib = |used: String, total: String| {
        gettext!(
            // Translators: The memory or the disk used of all there is.
            "{used}/{total} GiB",
            used = used,
            total = total
        )
    };
    let cpu_share = if usage.cpus == 0 { 0.0 } else { (f64::from(usage.cpu_cores) / f64::from(usage.cpus)).min(1.0) };
    [
        (
            gettext("CPU"),
            ngettext!(
                // Translators: How many of its {n} CPUs are busy, such as 1.5
                // of 8.
                "{busy} of {n} CPU",
                "{busy} of {n} CPUs",
                usage.cpus as usize,
                busy = i18n::decimal(usage.cpu_cores.into(), 1)
            ),
            cpu_share,
        ),
        (
            gettext("Memory"),
            of_gib(i18n::decimal(gib(usage.memory_used_mib), 1), i18n::decimal(gib(usage.memory_total_mib), 1)),
            usage.memory_share(),
        ),
        (
            gettext("Disk"),
            of_gib(format!("{:.0}", gib(usage.disk_used_mib)), format!("{:.0}", gib(usage.disk_total_mib))),
            usage.disk_share(),
        ),
    ]
}

impl Usage {
    /// What to read of the panes as they are now. The machines, which
    /// take no reading, show as they are meanwhile.
    fn ask(&self) -> Asked {
        self.show_machines();
        let panes = (self.panes)();
        let asked = panes.iter().map(|pane| (pane.pane.0, pane.started.clone())).collect();
        *self.asked.borrow_mut() = panes;
        Asked { panes: asked, ports: true, own: self.own }
    }

    /// Shows the machines as they are now: their cards made again when
    /// they've come, gone or changed (see `Shape`), else only their
    /// figures, so that a click on a card isn't lost to a new one.
    fn show_machines(&self) {
        let machines = (self.hosts)();
        let shapes: Vec<Shape> = machines.iter().map(Shape::of).collect();
        let mut cards = self.cards.borrow_mut();
        if !cards.iter().map(|(shape, _)| shape).eq(shapes.iter()) {
            self.machines.remove_all();
            *cards = machines.iter().map(|machine| (Shape::of(machine), Card::new(machine))).collect();
            for (_, card) in cards.iter() {
                self.machines.append(&card.root);
            }
            return;
        }
        for ((_, card), machine) in cards.iter().zip(&machines) {
            card.show(machine);
        }
    }

    /// Shows what was read of the panes asked about.
    fn show(&self, read: Read) {
        let fresh = build(&self.asked.take(), read);
        let totals = (fresh.iter().fold(0.0, |sum, f| sum + f.cpu), fresh.iter().map(|f| f.mem).sum::<u64>());
        let ports: Vec<Port> = fresh.iter().flat_map(|f| f.ports.iter().cloned()).collect();
        let (cpu, memory) = (i18n::percent(totals.0, 1), glib::format_size(totals.1));
        let processes = processes(fresh.iter().map(|f| f.processes).sum());
        self.total.set_label(&match port_numbers(&ports).len() {
            // Translators: {cpu} is such as 12.5%, {memory} such as 1.2 GB,
            // and {processes} such as 3 processes.
            0 => gettext!("{cpu} of a core and {memory} in all, {processes}", cpu, memory, processes),
            // Translators: {cpu} is such as 12.5%, {memory} such as 1.2 GB,
            // and {processes} such as 3 processes.
            n => ngettext!(
                "{cpu} of a core and {memory} in all, {processes}, listening on {n} port",
                "{cpu} of a core and {memory} in all, {processes}, listening on {n} ports",
                n,
                cpu,
                memory,
                processes
            ),
        });
        TOTALS.set(totals);
        self.map.set_items(map_items(&fresh));
        *self.rows.borrow_mut() = fresh.clone();
        reconcile(&self.store, fresh, self.sort.get());
    }

    /// Sorts the rows as the heading clicked says.
    fn sort_again(&self) {
        let rows = self.rows.borrow().clone();
        reconcile(&self.store, rows, self.sort.get());
    }
}

/// Opens the dialog over `parent`'s window, called `title`, at the pane
/// numbered `at` if given (see `panes::id`), with Insulr's `own` processes
/// or without them. `panes` lists the panes as they are now, `go` and
/// shows one.
pub fn open(
    parent: &impl IsA<gtk::Widget>,
    title: Said,
    at: Option<u64>,
    own: bool,
    panes: impl Fn() -> Vec<PaneRecord> + 'static,
    hosts: impl Fn() -> Vec<Machine> + 'static,
    go: impl Fn(&gtk::Widget) + 'static,
) {
    let dialog = adw::Dialog::builder().content_width(860).content_height(720).build();
    asking::titled(&dialog, title);
    // Going to a pane closes the dialog, which would hide it.
    let closing = dialog.downgrade();
    let go = Rc::new(move |leaf: &gtk::Widget| {
        if let Some(dialog) = closing.upgrade() {
            dialog.close();
        }
        go(leaf);
    });

    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let total = gtk::Label::builder().xalign(0.0).css_classes(["dim-label"]).build();
    let map_go = go.clone();
    let map = Map::new(move |leaf| map_go(leaf));
    let machines = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(8)
        .row_spacing(8)
        .min_children_per_line(1)
        .max_children_per_line(4)
        .homogeneous(true)
        .build();
    crate::a11y::name(&machines, &gettext("Machines"));
    let usage = Rc::new(Usage {
        store: store.clone(),
        asked: RefCell::default(),
        rows: RefCell::default(),
        sort: Cell::new(Sort { by: By::Memory, descending: true }),
        expanded: RefCell::default(),
        total: total.clone(),
        map: map.clone(),
        panes: Box::new(panes),
        machines: machines.clone(),
        hosts: Box::new(hosts),
        cards: RefCell::default(),
        own,
    });
    let tree = gtk::TreeListModel::new(store, false, false, |item| {
        let item = item.downcast_ref::<glib::BoxedAnyObject>()?;
        let children = item.borrow::<Rc<Node>>().children.clone();
        Some(children.upcast())
    });
    let selection = gtk::SingleSelection::new(Some(tree));
    let columns = gtk::ColumnView::builder()
        .model(&selection)
        .reorderable(false)
        .show_row_separators(false)
        .css_classes(["data-table", "usage-tree"])
        .build();
    crate::a11y::name(&columns, &gettext("Resource usage"));
    let columns_by = [
        name_column(&usage),
        figure_column(&gettext("CPU"), 90, |node, label, bar| {
            Shown::Cpu(label.downgrade(), bar.expect("a bar").downgrade()).tap(node)
        }),
        figure_column(&gettext("Memory"), 110, |node, label, bar| {
            Shown::Memory(label.downgrade(), bar.expect("a bar").downgrade()).tap(node)
        }),
        figure_column(&gettext("Processes"), 0, |node, label, _| Shown::Processes(label.downgrade()).tap(node)),
        figure_column(&gettext("Ports"), 0, |node, label, _| Shown::Ports(label.downgrade()).tap(node)),
    ];
    // Clicking a heading sorts by it, and again the other way. The tree is
    // sorted as it's read (see `reconcile`), so the columns' sorters only
    // say which heading was clicked.
    for (column, by) in columns_by.iter().zip(By::ALL) {
        column.set_id(Some(by.id()));
        column.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
        columns.append_column(column);
    }
    columns.sort_by_column(Some(&columns_by[2]), gtk::SortType::Descending);
    if let Some(sorter) = columns.sorter().and_downcast::<gtk::ColumnViewSorter>() {
        let weak = Rc::downgrade(&usage);
        sorter.connect_changed(move |sorter, _| {
            let Some(usage) = weak.upgrade() else { return };
            let id = sorter.primary_sort_column().and_then(|c| c.id());
            let Some(by) = By::ALL.into_iter().find(|by| id.as_deref() == Some(by.id())) else { return };
            let descending = sorter.primary_sort_order() == gtk::SortType::Descending;
            usage.sort.set(Sort { by, descending });
            usage.sort_again();
        });
    }
    // Activating a pane's row shows that pane.
    columns.connect_activate(move |view, position| {
        let Some(node) = view.model().and_then(|m| m.item(position)).and_then(|item| node_of(&item)) else { return };
        let leaf = node.leaf.borrow().as_ref().and_then(|l| l.upgrade());
        if let Some(leaf) = leaf {
            go(&leaf);
        }
    });

    let note = gtk::Label::builder()
        .label(gettext(
            // Translators: Top and sudo are commands, and RES is a column of
            // top's.
            "Each pane counts the processes it started and everything they started, and a browser or viewer the \
             processes its pages run in; a process two panes share counts once. Memory is what's resident, as \
             top's RES. Ports are those its processes listen on for TCP connections, and the UDP ports they have \
             bound outside the range the system picks from for outgoing traffic; another user's processes, such \
             as those sudo runs, can't be asked for theirs. Click a heading to sort by it, and activate a pane's \
             row, or double-click it in the map, to go to it.",
        ))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    body.append(&machines);
    body.append(&total);
    body.append(&gtk::Frame::builder().child(&map.area).css_classes(["treemap-frame"]).build());
    // The table keeps room for about ten rows however many machines are
    // listed above it, and the dialog scrolls to show more.
    let table = gtk::ScrolledWindow::builder()
        .child(&columns)
        .vexpand(true)
        .min_content_height(320)
        .css_classes(["card"])
        .build();
    body.append(&table);
    body.append(&note);
    let scrolled = gtk::ScrolledWindow::builder().child(&body).hscrollbar_policy(gtk::PolicyType::Never).build();

    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scrolled));
    dialog.set_child(Some(&view));

    let (asking, showing) = (Rc::downgrade(&usage), Rc::downgrade(&usage));
    // The pane to open at, once the first reading has its row.
    let at = Cell::new(at.map(|pane| format!("pane:{pane}")));
    let (view, selected) = (columns.downgrade(), selection.downgrade());
    let reader = Reader::new(
        move || asking.upgrade().map(|usage| usage.ask()).unwrap_or_default(),
        move |read| {
            let Some(usage) = showing.upgrade() else { return };
            usage.show(read);
            if let (Some(key), Some(columns), Some(selection)) = (at.take(), view.upgrade(), selected.upgrade()) {
                reveal(&usage, &columns, &selection, &key);
            }
        },
    );
    reader.read();
    // The first reading has no CPU figures yet: another shortly after.
    let weak = Rc::downgrade(&reader);
    glib::timeout_add_local_once(Duration::from_millis(500), move || {
        if let Some(reader) = weak.upgrade() {
            reader.read();
        }
    });
    let weak = Rc::downgrade(&reader);
    let timer = glib::timeout_add_local(every(), move || match weak.upgrade() {
        Some(reader) => {
            reader.read();
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
    let held = RefCell::new(Some((usage, reader, timer)));
    dialog.connect_closed(move |_| {
        if let Some((_, _, timer)) = held.take() {
            timer.remove();
        }
    });
    dialog.present(Some(parent));
}

/// Opens the rows down to the one `key` names and every row under it, then
/// selects it and scrolls to it.
fn reveal(usage: &Usage, columns: &gtk::ColumnView, selection: &gtk::SingleSelection, key: &str) {
    fn holds(node: &Node, key: &str) -> bool {
        (0..node.children.n_items()).filter_map(|i| node.children.item(i).and_downcast::<glib::BoxedAnyObject>()).any(
            |item| {
                let child = item.borrow::<Rc<Node>>().clone();
                child.key == key || holds(&child, key)
            },
        )
    }
    // Opening a row puts its children after it, to look through next.
    let mut position = 0;
    while let Some(row) = selection.item(position).and_downcast::<gtk::TreeListRow>() {
        let Some(node) = node_of(row.upcast_ref()) else { return };
        let here = node.key == key;
        if here || holds(&node, key) {
            usage.expanded.borrow_mut().insert(node.key.clone());
            row.set_expanded(true);
        }
        if here {
            let mut under = position + 1;
            while let Some(below) = selection.item(under).and_downcast::<gtk::TreeListRow>()
                && below.depth() > row.depth()
            {
                if let Some(node) = node_of(below.upcast_ref()) {
                    usage.expanded.borrow_mut().insert(node.key.clone());
                }
                below.set_expanded(true);
                under += 1;
            }
            selection.set_selected(position);
            columns.scroll_to(position, None, gtk::ListScrollFlags::FOCUS, None);
            return;
        }
        position += 1;
    }
}

impl Shown {
    /// Shows `node` here from now on.
    fn tap(self, node: &Node) {
        node.shown.borrow_mut().push(self);
    }
}

/// The first column: the row's name, under the expander that opens it.
fn name_column(usage: &Rc<Usage>) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        // Enough of the name to tell it by: with large text the table
        // scrolls sideways instead.
        let label = gtk::Label::builder().xalign(0.0).width_chars(12).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let icon = gtk::Image::new();
        let content = gtk::Box::builder().spacing(8).build();
        content.append(&icon);
        content.append(&label);
        let expander = gtk::TreeExpander::builder().child(&content).indent_for_icon(true).build();
        item.set_child(Some(&expander));
    });
    let weak = Rc::downgrade(usage);
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
        let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
        let Some(node) = node_of(row.upcast_ref()) else { return };
        expander.set_list_row(Some(&row));
        let content = expander.child();
        let icon = content.as_ref().and_then(|c| c.first_child()).and_downcast::<gtk::Image>();
        let label = content.as_ref().and_then(|c| c.last_child()).and_downcast::<gtk::Label>();
        if let (Some(label), Some(icon)) = (label, icon) {
            Shown::Name(label.downgrade(), icon.downgrade(), expander.downgrade()).tap(&node);
        }
        let Some(usage) = weak.upgrade() else { return };
        node.show();
        // Opened again if it was open before it was shown anew.
        if usage.expanded.borrow().contains(&node.key) && !row.is_expanded() {
            row.set_expanded(true);
        }
        let (weak, key) = (Rc::downgrade(&usage), node.key.clone());
        let handler = row.connect_expanded_notify(move |row| {
            if let Some(usage) = weak.upgrade() {
                let mut expanded = usage.expanded.borrow_mut();
                if row.is_expanded() {
                    expanded.insert(key.clone());
                } else {
                    expanded.remove(&key);
                }
            }
        });
        EXPANDED_HANDLER.set(item, (row.downgrade(), handler));
    });
    factory.connect_unbind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        if let Some((row, handler)) = EXPANDED_HANDLER.take(item)
            && let Some(row) = row.upgrade()
        {
            row.disconnect(handler);
        }
    });
    gtk::ColumnViewColumn::builder()
        .title(pgettext("a column of a table", "Name"))
        .factory(&factory)
        .expand(true)
        .resizable(true)
        .build()
}

/// A column of figures, with a bar for its share of the whole when `bar`
/// is wide enough for one.
fn figure_column(
    title: &str,
    bar: i32,
    show: impl Fn(&Node, &gtk::Label, Option<&gtk::LevelBar>) + 'static,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let content = gtk::Box::builder().spacing(8).build();
        let label = gtk::Label::builder().xalign(1.0).width_chars(8).css_classes(["numeric"]).build();
        content.append(&label);
        if bar > 0 {
            let level = gtk::LevelBar::builder()
                .min_value(0.0)
                .max_value(1.0)
                .width_request(bar / 2)
                .valign(gtk::Align::Center)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            level.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_LOW));
            level.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_HIGH));
            level.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_FULL));
            content.append(&level);
        }
        item.set_child(Some(&content));
    });
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let Some(node) = item.item().and_then(|row| node_of(&row)) else { return };
        let Some(content) = item.child() else { return };
        let label = content.first_child().and_downcast::<gtk::Label>();
        let level = content.last_child().and_downcast::<gtk::LevelBar>();
        if let Some(label) = label {
            show(&node, &label, level.as_ref());
            node.show();
        }
    });
    gtk::ColumnViewColumn::builder().title(title).factory(&factory).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(n: u64, workspace: &str, tab: usize) -> Row {
        let group = |key: String, name: String| Group { key, name, icon: "", detail: String::new() };
        let path = vec![
            group(format!("workspace:{workspace}"), workspace.to_string()),
            group(format!("tab:{tab}"), format!("Tab {tab}")),
        ];
        let mut fresh = Fresh::group(format!("pane:{n}"), format!("{n}"), "", Vec::new());
        fresh.cpu = n as f64;
        fresh.mem = n * 100;
        fresh.processes = 1;
        (path, fresh)
    }

    #[test]
    fn panes_add_up_through_their_groups() {
        let rows = vec![pane(1, "app1", 1), pane(2, "app1", 1), pane(3, "app2", 2)];
        let top = group_rows(rows, String::new());
        assert_eq!(top.len(), 2);
        let app1 = &top[0];
        assert_eq!((app1.name.as_str(), app1.cpu, app1.mem, app1.processes), ("app1", 3.0, 300, 2));
        // keys say where a row is, so the same name elsewhere is another row
        assert_ne!(top[0].key, top[1].key);
        let tab = &app1.children[0];
        assert_eq!(tab.children.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["1", "2"]);
        let map = map_items(&top);
        assert_eq!(map[0].children.len(), 0, "rows without a pane aren't in the map");
    }

    #[test]
    fn processes_count_once() {
        let mut reading = reading(&[(10, 1, 0, 0), (11, 10, 0, 0), (12, 11, 0, 0)]);
        let proc = reading.tree(10).unwrap();
        assert_eq!((proc.pid, proc.name.as_str(), proc.mem, proc.total_mem), (10, "p10", 4096, 3 * 4096));
        assert_eq!((proc.processes, proc.children[0].children[0].pid), (3, 12));
        let row = Fresh::process(proc);
        assert_eq!((row.name.as_str(), row.processes, row.mem), ("p10 (10)", 3, 3 * 4096));
        assert_eq!(row.children[0].children[0].key, "process:12");
        // a pane whose process another pane has counted adds nothing
        assert!(reading.tree(11).is_none());
        assert!(read_processes().contains_key(&(std::process::id() as i32)));
    }

    /// A reading of processes given as `(pid, parent, session, tty)`.
    fn reading(processes: &[(i32, i32, i32, i32)]) -> Reading {
        let processes: HashMap<i32, Process> = processes
            .iter()
            .map(|&(pid, parent, session, tty)| {
                let name = format!("p{pid}");
                (pid, Process { parent, session, tty, foreground: session, ticks: 0, rss: 4096, name })
            })
            .collect();
        let children = children_of(&processes);
        Reading {
            processes,
            children,
            cpu: HashMap::new(),
            claimed: HashSet::new(),
            listening: None,
            shared: HashMap::new(),
        }
    }

    #[test]
    fn a_shared_terminals_shells_go_to_their_panes() {
        // a terminal, 20, with two shells, one running a program that
        // leads no session and one a multiplexer whose shell does
        let table = [
            (20, 1, 5, 0),
            (21, 20, 21, 34816),
            (22, 20, 22, 34817),
            (23, 21, 21, 34816),
            (24, 22, 24, 34818),
            (30, 1, 30, 34819),
        ];
        let mut reading = reading(&table);
        assert_eq!(shells_under(&reading.processes, &reading.children, &[20]), [21, 22, 24]);
        assert_eq!(shells_under(&reading.processes, &reading.children, &[20, 22]), [21, 22, 24]);
        // found once for the terminal, each pane takes those started for it
        reading.shared.insert(vec![20], vec![(21, Some(7)), (22, Some(8)), (24, Some(8))]);
        let shared = |pids: &[i32]| Started { shared: vec![20], pids: pids.to_vec() };
        assert_eq!(reading.started(7, &shared(&[30])), [21, 30]);
        assert_eq!(reading.started(9, &shared(&[])), Vec::<i32>::new());
        let figures = reading.figures(8, &shared(&[]));
        assert_eq!((figures.processes, figures.mem), (2, 2 * 4096));
        // a pane with a terminal of its own has what it started
        let alone = Started { shared: Vec::new(), pids: vec![20] };
        assert_eq!(reading.figures(1, &alone).processes, 3);
    }

    #[test]
    fn stat_lines_with_odd_names() {
        let rest = "S 4200 4242 4242 34829 4250 4194560 1 0 0 0 7 5 0 0 20 0 1 0 100 1000 3";
        let p = parse_stat(&format!("4242 (a (b) c) {rest} 18446744073709551615"), 4096).unwrap();
        assert_eq!((p.name.as_str(), p.parent, p.session, p.tty, p.foreground), ("a (b) c", 4200, 4242, 34829, 4250));
        assert_eq!((p.ticks, p.rss), (12, 3 * 4096));
        // nothing in the foreground of a terminal it doesn't have
        assert_eq!(
            parse_stat(&format!("7 (kthreadd) {}", rest.replace("34829 4250", "0 -1")), 4096).unwrap().foreground,
            -1
        );
        assert!(parse_stat("4242 (zsh) S 4200", 4096).is_none());
    }

    #[test]
    fn panes_from_environments() {
        assert_eq!(pane_number(b"HOME=/h\0INSULR_PANE=12\0SHELL=/bin/zsh\0"), Some(12));
        assert_eq!(pane_number(b"MY_INSULR_PANE=3\0"), None);
        assert_eq!(pane_number(b"HOME=/h\0"), None);
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn listening_sockets_from_proc_net() {
        assert_eq!(parse_address("0100007F:1F90"), Some("127.0.0.1:8080".parse().unwrap()));
        assert_eq!(parse_address("00000000000000000000000001000000:1435"), Some("[::1]:5173".parse().unwrap()));
        assert_eq!(parse_address("00000000000000000000000000000000:0050"), Some("[::]:80".parse().unwrap()));
        assert_eq!(parse_address("0100007F"), None);
        assert_eq!(parse_address("01007F:1F90"), None);
        let head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        let tcp = format!(
            "{head}   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 101 1\n   \
             1: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 102 1\n"
        );
        let udp = format!(
            "{head} 10: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 201 2\n \
             11: 00000000:9C40 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 202 2\n \
             12: 0100007F:0035 0100007F:0035 01 00000000:00000000 00:00000000 00000000  1000        0 203 2\n"
        );
        let mut sockets = Sockets::new();
        listening_in(&tcp, false, &(32768..=60999), &mut sockets);
        listening_in(&udp, true, &(32768..=60999), &mut sockets);
        // the established connection, the UDP socket on an ephemeral port
        // and the connected one don't listen
        let mut inodes: Vec<u64> = sockets.keys().copied().collect();
        inodes.sort();
        assert_eq!(inodes, [101, 201]);
        assert_eq!(sockets[&201], ("0.0.0.0:5353".parse().unwrap(), true));
    }

    #[test]
    fn own_listening_sockets_are_found_once() {
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut listening = Listening::new();
        let own = std::process::id() as i32;
        let ports = listening.claim(own, "test").unwrap_or_default();
        let found = |port: u16| ports.iter().any(|p| p.address.port() == port);
        assert!(found(tcp.local_addr().unwrap().port()));
        // the kernel picked the UDP socket's port, as for a client
        assert!(!found(udp.local_addr().unwrap().port()));
        assert!(
            listening
                .claim(own, "test")
                .unwrap_or_default()
                .iter()
                .all(|p| p.address.port() != tcp.local_addr().unwrap().port())
        );
    }

    #[test]
    fn badges_show_what_is_chosen() {
        let port = |number: u16, udp: bool| Port {
            address: SocketAddr::new(IpAddr::from([127, 0, 0, 1]), number),
            udp,
            pid: 1,
            name: "node".into(),
        };
        assert_eq!(ports_label(&[]), "");
        assert_eq!(ports_label(&[port(8080, false), port(5173, false), port(5173, true)]), "5173 8080");
        assert_eq!(ports_label(&[port(3000, false), port(8080, false), port(9229, false)]), "3000 +2");
        let figures =
            Figures { cpu: 1.5, mem: 140_200_000, processes: 3, ports: vec![port(5173, false)], ..Figures::default() };
        let mut layout = Layout::default();
        assert_eq!(
            Badge::of_pane(&figures, &layout),
            Badge { figures: Some("1.5% 140M".into()), count: Some("3".into()), ports: Some("5173".into()) }
        );
        // a tab's row counts its panes, and marks that there are ports
        let tab = Badge::of_tab(&figures, 2, &layout);
        assert_eq!((tab.count.as_deref(), tab.ports.as_deref()), (Some("2"), Some("")));
        assert!(Badge::of_tab(&Figures::default(), 1, &layout).ports.is_none());
        layout.usage_cpu = false;
        layout.usage_ports = false;
        assert_eq!(Badge::of_pane(&figures, &layout).figures.as_deref(), Some("140M"));
        assert!(Badge::of_pane(&figures, &layout).ports.is_none());
        layout.usage_memory = false;
        layout.usage_processes = false;
        assert_eq!(Badge::of_pane(&figures, &layout), Badge::default());
        assert_eq!(short(1.5, 1000, &layout), None);
    }

    #[test]
    fn counts_and_sizes() {
        assert_eq!(processes(1), "1 process");
        assert_eq!(processes(3), "3 processes");
        // English here, as no test sets the locale.
        for cpu in [0.0, 2.54, 9.99, 10.0, 387.2] {
            assert_eq!(percent(cpu), plain_percent(cpu));
        }
        assert_eq!(compact_size(512_000), "512K");
        assert_eq!(compact_size(140_200_000), "140M");
        assert_eq!(compact_size(1_234_000_000), "1.2G");
        assert_eq!(compact_size(12_340_000_000), "12G");
        for bytes in [0, 1, 999, 1000, 1500, 999_949, 1_000_000, 480_000_000, 12_340_000_000, u64::MAX] {
            assert_eq!(plain_size(bytes).replace('\u{a0}', " "), glib::format_size(bytes).replace('\u{a0}', " "));
        }
    }
}
