//! The patterns a profile's preferences give built-in terminals, as Tilix
//! has them: custom links, which make matching text a link to a URL or a
//! command, and triggers, which act on each line of output that matches.
//! Both are PCRE2 regular expressions, as VTE's own are, and what they do
//! can use what matched as `$0` and its groups as `$1` to `$9`.

use std::path::Path;

use gtk::{gio, glib};

use crate::i18n::gettext;
use crate::settings::{CustomLink, Trigger};

/// How many lines a terminal's triggers look at each time it shows more,
/// the last ones, so a flood of output doesn't hold the window up.
pub const LINES_AT_ONCE: usize = 256;

/// `pattern` compiled, or what's wrong with it.
pub fn compile(pattern: &str) -> Result<glib::Regex, String> {
    match glib::Regex::new(pattern, glib::RegexCompileFlags::OPTIMIZE, glib::RegexMatchFlags::empty()) {
        Ok(Some(regex)) => Ok(regex),
        // Translators: Comes after "Invalid pattern:", in lower case if your
        // language has it so there. It is the pattern.
        Ok(None) => Err(gettext("it matches nothing")),
        Err(e) => Err(e.message().to_string()),
    }
}

/// What `regex` matched first in `text` and its groups, if it matched.
pub fn groups(regex: &glib::Regex, text: &str) -> Option<Vec<String>> {
    let text = glib::GString::from(text);
    let found = regex.match_(text.as_gstr(), glib::RegexMatchFlags::empty()).ok()?;
    if !found.matches() {
        return None;
    }
    Some((0..found.match_count()).map(|i| found.fetch(i).map(|g| g.to_string()).unwrap_or_default()).collect())
}

/// `template` with `$0` to `$9` as `groups` has them (a missing one is
/// empty), and `$$` as a dollar sign.
pub fn substitute(template: &str, groups: &[String]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('$') => {
                chars.next();
                out.push('$');
            }
            Some(d) if d.is_ascii_digit() => {
                chars.next();
                let i = d.to_digit(10).unwrap_or(0) as usize;
                out.push_str(groups.get(i).map_or("", String::as_str));
            }
            _ => out.push('$'),
        }
    }
    out
}

/// The custom links whose patterns compile, by their place in the list.
pub fn links(links: &[CustomLink]) -> Vec<(usize, glib::Regex)> {
    links
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.pattern.trim().is_empty() && !l.command.trim().is_empty())
        .filter_map(|(i, l)| Some((i, compile(&l.pattern).ok()?)))
        .collect()
}

/// The triggers whose patterns compile.
pub struct Triggers(Vec<(glib::Regex, Trigger)>);

impl Triggers {
    pub fn new(triggers: &[Trigger]) -> Triggers {
        Triggers(
            triggers
                .iter()
                .filter(|t| !t.pattern.trim().is_empty())
                .filter_map(|t| Some((compile(&t.pattern).ok()?, t.clone())))
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each trigger that matches `line`, with what it matched and its
    /// groups.
    pub fn matching(&self, line: &str) -> Vec<(Trigger, Vec<String>)> {
        self.0.iter().filter_map(|(regex, trigger)| Some((trigger.clone(), groups(regex, line)?))).collect()
    }
}

/// `template` as text to type: `\n` and `\r` in it are Enter, and what
/// `groups` has goes in without its control characters, so what matched
/// can't press Enter.
pub fn typed(template: &str, groups: &[String]) -> String {
    let groups: Vec<String> = groups.iter().map(|g| g.chars().filter(|c| !c.is_control()).collect()).collect();
    substitute(&template.replace("\\n", "\r").replace("\\r", "\r"), &groups)
}

/// Runs `command` with sh on this computer, in `dir` when it's there,
/// with `env` added to Insulr's environment. What matched and its groups
/// are sh's own `$0` to `$9`, so they reach the command as values and
/// nothing in them runs. Its output goes nowhere.
pub fn run(command: &str, groups: &[String], dir: Option<&str>, env: &[(String, String)]) -> Result<(), String> {
    let launcher = crate::launch::launcher(gio::SubprocessFlags::STDIN_INHERIT);
    if let Some(dir) = dir.filter(|d| Path::new(d).is_dir()) {
        launcher.set_cwd(dir);
    }
    for (key, value) in env {
        launcher.setenv(key, value, true);
    }
    let mut argv: Vec<&std::ffi::OsStr> = vec!["sh".as_ref(), "-c".as_ref(), command.as_ref()];
    match groups {
        [] => argv.push("sh".as_ref()),
        groups => argv.extend(groups.iter().take(10).map(std::ffi::OsStr::new)),
    }
    // Translators: Comes after a colon, in lower case if your language has it
    // so there.
    launcher.spawn(&argv).map(|_| ()).map_err(|e| gettext!("couldn't run {command}: {error}", command, error = e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_fill_in() {
        let groups = vec!["JIRA-12".to_string(), "12".to_string()];
        assert_eq!(substitute("https://jira/browse/$0?n=$1", &groups), "https://jira/browse/JIRA-12?n=12");
        assert_eq!(substitute("cost $$5, $9 none, $x", &groups), "cost $5,  none, $x");
        assert_eq!(substitute("ends with $", &groups), "ends with $");
    }

    #[test]
    fn patterns_match_as_pcre_reads_them() {
        let regex = compile(r"(?i)error: (\w+)").unwrap();
        assert_eq!(groups(&regex, "make: ERROR: linker failed").unwrap(), ["ERROR: linker", "linker"]);
        assert!(groups(&regex, "all good").is_none());
        assert!(compile("(unclosed").is_err());
        let triggers = Triggers::new(&[
            Trigger {
                pattern: r"Listening on :(\d+)".into(),
                action: crate::settings::TriggerAction::Notify,
                parameter: "up on $1".into(),
            },
            Trigger { pattern: "(broken".into(), ..Trigger::default() },
        ]);
        let found = triggers.matching("server: Listening on :5173");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, ["Listening on :5173", "5173"]);
    }

    #[test]
    fn what_matched_is_typed_as_it_is() {
        let groups = vec![r"say \n then".to_string(), "a\rb".into()];
        assert_eq!(typed(r"$0\n", &groups), "say \\n then\r");
        assert_eq!(typed("$1", &groups), "ab");
    }

    #[test]
    fn what_matched_never_runs_as_a_command() {
        let dir = std::env::temp_dir().join(format!("insulr-triggers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ran = dir.join("ran");
        let said = dir.join("said");
        let groups = vec![format!("x $(touch {}) `touch {}`", ran.display(), ran.display()), "two words".into()];
        let command = format!("printf '%s|%s' \"$0\" \"$1\" > {}", said.display());
        run(&command, &groups, None, &[]).unwrap();
        let started = std::time::Instant::now();
        while !said.exists() && started.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        let text = std::fs::read_to_string(&said).unwrap();
        assert_eq!(text, format!("{}|two words", groups[0]));
        assert!(!ran.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
