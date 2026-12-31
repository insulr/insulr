//! Usage reported from somewhere Insulr can't read `/proc` itself: inside
//! a connection, such as a shell over ssh or in a container, or on another
//! machine. A small sh and awk script runs there and reads its `/proc`
//! every two seconds: what the processes under a shell use, and the
//! machine's CPU, memory and root filesystem.
//!
//! In a connection the script writes each reading to the terminal as VTE's
//! termprop OSC (`OSC 666 ; vte.ext.insulr.usage=… ST`), which the pane's
//! built-in terminal hears and nothing shows. For a host it prints each as
//! a line instead, which the app reads from the command that runs it there
//! (`ssh devbox sh`, say, with the script on its input). Either way a
//! reading is `name=value` pairs separated by commas (see `Reading`).

use crate::agents;
use crate::hosts::LONGEST_HOST;

/// The termprop a connection's readings set.
pub const TERMPROP: &str = "vte.ext.insulr.usage";
/// What starts each line a host's script prints.
pub const LINE: &str = "insulr-usage ";

/// One reading. The figures about a shell's processes are there only from
/// a connection, the machine's from both.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    /// The shell whose processes it counts, there.
    pub pid: i32,
    /// Their CPU, as a share of one core in percent, and resident memory in
    /// bytes, and how many there are.
    pub cpu: f64,
    pub mem: u64,
    pub processes: usize,
    /// The machine's name, its CPUs and how many of them are busy.
    pub host: String,
    pub cpus: u32,
    pub load: f64,
    /// Its memory used (all but what's available) and in all, and its root
    /// filesystem's, in bytes.
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk_used: u64,
    pub disk_total: u64,
}

impl Reading {
    /// `pid=…,cpu=…,…` as the script writes it; `None` without a host.
    pub fn parse(text: &str) -> Option<Reading> {
        let mut reading = Reading::default();
        for pair in text.trim().split(',') {
            let Some((key, value)) = pair.split_once('=') else { continue };
            let number = || value.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
            match key {
                "pid" => reading.pid = value.parse().unwrap_or(0),
                "cpu" => reading.cpu = number().unwrap_or(0.0),
                "mem" => reading.mem = number().unwrap_or(0.0) as u64,
                "procs" => reading.processes = number().unwrap_or(0.0) as usize,
                "host" => reading.host = agents::one_line(value, LONGEST_HOST).unwrap_or_default(),
                "cpus" => reading.cpus = number().unwrap_or(0.0) as u32,
                "load" => reading.load = number().unwrap_or(0.0),
                "memused" => reading.mem_used = number().unwrap_or(0.0) as u64,
                "memtotal" => reading.mem_total = number().unwrap_or(0.0) as u64,
                "diskused" => reading.disk_used = number().unwrap_or(0.0) as u64,
                "disktotal" => reading.disk_total = number().unwrap_or(0.0) as u64,
                _ => {}
            }
        }
        (!reading.host.is_empty()).then_some(reading)
    }
}

