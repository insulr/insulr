//! `insulr generate DIR`, which `make` runs: insulr's manual pages in
//! `DIR/man`, one for each command, and its completions for bash, zsh and
//! fish in `DIR/completions`. The completions ask `insulr` what to complete
//! as they're used (see `complete`), so they offer the panes, workspaces
//! and layouts there are, and keep up with the commands of the `insulr`
//! on PATH.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use clap::CommandFactory;
use clap_complete::env::{Bash, EnvCompleter, Fish, Zsh};

pub fn write(dir: &Path) -> Result<()> {
    let man = dir.join("man");
    fs::create_dir_all(&man).with_context(|| format!("making {}", man.display()))?;
    let mut command = crate::Cli::command().disable_help_subcommand(true);
    command.build();
    pages(&command, &man, &today())?;
    // The page for insulr itself ends with what no command's page says.
    let top = man.join("insulr.1");
    let page = fs::read_to_string(&top).with_context(|| format!("reading {}", top.display()))?;
    fs::write(&top, page + TOP_PAGE_END).with_context(|| format!("writing {}", top.display()))?;
    let completions = dir.join("completions");
    fs::create_dir_all(&completions).with_context(|| format!("making {}", completions.display()))?;
    let shells: [(&dyn EnvCompleter, &str, &str); 3] = [
        (&Bash, "insulr.bash", ""),
        // Autoloaded, the file is the body of _insulr, which completes too
        // the first time it's run.
        (
            &Zsh,
            "_insulr",
            "\nif [ \"$funcstack[1]\" = \"_insulr\" ]; then\n    _clap_dynamic_completer_insulr \"$@\"\nfi\n",
        ),
        (&Fish, "insulr.fish", ""),
    ];
    for (shell, file, after) in shells {
        let mut script = Vec::new();
        shell.write_registration(crate::complete::VAR, "insulr", "insulr", "insulr", &mut script)?;
        script.extend_from_slice(after.as_bytes());
        let path = completions.join(file);
        fs::write(&path, script).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

/// What the page for insulr itself ends with, in roff.
const TOP_PAGE_END: &str = r#".SH ENVIRONMENT
.TP
.B INSULR_PANE
The number of the pane a program runs in, which tells
.B insulr
where it was run.
.TP
.B INSULR_TERMINAL
The id of the terminal insulrd keeps that a program runs in.
.TP
.B INSULR_TERMINAL_TOKEN
What insulrd knows that terminal by, and so which workspace's terminals a
command reads and types in.
.TP
.B INSULR_WORKSPACE
The workspace a program runs in.
.TP
.B INSULR_APP_ID
Which Insulr to ask, so a debug build's terminals reach the debug build.
.TP
.B INSULR_HOST
The host whose insulrd a command asks, as
.B \-\-host
names it (see
.BR insulr\-host (1)).
.TP
.B INSULR_SOCKET
The socket of the insulrd to ask, in place of this machine's.
.SH EXIT STATUS
0 when the command did what it was asked, 1 when it failed, with
.B insulr:
and the reason on standard error, 2 for a mistake in how it was run, and
124 when Insulr has stopped answering.
.BR read ,
.BR send ,
.BR wait ,
and
.B attach
have more, which their pages list.
.SH FILES
.TP
.I ~/.config/insulr/
Settings, profiles, workspaces, and layouts.
.TP
.I ~/.local/state/insulr/machines/HOST/windows.dev.insulr.Insulr.json
Insulr's windows, which insulrd keeps: where each shows the terminals
insulrd keeps, for this machine, named by its host name.
.SH SEE ALSO
.BR insulrd (1)
.PP
The documentation, with every command in full:
.nf
.UR https://github.com/insulr/insulr/blob/main/docs/reference/insulr.md
.UE
.fi
.SH BUGS
Report them at
.UR https://github.com/insulr/insulr/issues
.UE .
"#;

/// The pages of `command` and each command under it.
fn pages(command: &clap::Command, dir: &Path, date: &str) -> Result<()> {
    for under in command.get_subcommands().filter(|c| !c.is_hide_set()) {
        pages(under, dir, date)?;
    }
    let page = clap_mangen::Man::new(command.clone())
        .date(date)
        .source(format!("Insulr {}", env!("CARGO_PKG_VERSION")))
        .manual("Insulr Manual");
    page.generate_to(dir).with_context(|| format!("writing {}", page.get_filename()))?;
    Ok(())
}

/// The date the pages carry: `SOURCE_DATE_EPOCH`'s, so that a build
/// gives the same pages each time, or else today's.
fn today() -> String {
    let seconds = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s| s.parse::<i64>().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
    });
    date(seconds)
}

/// The day `seconds` after 1970 began is in, as Howard Hinnant's
/// `civil_from_days` finds it.
fn date(seconds: i64) -> String {
    let z = seconds.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_from_the_epoch() {
        for (seconds, date) in [(0, "1970-01-01"), (951_782_400, "2000-02-29"), (1_763_769_600, "2025-11-22")] {
            assert_eq!(super::date(seconds), date);
        }
    }
}
