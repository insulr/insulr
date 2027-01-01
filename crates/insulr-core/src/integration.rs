//! Shell integration for the shells the built-in terminal starts, so that
//! they tell VTE when a command starts and ends, with its exit status, and
//! where the shell is, without a login shell and without a line in your
//! startup files. bash and zsh load the distribution's own `vte.sh` once
//! their startup files have run, unless those loaded it, and then a tweak of
//! Insulr's that has it send each command's real exit status: the
//! `__vte_precmd` of every vte.sh from 0.80 to 0.84 sends that of its own
//! `local`, 0. The tweak applies only to a `__vte_precmd` of that shape, so
//! a vte.sh that fixes it, or does it otherwise, is left as it is. fish,
//! which vte.sh doesn't support, gets a script of Insulr's that says the
//! same. zsh and fish also send each command line from a preexec hook, with
//! the mark where its output starts, which a prompt made afresh at each
//! prompt can't lose as it does vte.sh's marks in PS1.
//!
//! The shell is started through `start`, a script that sets what has the
//! shell read Insulr's script first: `ENV`, with bash in POSIX mode, which
//! reads only that file, `ZDOTDIR` for zsh and `XDG_DATA_DIRS` for fish.
//! Each script puts those back as they were before anything of yours runs,
//! and reads the startup files the shell would have read itself, in its
//! own order. Other shells start as they are.
//!
//! The scripts are written to `$XDG_RUNTIME_DIR/insulr/shell/<hash>`, the
//! hash of their text, by whatever starts a shell with them: `insulr
//! workspace shell` and the app. Nothing here is copied from vte.sh, which is
//! GPL-3.0-or-later; it's sourced where it's installed.

use std::path::{Path, PathBuf};

use crate::{paths, whole};

/// Where distributions install vte.sh. A package for one that has no such
/// directory, as NixOS, is built with `INSULR_PROFILE_D` naming its VTE's.
const PROFILE_D: &str = match option_env!("INSULR_PROFILE_D") {
    Some(dir) => dir,
    None => "/etc/profile.d",
};
/// Its names there, looked for in this order: Arch, Fedora and openSUSE
/// call it `vte.sh`, Debian and Ubuntu `vte-2.91.sh`. After them any other
/// `vte*.sh` is taken, the first by name, for a name a later version of VTE
/// might have.
const VTE_SH: [&str; 2] = ["vte.sh", "vte-2.91.sh"];

/// The vte.sh installed, if there is one.
pub fn vte_sh() -> Option<PathBuf> {
    vte_sh_in(Path::new(PROFILE_D))
}

/// The vte.sh in `dir`, looked for as the scripts look for it.
fn vte_sh_in(dir: &Path) -> Option<PathBuf> {
    let mut others: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("vte") && n.ends_with(".sh"))
        })
        .collect();
    others.sort();
    VTE_SH.iter().map(|name| dir.join(name)).chain(others).find(|path| path.is_file())
}

/// Starts the shell given, with `-l` after it for a login shell.
const START: &str = r#"#!/bin/sh
# Written by Insulr: runs the shell it's given, a login shell with -l after
# it, so that it loads VTE's shell integration once its own startup files
# have run. bash reads Insulr's script through ENV in POSIX mode, zsh through
# ZDOTDIR, and fish through XDG_DATA_DIRS, and each script puts those back as
# they were before any startup file of yours runs. Other shells start as
# they are.
shell=$1
shift
case ${shell##*/} in
bash)
	# A bash the environment puts in POSIX mode from the start stays so. An
	# sh that's bash sets the variable itself, without exporting it.
	case $(export -p) in
	*" POSIXLY_CORRECT="*) ;;
	*)
		if [ -n "${ENV+x}" ]; then export INSULR_SAVED_ENV="$ENV"; fi
		export ENV=@BASE@/bash/insulr.bash
		if [ "$1" = -l ]; then exec "$shell" --login --posix; fi
		exec "$shell" --posix
		;;
	esac
	;;
zsh)
	if [ -n "${ZDOTDIR+x}" ]; then export INSULR_SAVED_ZDOTDIR="$ZDOTDIR"; fi
	export ZDOTDIR=@BASE@/zsh
	;;
fish)
	if [ -n "${XDG_DATA_DIRS+x}" ]; then export INSULR_SAVED_XDG_DATA_DIRS="$XDG_DATA_DIRS"; fi
	export XDG_DATA_DIRS=@BASE@:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}
	;;