/// The awk program that reads and reports, every two seconds until the
/// shell `root` has gone or what it writes to can't be written to: with
/// `osc`, as termprop OSC, else as lines. It has no `'`, so it can go
/// inside them, and each statement ends in `;`, so it can go on one line.
/// It runs in the locale C, as mawk writes `3,1` where decimals have a
/// comma, which ends a figure here.
const AWK: &str = r#"
BEGIN {
  esc = sprintf("%c", 27); bs = sprintf("%c", 92);
  getline me < "/proc/self/stat"; close("/proc/self/stat"); sub(/ .*/, "", me);
  while (1) {
    if (root > 0 && system("kill -0 " root " 2>/dev/null") != 0) exit;
    all = 0; idle = 0; cpus = 0;
    while ((getline l < "/proc/stat") > 0) {
      if (l ~ /^cpu /) { n = split(l, f, " "); for (i = 2; i <= n; i++) all += f[i]; idle = f[5] + f[6]; }
      else if (l ~ /^cpu[0-9]/) cpus++;
    }
    close("/proc/stat");
    memtotal = 0; memavail = 0;
    while ((getline l < "/proc/meminfo") > 0) {
      split(l, f, " ");
      if (f[1] == "MemTotal:") memtotal = f[2] * 1024;
      else if (f[1] == "MemAvailable:") memavail = f[2] * 1024;
    }
    close("/proc/meminfo");
    disktotal = 0; diskused = 0; cmd = "df -kP / 2>/dev/null";
    while ((cmd | getline l) > 0) { split(l, f, " "); if (f[2] ~ /^[0-9]+$/) { disktotal = f[2] * 1024; diskused = f[3] * 1024; } }
    close(cmd);
    split("", par); split("", tk); split("", rs);
    if (root > 0) {
      cmd = "cat /proc/[0-9]*/stat 2>/dev/null";
      while ((cmd | getline l) > 0) {
        pid = l; sub(/ .*/, "", pid); sub(/^.*\) /, "", l); split(l, f, " ");
        par[pid] = f[2]; tk[pid] = f[12] + f[13]; rs[pid] = f[22] * page;
      }
      close(cmd);
    }
    split("", under); under[root] = 1; more = 1;
    while (more) { more = 0; for (p in par) if (p != me && !(p in under) && (par[p] in under)) { under[p] = 1; more = 1; } }
    mem = 0; procs = 0; ticks = 0;
    for (p in under) if (p in par) { mem += rs[p]; procs++; if (p in last) ticks += tk[p] - last[p]; }
    if (seen) {
      span = all - lastall;
      wall = (cpus > 0 && span > 0) ? span / cpus / hz : 2;
      load = span > 0 ? (span - (idle - lastidle)) / span * cpus : 0;
      cpu = ticks / hz / wall * 100;
      if (cpu < 0) cpu = 0;
      r = sprintf("pid=%d,cpu=%.1f,mem=%.0f,procs=%d,host=%s,cpus=%d,load=%.2f,memused=%.0f,memtotal=%.0f,diskused=%.0f,disktotal=%.0f", root, cpu, mem, procs, host, cpus, load, memtotal - memavail, memtotal, diskused, disktotal);
      if (osc) printf "%s]666;vte.ext.insulr.usage=%s%s%s", esc, r, esc, bs;
      else printf "insulr-usage %s\n", r;
      if (fflush() != 0) exit;
    }
    split("", last); for (p in par) last[p] = tk[p];
    lastall = all; lastidle = idle; seen = 1;
    if (system("sleep 2") != 0) exit;
  }
}
"#;

/// How the script reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// To the terminal it runs in, about the processes under the shell
    /// whose id is its first argument, else its parent's.
    Terminal,
    /// As lines, about the machine alone.
    Lines,
}

/// The script, for `sh -c` or a file of its own. It has no `'`, so it can
/// go inside them, and does nothing where there's no awk or `/proc`.
pub fn script(report: Report) -> String {
    // Inside double quotes, for the shell to hand awk as it is.
    let awk: String = AWK
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .flat_map(|c| match c {
            '\\' | '"' | '$' | '`' => vec!['\\', c],
            c => vec![c],
        })
        .collect();
    let (root, osc) = match report {
        Report::Terminal => ("${1:-$PPID}", 1),
        Report::Lines => ("0", 0),
    };
    format!(
        "command -v awk >/dev/null 2>&1 && [ -r /proc/stat ] || exit 0; \
         host=$(hostname 2>/dev/null || cat /proc/sys/kernel/hostname 2>/dev/null); \
         LC_ALL=C exec awk -v root={root} -v osc={osc} -v \"host=${{host:-unknown}}\" \
         -v page=\"$(getconf PAGESIZE 2>/dev/null || echo 4096)\" -v hz=\"$(getconf CLK_TCK 2>/dev/null || echo 100)\" \
         \"{awk}\" 2>/dev/null"
    )
}

