//! `insulr agent guide`: prints the guide for AI agents (see
//! `insulr_core::guide`), or writes it as a skill where agents look for
//! them. It writes into other programs' directories in your home, so only
//! when asked, and it replaces only files it wrote itself.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use insulr_core::guide;

/// Where agents look for skills, under your home directory: Claude Code's,
/// and the one other agents share.
const SKILL_DIRS: [&str; 2] = [".claude/skills", ".agents/skills"];

pub fn run(install: bool, skill: bool, yes: bool) -> Result<()> {
    if skill {
        print!("{}", guide::skill());
        return Ok(());
    }
    if !install {
        print!("{}", guide::GUIDE);
        return Ok(());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).context("HOME isn't set")?;
    let files: Vec<PathBuf> = SKILL_DIRS.iter().map(|dir| home.join(dir).join(guide::NAME).join("SKILL.md")).collect();
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("this writes into other programs' directories; run it with --yes to say that's fine");
        }
        println!("This writes Insulr's guide for AI agents as a skill, to:");
        for file in &files {
            println!("  {}", file.display());
        }
        print!("Write it? [y/N] ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            println!("Nothing written.");
            return Ok(());
        }
    }
    for file in &files {
        match write_skill(file, &guide::skill())? {
            Written::New => println!("wrote {}", file.display()),
            Written::Replaced => println!("replaced {}", file.display()),
            Written::Same => println!("{} is up to date", file.display()),
            Written::NotOurs => {
                println!("left {} as it is: it wasn't written by insulr", file.display())
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Written {
    New,
    Replaced,
    Same,
    /// There's a file there without the marker, which someone else wrote
    /// or someone changed to keep.
    NotOurs,
}

/// Writes `skill` to `file`, unless a file without the marker is there.
fn write_skill(file: &Path, skill: &str) -> Result<Written> {
    let written = match std::fs::read_to_string(file) {
        Ok(there) if there == skill => return Ok(Written::Same),
        Ok(there) if there.contains(guide::MARKER_SAYS) => Written::Replaced,
        Ok(_) => return Ok(Written::NotOurs),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Written::New,
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    }
    std::fs::write(file, skill).with_context(|| format!("writing {}", file.display()))?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    /// insulr's commands the guide leaves out, and why: a noun and all its
    /// verbs, or one verb.
    const LEFT_OUT: [(&str, &str); 7] = [
        ("profile", "agents needn't change profiles, and create them only when asked"),
        ("env", "agents are told not to touch secrets, which are among a workspace's variables"),
        ("terminal log", "for people, as what it writes to a file can hold what a terminal shows of secrets"),
        ("terminal attach", "for people, and it takes over the terminal it runs in"),
        ("daemon install", "for installing Insulr"),
        ("script", "for installing on hosts"),
        ("open link", "for Insulr's xdg-open, when a link is clicked in a terminal"),
    ];

    /// Every noun is in the guide, and every kind of pane `insulr open`
    /// opens, but for what's left out, which isn't.
    #[test]
    fn the_guide_has_every_command() {
        let left_out = |name: &str| LEFT_OUT.iter().any(|(left, _)| *left == name);
        let command = crate::Cli::command();
        for noun in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
            let name = noun.get_name();
            if left_out(name) {
                assert!(!guide::GUIDE.contains(&format!("insulr {name} ")), "{name} is left out, but it's there");
                continue;
            }
            assert!(
                guide::GUIDE.contains(&format!("insulr {name}")),
                "the guide doesn't have insulr {name}: add it to the guide, or to LEFT_OUT with why"
            );
            for verb in noun.get_subcommands().map(|verb| format!("{name} {}", verb.get_name())) {
                if left_out(&verb) {
                    assert!(!guide::GUIDE.contains(&format!("insulr {verb}")), "{verb} is left out, but it's there");
                } else if name == "open" {
                    assert!(guide::GUIDE.contains(&format!("insulr {verb}")), "the guide doesn't have insulr {verb}");
                }
            }
        }
        for (left, _) in LEFT_OUT {
            let mut words = left.split(' ');
            let noun = command.find_subcommand(words.next().unwrap());
            let found = match words.next() {
                Some(verb) => noun.and_then(|noun| noun.find_subcommand(verb)),
                None => noun,
            };
            assert!(found.is_some(), "{left} is no longer a command");
        }
    }

    #[test]
    fn replaces_only_what_it_wrote() {
        let dir = std::env::temp_dir().join(format!("insulr-skill-test-{}", std::process::id()));
        let file = dir.join("insulr/SKILL.md");
        let skill = guide::skill();
        assert_eq!(write_skill(&file, &skill).unwrap(), Written::New);
        assert_eq!(write_skill(&file, &skill).unwrap(), Written::Same);
        assert_eq!(write_skill(&file, &format!("{skill}\nmore")).unwrap(), Written::Replaced);
        // someone took the marker out to keep their own
        std::fs::write(&file, "mine").unwrap();
        assert_eq!(write_skill(&file, &skill).unwrap(), Written::NotOurs);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