esac
exec "$shell" "$@"
"#;

/// What bash reads through ENV.
const BASH: &str = r#"# Written by Insulr. bash, started in POSIX mode so that it reads only this,
# is put back as it is without Insulr: ENV as it was, POSIX mode off with
# what that mode changed as it started, and the startup files bash reads
# itself, in its order. Then VTE's vte.sh loads, unless they loaded it, and
# sends each command's real exit status.
if [ -n "${INSULR_SAVED_ENV+x}" ]; then
	export ENV="$INSULR_SAVED_ENV"
	unset INSULR_SAVED_ENV
else
	unset ENV
fi
set +o posix
shopt -u inherit_errexit
# POSIX mode's defaults for these, unless the environment gave them.
[[ ${HISTFILE@a} == *x* ]] || HISTFILE=$HOME/.bash_history
[[ ${MAILCHECK@a} == *x* ]] || MAILCHECK=60

if shopt -q login_shell; then
	if [ -r /etc/profile ]; then . /etc/profile; fi
	for __insulr_file in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
		if [ -r "$__insulr_file" ]; then
			. "$__insulr_file"
			break
		fi
	done
else
	# The system's bashrc, if this bash was built to read one: its path is
	# in the binary.
	for __insulr_file in /etc/bash.bashrc /etc/bash/bashrc /etc/bashrc; do
		if [ -r "$__insulr_file" ] && grep -qsF "$__insulr_file" "$BASH"; then
			. "$__insulr_file"
			break
		fi
	done
	if [ -r "$HOME/.bashrc" ]; then . "$HOME/.bashrc"; fi
fi
unset __insulr_file

if [[ $- == *i* && -n ${VTE_VERSION-} ]]; then
	if ! declare -F __vte_precmd >/dev/null && ! declare -F __vte_osc7 >/dev/null; then
		__insulr_globs=$(shopt -p nullglob failglob)
		shopt -s nullglob
		shopt -u failglob
		__insulr_files=(@VTE_SH@)
		eval "$__insulr_globs"
		for __insulr_file in "${__insulr_files[@]}"; do
			if [ -r "$__insulr_file" ]; then
				. "$__insulr_file"
				break
			fi
		done
		unset __insulr_file __insulr_files __insulr_globs
	fi
	# vte.sh's __vte_precmd sends the status of its own `local`, which is 0.
	# While it's still that function, the status is taken first at each
	# prompt, and sent in its place.
	if ! declare -F __insulr_status >/dev/null &&
		declare -F __vte_termprop_set __vte_termprop_signal >/dev/null &&
		[[ $(declare -f __vte_precmd) == @BUG@ && ${PROMPT_COMMAND@a} == *a* ]]; then
		__insulr_status() {
			__insulr_last=$?
			return "$__insulr_last"
		}
		__vte_precmd() {
			__vte_termprop_set vte.shell.postexec "${__insulr_last:-0}"
			__vte_termprop_signal vte.shell.precmd
			return "${__insulr_last:-0}"
		}
		PROMPT_COMMAND=(__insulr_status "${PROMPT_COMMAND[@]}")
	fi
fi
"#;

/// What zsh reads first, from the ZDOTDIR it starts with.
const ZSHENV: &str = r#"# Written by Insulr. zsh, started with ZDOTDIR here, reads this first. It
# puts ZDOTDIR back as it was, so the rest of the startup files come from
# where they would have, and reads your .zshenv. At the first prompt, after
# them all, VTE's vte.sh loads, unless they loaded it, and sends each
# command's real exit status, and each command line.
if [[ -n ${INSULR_SAVED_ZDOTDIR+x} ]]; then
	ZDOTDIR=$INSULR_SAVED_ZDOTDIR
	unset INSULR_SAVED_ZDOTDIR
else
	unset ZDOTDIR
fi