/// What a terminal's shell is given to type, to start reporting what it
/// runs: a short line that reads the script, then the script, a line of
/// its own that the terminal doesn't show, as `stty -echo` keeps it from
/// it. It runs in the background and out of the shell's jobs, where `$$`
/// is the shell. The line starts with a space, so shells set to leave such
/// lines out of their history do.
pub fn typed_in_shell() -> (String, String) {
    (" stty -echo; IFS= read -r s; stty echo; (sh -c \"$s\" insulr-usage $$ &)".to_string(), script(Report::Terminal))
}

/// What `sh -c` runs, before it `exec`s a shell in its place, to report
/// what that shell runs: in the background, `$$` being the shell once it
/// has. No `'` in it.
pub fn start_before_exec() -> String {
    format!("(set -- $$; {}) & ", script(Report::Terminal))
}

/// Whether `text` is `start_before_exec`'s, of this Insulr or of an earlier
/// one, whose script differed: what runs awk in the background, and nothing
/// after it.
pub fn is_start_before_exec(text: &str) -> bool {
    let script = text.strip_prefix("(set -- $$; command -v awk ").and_then(|t| t.strip_suffix(" 2>/dev/null) & "));
    script.is_some_and(|script| !script.contains(") & "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings() {
        let text = "pid=12,cpu=1.5,mem=2048,procs=3,host=devbox,cpus=4,load=0.25,memused=10,memtotal=20,\
                    diskused=30,disktotal=40";
        let reading = Reading::parse(text).unwrap();
        assert_eq!((reading.pid, reading.cpu, reading.mem, reading.processes), (12, 1.5, 2048, 3));
        assert_eq!((reading.host.as_str(), reading.cpus, reading.load), ("devbox", 4, 0.25));
        assert_eq!((reading.mem_used, reading.mem_total, reading.disk_used, reading.disk_total), (10, 20, 30, 40));
        assert_eq!(Reading::parse("cpu=1"), None);
        assert_eq!(Reading::parse("host=a,cpu=-1,mem=x").unwrap().cpu, 0.0);
        assert_eq!(Reading::parse("host=\u{202e}dev\u{200b}\x1bbox").unwrap().host, "devbox");
        assert_eq!(Reading::parse("host=\u{202e}"), None);
    }

    #[test]
    fn scripts_fit_in_quotes() {
        for report in [Report::Terminal, Report::Lines] {
            assert!(!script(report).contains('\''));
        }
    }

    /// The script, run here: a line about this machine.
    #[test]
    fn reports_this_machine() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", &script(Report::Lines)])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        std::io::BufRead::read_line(&mut out, &mut line).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        if line.is_empty() {
            // No awk here.
            return;
        }
        let reading = Reading::parse(line.strip_prefix(LINE).unwrap()).unwrap();
        assert!(reading.cpus > 0 && reading.mem_total > 0 && reading.disk_total > 0, "{line}");
    }

    /// A terminal's, about a shell's processes.
    #[test]
    fn reports_a_shell() {
        let shell = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let mut child = std::process::Command::new("sh")
            .args(["-c", &script(Report::Terminal), "insulr-usage", &shell.id().to_string()])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = child.stdout.take().unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 4096];
        while !seen.ends_with(b"\x1b\\") {
            let n = std::io::Read::read(&mut out, &mut buf).unwrap();
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
        }
        let _ = child.kill();
        let _ = child.wait();
        let mut shell = shell;
        let _ = shell.kill();
        let _ = shell.wait();
        if seen.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&seen);
        let value = text.strip_prefix(&format!("\x1b]666;{TERMPROP}=")).unwrap().strip_suffix("\x1b\\").unwrap();
        let reading = Reading::parse(value).unwrap();
        assert_eq!((reading.pid as u32, reading.processes), (shell.id(), 1), "{value}");
        assert!(reading.mem > 0);
    }
}