if [[ -o interactive && -n ${VTE_VERSION-} ]]; then
	__insulr_start() {
		local -i last=$?
		local file loaded=0
		precmd_functions=(${precmd_functions:#__insulr_start})
		unfunction __insulr_start
		if (( ! $+functions[__vte_precmd] && ! $+functions[__vte_osc7] )); then
			for file in @VTE_SH@(N); do
				if [[ -r $file ]]; then
					source $file
					loaded=1
					break
				fi
			done
		fi
		# vte.sh's __vte_precmd sends the status of its own `local`, which
		# is 0. While it's still that function, the status is taken first at
		# each prompt, and sent in its place.
		if (( ! $+functions[__insulr_status] && $+functions[__vte_termprop_set] &&
			$+functions[__vte_termprop_signal] )) && [[ $functions[__vte_precmd] == @BUG@ ]]; then
			__insulr_status() {
				__insulr_last=$?
			}
			__vte_precmd() {
				__vte_termprop_set vte.shell.postexec ${__insulr_last:-0}
				__vte_termprop_signal vte.shell.precmd
			}
			precmd_functions=(__insulr_status $precmd_functions)
		fi
		# vte.sh says a command starts only in bash, through PS0. While no
		# preexec hook says it, one of Insulr's does.
		if (( $+functions[__vte_termprop_signal] && ! $+functions[__insulr_preexec] )); then
			local hook said=0
			for hook in $preexec_functions; do
				if [[ $functions[$hook] == *vte.shell.preexec* ]]; then said=1; fi
			done
			if (( ! said )); then
				__insulr_preexec() {
					__vte_termprop_signal vte.shell.preexec
				}
				preexec_functions+=(__insulr_preexec)
			fi
		fi
		# vte.sh marks where the prompt ends in PS1, and a prompt made
		# afresh at each prompt, as powerlevel10k's is, loses that. Each
		# command line is sent from a hook too, with the mark where its
		# output starts (OSC 133;C), URL-encoded.
		if (( $+functions[__vte_termprop_signal] && ! $+functions[__insulr_cmdline] )); then
			__insulr_cmdline() {
				emulate -L zsh -o extended_glob -o no_multibyte
				local MATCH MBEGIN MEND
				builtin printf '\e]133;C;cmdline_url=%s\e\\' "${1//(#m)[^a-zA-Z0-9\/:_.~-]/%${(l:2::0:)$(([##16]#MATCH))}}"
			}
			preexec_functions+=(__insulr_cmdline)
		fi
		# Hooks added now first run at the next prompt: this one's are run
		# here.
		if (( loaded )); then
			__insulr_last=$last
			if (( $+functions[__vte_osc7] )); then __vte_osc7; fi
			if (( $+functions[__vte_precmd] )); then __vte_precmd; fi
		fi
	}
	precmd_functions+=(__insulr_start)
fi

if [[ -r ${ZDOTDIR:-$HOME}/.zshenv ]]; then
	source ${ZDOTDIR:-$HOME}/.zshenv
fi
"#;

/// What fish reads from the vendor_conf.d on XDG_DATA_DIRS it starts with.
const FISH: &str = r#"# Written by Insulr. fish, started with this file's data directory first on
# XDG_DATA_DIRS, reads this before your config. It puts XDG_DATA_DIRS back as
# it was, and in VTE says what vte.sh says for bash and zsh: when a command
# starts and ends, with its exit status, and where the shell is. It also sends
# each command line, with the mark where its output starts.
if set -q INSULR_SAVED_XDG_DATA_DIRS
    set -gx XDG_DATA_DIRS $INSULR_SAVED_XDG_DATA_DIRS
    set -eg INSULR_SAVED_XDG_DATA_DIRS
else
    set -eg XDG_DATA_DIRS
end

if status is-interactive; and set -q VTE_VERSION; and not functions -q __insulr_prompt
    function __insulr_preexec --on-event fish_preexec
        printf '\e]133;C;cmdline_url=%s\e\\' (string escape --style=url -- "$argv")
        printf '\e]666;vte.shell.preexec!\e\\'
    end
    function __insulr_postexec --on-event fish_postexec
        set -g __insulr_last $status
    end
    function __insulr_prompt --on-event fish_prompt
        if set -q __insulr_last
            printf '\e]666;vte.shell.postexec=%s\e\\' $__insulr_last
            set -eg __insulr_last
        end
        printf '\e]7;file://%s%s\e\\' $hostname (string escape --style=url -- $PWD)
        printf '\e]666;vte.shell.precmd!\e\\'
    end
end
"#;

/// Each script's place under the directory, its text and whether it runs.
const SCRIPTS: [(&str, &str, bool); 4] = [
    ("start", START, true),
    ("bash/insulr.bash", BASH, false),
    ("zsh/.zshenv", ZSHENV, false),
    ("fish/vendor_conf.d/insulr.fish", FISH, false),
];

/// `s` as one word for sh.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The shape of the `__vte_precmd` that sends 0, as a shell pattern for its
/// body: what its `local` gives `$?`, set as the status.
const BUG: &str = r#"*'local errsv="$?"'*'__vte_termprop_set "vte.shell.postexec" "$?"'*"#;

/// The scripts' text for the directory `base`.
fn scripts(base: &Path) -> Vec<(&'static str, String, bool)> {
    let base = quoted(&base.to_string_lossy());
    let vte_sh: Vec<String> = VTE_SH.iter().chain(&["vte*.sh"]).map(|name| format!("{PROFILE_D}/{name}")).collect();
    let vte_sh = vte_sh.join(" ");
    let fill = |text: &str| text.replace("@BASE@", &base).replace("@VTE_SH@", &vte_sh).replace("@BUG@", BUG);
    SCRIPTS.iter().map(|(name, text, runs)| (*name, fill(text), *runs)).collect()
}

/// The directory for this version of the scripts, under `root`: named by
/// a hash of their text, so builds with other scripts don't share it.
fn base_in(root: &Path) -> PathBuf {
    // FNV-1a.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let texts = SCRIPTS.iter().map(|(_, text, _)| *text).chain([BUG, PROFILE_D]).chain(VTE_SH);
    for text in texts {
        for byte in text.bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    root.join("shell").join(format!("{:08x}", hash as u32))
}

/// Writes the scripts under `root`, each unless it's there as it should be,
/// and gives the `start` script's path.
fn write_in(root: &Path) -> std::io::Result<PathBuf> {
    let base = base_in(root);
    for (name, text, runs) in scripts(&base) {
        let path = base.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Whole, as another shell may be reading it, or starting with it.
        whole::replace(&path, Some(if runs { 0o755 } else { 0o644 }), text.as_bytes())?;
    }
    Ok(base.join("start"))
}

/// Writes the scripts under `root`, as they'd be written under Insulr's
/// runtime directory, and gives the `start` script's path: for
/// `insulr generate --shell-integration`, which `scripts/check-vte-sh.sh`
/// runs to try them with each distribution's vte.sh.
pub fn write_to(root: &Path) -> std::io::Result<PathBuf> {
    write_in(root)
}

/// The `start` script, once the scripts are written; `None` when they can't
/// be. Insulr's runtime directory is made by insulrd, so without it there's
/// no integration, nor in one that isn't yours alone, where someone else
/// could change them.
pub fn start_script() -> Option<PathBuf> {
    paths::check_runtime_dir().ok()?;
    let root = paths::runtime_dir();
    root.is_dir().then(|| write_in(&root).ok()).flatten()
}

/// The words that start `shell`, as a terminal pane does: with `-l` after it
/// when `login`, and through `start` with the integration when `integrate`
/// and the scripts could be written.
pub fn start_words(shell: &str, login: bool, integrate: bool) -> Vec<String> {
    let start = integrate.then(start_script).flatten();
    let mut words: Vec<String> = start.map(|path| path.to_string_lossy().into_owned()).into_iter().collect();
    words.push(shell.into());
    if login {
        words.push("-l".into());
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::child::tests::write_script;

    use std::process::Command;

    /// A scratch directory for one test.
    fn scratch(name: &str) -> PathBuf {
        // Tests run at once: each its own, whatever it's called.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("insulr-integration-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The `start` script, written under `root` and then again by another
    /// process, for a test to run.
    fn start_in(root: &Path) -> PathBuf {
        let start = write_in(root).unwrap();
        write_script(&start, &std::fs::read_to_string(&start).unwrap());
        start
    }

    /// What `start` runs for `shell` with `args`, as a fake shell of that
    /// name prints it: its arguments, then the variables it was given.
    fn started(root: &Path, name: &str, args: &[&str], env: &[(&str, &str)]) -> String {
        let start = start_in(root);
        let fake = root.join("fake").join(name);
        std::fs::create_dir_all(fake.parent().unwrap()).unwrap();
        write_script(
            &fake,
            "#!/bin/sh\necho \"$*\"\nenv | grep -E '^(ENV|ZDOTDIR|XDG_DATA_DIRS|INSULR_SAVED_[A-Z_]+)=' | sort\n",
        );
        let mut command = Command::new(&start);
        command.arg(&fake).args(args).env_clear().env("PATH", std::env::var_os("PATH").unwrap());
        command.envs(env.iter().copied());
        String::from_utf8(command.output().unwrap().stdout).unwrap()
    }

    #[test]
    fn each_shell_is_started_to_read_insulrs_script_first() {
        let root = scratch("start");
        let base = base_in(&root);
        let base = base.display();
        assert_eq!(started(&root, "bash", &["-l"], &[]), format!("--login --posix\nENV={base}/bash/insulr.bash\n"));
        assert_eq!(
            started(&root, "bash", &[], &[("ENV", "/home/a/.shinit")]),
            format!("--posix\nENV={base}/bash/insulr.bash\nINSULR_SAVED_ENV=/home/a/.shinit\n")
        );
        // in POSIX mode by choice: left alone
        assert_eq!(started(&root, "bash", &["-l"], &[("POSIXLY_CORRECT", "1")]), "-l\n");
        assert_eq!(started(&root, "zsh", &["-l"], &[]), format!("-l\nZDOTDIR={base}/zsh\n"));
        assert_eq!(
            started(&root, "zsh", &[], &[("ZDOTDIR", "/home/a/.config/zsh")]),
            format!("\nINSULR_SAVED_ZDOTDIR=/home/a/.config/zsh\nZDOTDIR={base}/zsh\n")
        );
        assert_eq!(started(&root, "fish", &[], &[]), format!("\nXDG_DATA_DIRS={base}:/usr/local/share:/usr/share\n"));
        assert_eq!(
            started(&root, "fish", &["-l"], &[("XDG_DATA_DIRS", "/a:/b")]),
            format!("-l\nINSULR_SAVED_XDG_DATA_DIRS=/a:/b\nXDG_DATA_DIRS={base}:/a:/b\n")
        );
        assert_eq!(started(&root, "nu", &["-l"], &[]), "-l\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn vte_sh_is_found_by_its_names_then_any_like_them() {
        let dir = scratch("profile.d");
        std::fs::write(dir.join("vte.csh"), "").unwrap();
        std::fs::write(dir.join("other.sh"), "").unwrap();
        assert_eq!(vte_sh_in(&dir), None);
        std::fs::write(dir.join("vte-4.sh"), "").unwrap();
        std::fs::write(dir.join("vte-3.sh"), "").unwrap();
        assert_eq!(vte_sh_in(&dir), Some(dir.join("vte-3.sh")));
        std::fs::write(dir.join("vte-2.91.sh"), "").unwrap();
        assert_eq!(vte_sh_in(&dir), Some(dir.join("vte-2.91.sh")));
        std::fs::write(dir.join("vte.sh"), "").unwrap();
        assert_eq!(vte_sh_in(&dir), Some(dir.join("vte.sh")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_scripts_can_be_written_by_several_at_once() {
        for n in 0..50 {
            let root = std::env::temp_dir().join(format!("insulr-shell-at-once-{}-{n}", std::process::id()));
            std::thread::scope(|scope| {
                let writing: Vec<_> = (0..8).map(|_| scope.spawn(|| write_in(&root))).collect();
                for written in writing {
                    written.join().unwrap().unwrap();
                }
            });
            for (name, text, _) in scripts(&base_in(&root)) {
                assert_eq!(std::fs::read_to_string(base_in(&root).join(name)).unwrap(), text);
            }
            std::fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn the_scripts_are_written_once_and_found_again() {
        let root = scratch("write");
        let start = write_in(&root).unwrap();
        assert_eq!(start, base_in(&root).join("start"));
        let before = std::fs::metadata(&start).unwrap().modified().unwrap();
        assert_eq!(write_in(&root).unwrap(), start);
        assert_eq!(std::fs::metadata(&start).unwrap().modified().unwrap(), before);
        let bash = std::fs::read_to_string(base_in(&root).join("bash/insulr.bash")).unwrap();
        let files = format!("__insulr_files=({PROFILE_D}/vte.sh {PROFILE_D}/vte-2.91.sh {PROFILE_D}/vte*.sh)");
        assert!(bash.contains(&files));
        for placeholder in ["@BASE@", "@VTE_SH@", "@BUG@"] {
            assert!(!bash.contains(placeholder), "{placeholder} is filled in");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What `argv` writes to a terminal of its own, with only `env` in its
    /// environment, as `lines` are typed into it a moment apart.
    fn in_pty(argv: &[String], env: &[(String, String)], lines: &[&str]) -> String {
        use std::io::{Read, Write};
        use std::os::unix::fs::OpenOptionsExt;

        use crate::child::Starts;
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        use rustix::termios::{Winsize, tcsetwinsize};
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let slave = ptsname(&master, Vec::new()).unwrap().into_string().unwrap();
        let slave = std::fs::File::options().read(true).write(true).custom_flags(libc::O_NOCTTY).open(slave).unwrap();
        tcsetwinsize(&master, Winsize { ws_row: 24, ws_col: 200, ws_xpixel: 0, ws_ypixel: 0 }).unwrap();
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]).env_clear().envs(env.iter().map(|(k, v)| (k, v)));
        command.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave);
        command.own_terminal();
        let mut child = command.spawn().unwrap();
        drop(command);
        let mut reader = std::fs::File::from(master.try_clone().unwrap());
        let mut answers = std::fs::File::from(master.try_clone().unwrap());
        let read = std::thread::spawn(move || {
            let mut out: Vec<u8> = Vec::new();
            let mut buffer = [0; 4096];
            // The terminal's other end closing ends the read with EIO.
            while let Ok(n @ 1..) = reader.read(&mut buffer) {
                // fish waits for an answer to what it asks of the terminal.
                let from = out.len().saturating_sub(8);
                out.extend_from_slice(&buffer[..n]);
                let new = &out[from..];
                if new.windows(4).any(|w| w == b"\x1b[0c") || new.windows(3).any(|w| w == b"\x1b[c") {
                    let _ = answers.write_all(b"\x1b[?62;22c");
                }
                if new.windows(4).any(|w| w == b"\x1b[6n") {
                    let _ = answers.write_all(b"\x1b[1;1R");
                }
            }
            out
        });
        let mut writer = std::fs::File::from(master);
        std::thread::sleep(std::time::Duration::from_millis(1500));
        for line in lines {
            writer.write_all(format!("{line}\r").as_bytes()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        writer.write_all(b"exit\r").unwrap();
        let started = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() && started.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        drop(writer);
        String::from_utf8_lossy(&read.join().unwrap()).into_owned()
    }

    /// The path of `program` when it's installed.
    fn installed(program: &str) -> Option<String> {
        let dirs = std::env::var_os("PATH")?;
        let path = std::env::split_paths(&dirs).map(|dir| dir.join(program)).find(|path| path.is_file())?;
        path.into_os_string().into_string().ok()
    }

    /// What `shell` says to VTE when `false` runs, then `cd /tmp`, then
    /// `check`, started through `start` in a home whose startup files are
    /// `files`, as a login shell when `login`.
    fn told(shell: &str, login: bool, files: &[(&str, &str)], check: &str) -> Option<String> {
        let path = installed(shell)?;
        let root = scratch(&format!("{shell}-{login}-{}", files.len()));
        let home = root.join("home");
        for (name, text) in files {
            let file = home.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        std::fs::create_dir_all(&home).unwrap();
        let start = start_in(&root);
        let mut argv = vec![start.to_string_lossy().into_owned(), path];
        if login {
            argv.push("-l".into());
        }
        let env = [
            ("HOME", home.to_string_lossy().into_owned()),
            ("TERM", "xterm-256color".into()),
            ("VTE_VERSION", "8401".into()),
            ("PATH", std::env::var("PATH").unwrap()),
        ];
        let env: Vec<(String, String)> = env.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let out = in_pty(&argv, &env, &["false", "cd /tmp", check]);
        let _ = std::fs::remove_dir_all(&root);
        Some(out)
    }

    /// A .zshenv that keeps zsh from reading the system's other startup
    /// files.
    const NO_SYSTEM_RCS: &str = "unsetopt global_rcs\n";
    const POSTEXEC_1: &str = "\x1b]666;vte.shell.postexec=1\x1b\\";
    const PRECMD: &str = "\x1b]666;vte.shell.precmd!\x1b\\";
    const PREEXEC: &str = "\x1b]666;vte.shell.preexec!\x1b\\";
    /// `cd /tmp`'s command line, as it's sent with the mark where its
    /// output starts.
    const CD_LINE: &str = "\x1b]133;C;cmdline_url=cd%20/tmp\x1b\\";

    /// Whether the system's own files load vte.sh twice in a login bash, as
    /// Ubuntu 26.04's do: from bash.bashrc, and once systemd's script has
    /// made PROMPT_COMMAND an array, from profile.d.
    fn login_loads_vte_twice() -> bool {
        Path::new("/etc/profile.d/80-systemd-osc-context.sh").exists()
            && std::fs::read_to_string("/etc/bash.bashrc").is_ok_and(|text| text.contains("/etc/profile.d/vte"))
    }

    /// Checks what a shell said: `false`'s status once, each prompt's
    /// signal, the directory, and what `check` printed.
    fn says_it_right(out: &str, shell: &str, checked: &str) {
        says_it_times(1, out, shell, checked);
    }

    /// As above, with `false`'s status said so many times.
    fn says_it_times(times: usize, out: &str, shell: &str, checked: &str) {
        assert_eq!(out.matches(POSTEXEC_1).count(), times, "{shell}: how often false says 1: {out:?}");
        // a prompt after each of the four commands, and the first one
        assert!(out.matches(PRECMD).count() >= 4, "{shell}: {out:?}");
        assert!(out.contains("\x1b]7;file://") && out.contains("/tmp\x1b\\"), "{shell}: {out:?}");
        assert!(out.contains(checked), "{shell}: {checked} in {out:?}");
    }

    #[test]
    fn shells_say_when_commands_end_and_where_they_are() {
        if vte_sh().is_none() {
            eprintln!("no vte.sh here: bash and zsh get no integration");
        }
        let bash_check = r#"echo "env=${ENV-none} saved=${INSULR_SAVED_ENV-none} path=$PATH""#;
        let rc = [(".bashrc", "PATH=$HOME/bin:$PATH\n"), (".profile", "PATH=$HOME/login:$PATH\n")];
        for login in [false, true] {
            let Some(out) = told("bash", login, &rc, bash_check) else { continue };
            if vte_sh().is_some() {
                let dir = if login { "login" } else { "bin" };
                let times = if login && login_loads_vte_twice() { 2 } else { 1 };
                says_it_times(times, &out, "bash", "env=none saved=none path=/");
                assert!(out.contains(&format!("/home/{dir}:")), "bash: {out:?}");
                assert!(out.contains("\x1b]666;vte.shell.preexec!\x1b\\"), "bash: {out:?}");
            }
        }
        // a bashrc that loads vte.sh itself: nothing twice
        if let Some(vte) = vte_sh().as_deref().map(Path::display) {
            let rc = [(".bashrc", format!(". {vte}\n"))];
            let rc: Vec<(&str, &str)> = rc.iter().map(|(n, t)| (*n, t.as_str())).collect();
            if let Some(out) = told("bash", false, &rc, "true") {
                says_it_right(&out, "bash", "true");
            }
        }

        let zsh_check = r#"echo "zdotdir=${ZDOTDIR-none} saved=${INSULR_SAVED_ZDOTDIR-none} path=$PATH""#;
        let rc = [(".zshenv", "PATH=$HOME/env:$PATH\n")];
        for login in [false, true] {
            let Some(out) = told("zsh", login, &rc, zsh_check) else { continue };
            if vte_sh().is_some() {
                says_it_right(&out, "zsh", "zdotdir=none saved=none path=/");
                assert!(out.contains("/home/env:"), "zsh: {out:?}");
                assert_eq!(
                    out.matches(PREEXEC).count(),
                    4,
                    "zsh: one for each of false, cd, the check and exit: {out:?}"
                );
                assert!(out.contains(CD_LINE), "zsh: {out:?}");
            }
        }
        // as above, without the system's startup files, which may load it
        // too, as Fedora's do
        if let Some(vte) = vte_sh().as_deref().map(Path::display) {
            let rc = [(".zshenv", NO_SYSTEM_RCS.to_string()), (".zshrc", format!("source {vte}\n"))];
            let rc: Vec<(&str, &str)> = rc.iter().map(|(n, t)| (*n, t.as_str())).collect();
            if let Some(out) = told("zsh", false, &rc, "true") {
                says_it_right(&out, "zsh", "true");
                assert_eq!(out.matches(PREEXEC).count(), 4, "zsh: {out:?}");
            }
        }

        let fish_check = r#"set -q XDG_DATA_DIRS; and echo data=$XDG_DATA_DIRS; or echo data=none; echo saved=(set -q INSULR_SAVED_XDG_DATA_DIRS; and echo set; or echo none)"#;
        for login in [false, true] {
            let Some(out) = told("fish", login, &[], fish_check) else { continue };
            says_it_right(&out, "fish", "data=none");
            assert!(out.contains("saved=none"), "fish: {out:?}");
            assert!(out.contains("\x1b]666;vte.shell.preexec!\x1b\\"), "fish: {out:?}");
            assert!(out.contains(CD_LINE), "fish: {out:?}");
        }
    }

    /// Whether the `__vte_precmd` of the vte.sh at `vte` sends 0 for every
    /// status, as VTE 0.84's does.
    fn sends_0(vte: &Path) -> bool {
        let text = std::fs::read_to_string(vte).unwrap_or_default();
        let mut body = text.lines().skip_while(|l| !l.starts_with("__vte_precmd")).take_while(|l| *l != "}");
        body.any(|l| l.trim() == r#"__vte_termprop_set "vte.shell.postexec" "$?""#)
    }

    #[test]
    fn a_vte_sh_that_sends_the_status_otherwise_is_left_alone() {
        let Some(vte) = vte_sh() else { return };
        // renamed, what the installed one sends arrives as it is
        let renamed_says = (!sends_0(&vte)).then_some(1);
        let vte = vte.display();
        // As a vte.sh that sends the right status would; and with its
        // function under another name.
        // PROMPT_COMMAND an array, as Arch's bash.bashrc makes it, for
        // vte.sh to use __vte_precmd
        let bash_fixed = format!(
            "PROMPT_COMMAND=()\n. {vte}\n__vte_precmd() {{ local errsv=$?; __vte_termprop_set vte.shell.postexec \"$errsv\"; \
             __vte_termprop_signal vte.shell.precmd; return $errsv; }}\n"
        );
        let bash_renamed = format!(
            "PROMPT_COMMAND=()\n. {vte}\neval \"__vte_precmd_v2 () $(declare -f __vte_precmd | tail -n +2)\"\nunset -f __vte_precmd\n\
             PROMPT_COMMAND=(\"${{PROMPT_COMMAND[@]/#__vte_precmd/__vte_precmd_v2}}\")\n"
        );
        let bash_check = "declare -F __insulr_status || echo no-tweak-$((6 * 7))";
        for (rc, false_says) in [(bash_fixed, Some(1)), (bash_renamed, renamed_says)] {
            let Some(out) = told("bash", false, &[(".bashrc", &rc)], bash_check) else { break };
            assert!(out.contains("no-tweak-42"), "bash: {out:?}");
            assert!(!out.contains("not found") && !out.contains("rror"), "bash: {out:?}");
            assert!(out.matches(PRECMD).count() >= 4, "bash: {out:?}");
            assert_eq!(out.matches(POSTEXEC_1).count(), usize::from(false_says.is_some()), "bash: {out:?}");
        }
        let zsh_fixed = format!(
            "source {vte}\n__vte_precmd() {{ local errsv=$?; __vte_termprop_set vte.shell.postexec $errsv; \
             __vte_termprop_signal vte.shell.precmd; return errsv }}\n"
        );
        let zsh_renamed = format!(
            "source {vte}\nfunctions[__vte_precmd_v2]=$functions[__vte_precmd]\nunfunction __vte_precmd\n\
             precmd_functions=(${{precmd_functions/__vte_precmd/__vte_precmd_v2}})\n"
        );
        let zsh_check = "(( $+functions[__insulr_status] )) || echo no-tweak-$((6 * 7))";
        for (rc, false_says) in [(zsh_fixed, Some(1)), (zsh_renamed, renamed_says)] {
            let Some(out) = told("zsh", false, &[(".zshenv", NO_SYSTEM_RCS), (".zshrc", &rc)], zsh_check) else {
                break;
            };
            assert!(out.contains("no-tweak-42"), "zsh: {out:?}");
            assert!(!out.contains("not found") && !out.contains("rror"), "zsh: {out:?}");
            assert!(out.matches(PRECMD).count() >= 4, "zsh: {out:?}");
            assert_eq!(out.matches(POSTEXEC_1).count(), usize::from(false_says.is_some()), "zsh: {out:?}");
        }
    }
}
