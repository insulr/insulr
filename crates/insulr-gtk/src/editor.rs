//! Editor panes: a text editor started in the folder of the terminal the
//! pane was split from, else in the workspace's source folder. Neovim, Vim,
//! Helix, Emacs, Micro and Nano run in a terminal of their own in place of a
//! shell: the built-in one (see `terminal`), or Ghostty, Kitty or Alacritty
//! when Preferences pick one, in an application pane. VS Code, VSCodium, Zed
//! and GNOME Text Editor run in an application pane (see `app`) and open the
//! folder. VS Code, VSCodium and Zed keep one instance per data folder, which
//! `app` picks as it picks the browsers' profiles: one Insulr keeps per
//! workspace or per Insulr profile, with links to your settings, or their
//! own.
//!
//! Neovim listens on a socket of its own in each pane (see `server`), so
//! `insulr open editor --reuse` can open a file in the Neovim already running there, as
//! it hands one to the VS Code, VSCodium or Zed instance a pane shows.

use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};

use gtk::{gio, glib};

use crate::app::{self, TerminalCommand};
use crate::settings::{Editor, Settings};

/// The names each editor's program goes by, the usual one first.
fn programs(editor: Editor) -> &'static [&'static str] {
    match editor {
        Editor::Neovim => &["nvim"],
        Editor::Vim => &["vim"],
        // Arch calls it helix.
        Editor::Helix => &["hx", "helix"],
        Editor::Emacs => &["emacs"],
        Editor::Micro => &["micro"],
        Editor::Nano => &["nano"],
        Editor::VsCode => &["code"],
        Editor::VsCodium => &["codium"],
        // Arch calls it zeditor.
        Editor::Zed => &["zeditor", "zed"],
        Editor::GnomeText => &["gnome-text-editor"],
        Editor::Custom => &[],
    }
}

/// The program to run for `editor`, if it is installed.
pub fn program(editor: Editor) -> Option<&'static str> {
    programs(editor).iter().copied().find(|name| glib::find_program_in_path(name).is_some())
}

/// Which editor `program` (a name or a path) is.
pub fn of(program: &str) -> Option<Editor> {
    let name = program.rsplit('/').next().unwrap_or(program);
    Editor::ALL.into_iter().find(|e| programs(*e).contains(&name))
}

/// Whether `editor` runs in a terminal rather than in windows of its own.
pub fn in_terminal(editor: Editor) -> bool {
    matches!(editor, Editor::Neovim | Editor::Vim | Editor::Helix | Editor::Emacs | Editor::Micro | Editor::Nano)
}

/// Whether `editor` keeps one instance per data folder, which it's given
/// with `--user-data-dir`.
pub fn has_profiles(editor: Editor) -> bool {
    matches!(editor, Editor::VsCode | Editor::VsCodium | Editor::Zed)
}

/// The editor editor panes run, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub editor: Editor,
    /// Its program, and for Other the rest of the command given.
    pub words: Vec<String>,
    pub in_terminal: bool,
}

impl Chosen {
    /// What its pane is called until it sets a title.
    pub fn label(&self) -> String {
        match self.editor {
            Editor::Custom => {
                self.words.first().map(|w| w.rsplit('/').next().unwrap_or(w).to_string()).unwrap_or_default()
            }
            editor => editor.label(),
        }
    }
}

/// The editor editor panes run: the one the preferences pick while it's
/// installed, Other's command included, else the one `$VISUAL` or
/// `$EDITOR` names, else the first installed.
pub fn chosen(settings: &Settings) -> Option<Chosen> {
    // In an Insulr that shows a host, an editor runs there, in a terminal,
    // on the files there: one with windows of its own would run here.
    let there = crate::far::shown().is_some();
    let installed = |editor: Editor| {
        match editor {
            Editor::Custom => app::installed_words(&settings.custom_editor).map(|words| Chosen {
                editor,
                words,
                in_terminal: settings.custom_editor_in_terminal,
            }),
            _ => program(editor).map(|p| Chosen { editor, words: vec![p.into()], in_terminal: in_terminal(editor) }),
        }
        .filter(|chosen| chosen.in_terminal || !there)
    };
    let named = || {
        ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(|var| std::env::var(var).ok())
            .find_map(|command| of(command.split_whitespace().next()?))
    };
    settings
        .editor
        .and_then(installed)
        .or_else(|| named().and_then(installed))
        .or_else(|| Editor::ALL.into_iter().filter(|e| *e != Editor::Custom).find_map(installed))
}

/// The command that starts `chosen` on `folder`, opening `file` when
/// given: editors with windows of their own open the folder, and those in a
/// terminal start in it instead. VS Code, VSCodium and Zed open the file in
/// the folder; the others open the file alone. In a terminal other than the
/// built-in one, given as `terminal`, the editor is that terminal's
/// command. The file opens at `line`, and Neovim listens on the socket
/// `server`.
pub fn command_at(
    chosen: &Chosen,
    folder: Option<&str>,
    file: Option<&str>,
    line: Option<u32>,
    server: Option<&Path>,
    terminal: Option<&TerminalCommand>,
) -> Vec<String> {
    let mut words = chosen.words.clone();
    match chosen.editor {
        Editor::Emacs => words.push("-nw".into()),
        // rather than handing its window to an instance on the desktop
        Editor::GnomeText => words.push("--standalone".into()),
        Editor::Neovim if let Some(server) = server => {
            words.extend(["--listen".into(), server.to_string_lossy().into_owned()]);
        }
        _ => {}
    }
    let with_folder = has_profiles(chosen.editor) || (file.is_none() && chosen.editor != Editor::GnomeText);
    if !chosen.in_terminal && with_folder {
        words.extend(folder.map(String::from));
    }
    words.extend(file.map(|file| at_line(chosen.editor, file, line)).unwrap_or_default());
    if !chosen.in_terminal {
        return words;
    }
    match terminal {
        Some(terminal) => terminal.words.iter().chain(&terminal.exec).cloned().chain(words).collect(),
        None => words,
    }
}

/// The arguments that open `file` at `line` in `editor`: as Vim does it,
/// `+LINE FILE`, else as compilers print it, `FILE:LINE`. GNOME Text
/// Editor and Other get the file alone.
pub fn at_line(editor: Editor, file: &str, line: Option<u32>) -> Vec<String> {
    match (editor, line) {
        (Editor::Neovim | Editor::Vim | Editor::Emacs | Editor::Nano | Editor::Micro, Some(line)) => {
            vec![format!("+{line}"), file.into()]
        }
        (Editor::Helix | Editor::Zed, Some(line)) => vec![format!("{file}:{line}")],
        (Editor::VsCode | Editor::VsCodium, Some(line)) => vec!["--goto".into(), format!("{file}:{line}")],
        _ => vec![file.into()],
    }
}

/// A socket for a new pane's Neovim to listen on, which `insulr open editor --reuse`
/// sends files to (see `open_in_server`): in Insulr's runtime directory,
/// which only you can reach. None for a Neovim on a host another Insulr
/// shows, which has no such directory.
pub fn server() -> Option<PathBuf> {
    if crate::far::shown().is_some() {
        return None;
    }
    let dir = insulr_core::paths::private_runtime_dir().ok()?.join("nvim");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{}.sock", insulr_core::terminals::new_id())))
}

/// The socket a Neovim that `words` run listens on, given with
/// `--listen`, and the program that runs it.
pub fn server_in(words: &[String]) -> Option<(String, PathBuf)> {
    let at = words.iter().position(|w| w == "--listen")?;
    let program = words[..at].iter().rev().find(|w| of(w) == Some(Editor::Neovim))?;
    Some((program.clone(), PathBuf::from(words.get(at + 1)?)))
}

/// Whether a Neovim listens on `socket`.
pub fn listening(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

/// Has the Neovim listening on `socket` open `file` at `line`, by running
/// `program` (`nvim`) as a client of it: in the window it's in, leaving
/// whatever was being typed.
pub fn open_in_server(program: &str, socket: &Path, file: &Path, line: Option<u32>) -> Result<(), String> {
    let keys = server_keys(file, line).ok_or_else(|| format!("Neovim can't be sent {}", file.display()))?;
    let argv = [program.as_ref(), "--server".as_ref(), socket.as_os_str(), "--remote-send".as_ref(), keys.as_ref()];
    let process = crate::launch::launcher(gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE)
        .spawn(&argv)
        .map_err(|e| format!("couldn't run {program}: {e}"))?;
    glib::spawn_future_local(async move {
        if let Err(e) = process.wait_check_future().await {
            eprintln!("insulr: sending Neovim a file: {e}");
        }
    });
    Ok(())
}

/// The keys `--remote-send` types into Neovim to open `file`, an absolute
/// path, at `line`: out of what mode it's in, then `:drop`, which goes to
/// a window already showing it, and the line.
fn server_keys(file: &Path, line: Option<u32>) -> Option<String> {
    let file = file.to_str().filter(|f| f.starts_with('/') && !f.contains(['\n', '\r']))?;
    let mut escaped = String::new();
    for c in file.chars() {
        match c {
            // Key notation, which --remote-send reads.
            '<' => escaped.push_str("\\<lt>"),
            ' ' | '\t' | '\\' | '%' | '#' | '|' | '"' | '*' | '?' | '[' | '{' | '`' | '$' | '!' | '\'' => {
                escaped.push('\\');
                escaped.push(c);
            }
            c => escaped.push(c),
        }
    }
    let line = line.map(|n| format!(":{n}<CR>")).unwrap_or_default();
    Some(format!("<C-\\><C-N>:drop {escaped}<CR>{line}"))
}

/// `words` as a command line for an application pane's launcher, quoted
/// only where the shell needs it.
pub fn command_line(words: &[String]) -> String {
    let plain = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c));
    let quoted =
        words.iter().map(|w| if plain(w) { w.clone() } else { glib::shell_quote(w).to_string_lossy().into_owned() });
    quoted.collect::<Vec<_>>().join(" ")
}

/// The data folder `editor` uses unless it's given another.
fn default_data(editor: Editor) -> PathBuf {
    match editor {
        Editor::VsCode => glib::user_config_dir().join("Code"),
        Editor::VsCodium => glib::user_config_dir().join("VSCodium"),
        _ => glib::user_data_dir().join(editor.name()),
    }
}

/// Whether an instance of `editor` running anywhere has the data folder
/// `dir` open, or with `None` its default one. VS Code and VSCodium write
/// their main process's pid to `code.lock` there, and Zed listens on
/// `zed-<channel>.sock`, which its command line sends what to open to.
pub fn locked(editor: Editor, dir: Option<&Path>) -> bool {
    let dir = dir.map_or_else(|| default_data(editor), Path::to_path_buf);
    match editor {
        Editor::VsCode | Editor::VsCodium => std::fs::read_to_string(dir.join("code.lock"))
            .ok()
            .and_then(|pid| pid.trim().parse::<i32>().ok())
            .is_some_and(insulr_core::signals::runs_as_you),
        Editor::Zed => std::fs::read_dir(&dir).is_ok_and(|entries| {
            entries.flatten().any(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.starts_with("zed-")
                    && name.ends_with(".sock")
                    && UnixDatagram::unbound().is_ok_and(|s| s.connect(e.path()).is_ok())
            })
        }),
        _ => false,
    }
}

/// A data folder Insulr keeps for `editor` starts with links to your
/// settings, keybindings, tasks, snippets and themes in its default one,
/// so a change made in either reaches both. Zed keeps them in `config`
/// inside its data folder when given one.
pub fn prepare(editor: Editor, dir: &Path) {
    let (from, to, names): (PathBuf, PathBuf, &[&str]) = match editor {
        Editor::VsCode | Editor::VsCodium => (
            default_data(editor).join("User"),
            dir.join("User"),
            &["settings.json", "keybindings.json", "tasks.json", "snippets"],
        ),
        Editor::Zed => (
            glib::user_config_dir().join("zed"),
            dir.join("config"),
            &["settings.json", "keymap.json", "tasks.json", "themes"],
        ),
        _ => return,
    };
    if std::fs::create_dir_all(&to).is_err() {
        return;
    }
    for name in names {
        let source = from.join(name);
        if source.exists() {
            let _ = std::os::unix::fs::symlink(&source, to.join(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn editors_by_name_or_path() {
        assert_eq!(of("/usr/bin/nvim"), Some(Editor::Neovim));
        assert_eq!(of("helix"), Some(Editor::Helix));
        assert_eq!(of("zeditor"), Some(Editor::Zed));
        assert_eq!(of("code"), Some(Editor::VsCode));
        for other in ["firefox", "nvim-qt", "", "kitty"] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    fn known(editor: Editor, program: &str) -> Chosen {
        Chosen { editor, words: vec![program.into()], in_terminal: in_terminal(editor) }
    }

    fn terminal(line: &str, exec: &str) -> TerminalCommand {
        TerminalCommand { words: words(line), exec: words(exec) }
    }

    #[test]
    fn files_open_at_a_line() {
        let file = Some("/src/app/main.rs");
        let nvim = known(Editor::Neovim, "nvim");
        let socket = Path::new("/run/user/1000/insulr/nvim/a.sock");
        assert_eq!(
            command_at(&nvim, Some("/src/app"), file, Some(42), Some(socket), None),
            words("nvim --listen /run/user/1000/insulr/nvim/a.sock +42 /src/app/main.rs")
        );
        let code = known(Editor::VsCode, "code");
        assert_eq!(
            command_at(&code, Some("/src/app"), file, Some(7), None, None),
            words("code /src/app --goto /src/app/main.rs:7")
        );
        assert_eq!(at_line(Editor::Helix, "a.rs", Some(3)), words("a.rs:3"));
        assert_eq!(at_line(Editor::GnomeText, "a.rs", Some(3)), words("a.rs"));
        assert_eq!(at_line(Editor::Vim, "a.rs", None), words("a.rs"));
        // only Neovim listens
        assert_eq!(command_at(&known(Editor::Vim, "vim"), None, None, None, Some(socket), None), words("vim"));
    }

    #[test]
    fn neovim_is_found_by_its_socket_and_sent_keys() {
        let ghostty = words("ghostty -e /usr/bin/nvim --listen /tmp/s.sock +4 /a/b.rs");
        assert_eq!(server_in(&ghostty), Some(("/usr/bin/nvim".into(), PathBuf::from("/tmp/s.sock"))));
        assert_eq!(server_in(&words("vim --listen /tmp/s.sock")), None);
        assert_eq!(server_in(&words("nvim /a/b.rs")), None);
        assert_eq!(server_keys(Path::new("/a/b.rs"), Some(12)).unwrap(), r"<C-\><C-N>:drop /a/b.rs<CR>:12<CR>");
        assert_eq!(server_keys(Path::new("/a b/<c>%.md"), None).unwrap(), r"<C-\><C-N>:drop /a\ b/\<lt>c>\%.md<CR>");
        assert_eq!(server_keys(Path::new("relative.rs"), None), None);
    }

    #[test]
    fn terminal_editors_start_in_the_folder() {
        assert_eq!(command_at(&known(Editor::Neovim, "nvim"), Some("/src/app"), None, None, None, None), words("nvim"));
        assert_eq!(
            command_at(&known(Editor::Emacs, "emacs"), Some("/src/app"), None, None, None, None),
            words("emacs -nw")
        );
        let ghostty = terminal("ghostty", "-e");
        assert_eq!(
            command_at(&known(Editor::Helix, "hx"), Some("/src/app"), None, None, None, Some(&ghostty)),
            words("ghostty -e hx")
        );
        assert_eq!(
            command_at(&known(Editor::Vim, "vim"), None, None, None, None, Some(&terminal("kitty", ""))),
            words("kitty vim")
        );
        let wezterm = terminal("wezterm start --always-new-process", "--");
        assert_eq!(
            command_at(&known(Editor::Nano, "nano"), None, None, None, None, Some(&wezterm)),
            words("wezterm start --always-new-process -- nano")
        );
    }

    #[test]
    fn others_open_it() {
        assert_eq!(
            command_at(&known(Editor::VsCode, "code"), Some("/src/app"), None, None, None, None),
            words("code /src/app")
        );
        assert_eq!(command_at(&known(Editor::Zed, "zeditor"), None, None, None, None, None), words("zeditor"));
        // not in a terminal, even when one is picked
        let kitty = terminal("kitty", "");
        assert_eq!(
            command_at(&known(Editor::VsCodium, "codium"), Some("/src"), None, None, None, Some(&kitty)),
            words("codium /src")
        );
        assert_eq!(
            command_at(&known(Editor::GnomeText, "gnome-text-editor"), Some("/src"), None, None, None, None).len(),
            2
        );
    }

    #[test]
    fn files_open_in_their_folder() {
        let file = Some("/src/app/README.md");
        let vim = known(Editor::Vim, "vim");
        assert_eq!(command_at(&vim, Some("/src/app"), file, None, None, None), words("vim /src/app/README.md"));
        let code = known(Editor::VsCode, "code");
        assert_eq!(
            command_at(&code, Some("/src/app"), file, None, None, None),
            words("code /src/app /src/app/README.md")
        );
        let gnome = known(Editor::GnomeText, "gnome-text-editor");
        assert_eq!(
            command_at(&gnome, Some("/src/app"), file, None, None, None),
            words("gnome-text-editor --standalone /src/app/README.md")
        );
        let kitty = terminal("kitty", "");
        assert_eq!(
            command_at(&known(Editor::Helix, "hx"), None, file, None, None, Some(&kitty)),
            words("kitty hx /src/app/README.md")
        );
    }

    #[test]
    fn other_editors_run_as_given() {
        let kak = Chosen { editor: Editor::Custom, words: words("kak -n"), in_terminal: true };
        assert_eq!(command_at(&kak, Some("/src"), None, None, None, Some(&terminal("foot", ""))), words("foot kak -n"));
        assert_eq!(kak.label(), "kak");
        let lapce = Chosen { editor: Editor::Custom, words: words("/opt/lapce/lapce"), in_terminal: false };
        assert_eq!(command_at(&lapce, Some("/src"), None, None, None, None), words("/opt/lapce/lapce /src"));
        assert_eq!(lapce.label(), "lapce");
    }

    #[test]
    fn command_lines_quote_what_needs_it() {
        let line = command_line(&["code".into(), "/home/me/My Project".into(), "it's".into()]);
        assert_eq!(line, "code '/home/me/My Project' 'it'\\''s'");
        assert_eq!(command_line(&words("ghostty -e nvim")), "ghostty -e nvim");
        let parsed: Vec<String> =
            glib::shell_parse_argv(&line).unwrap().into_iter().map(|w| w.to_string_lossy().into_owned()).collect();
        assert_eq!(parsed, vec!["code", "/home/me/My Project", "it's"]);
    }

    #[test]
    fn settings_reach_new_data_folders() {
        let dir = std::env::temp_dir().join(format!("insulr-editor-test-{}", std::process::id()));
        prepare(Editor::Neovim, &dir);
        assert!(!dir.exists());
        prepare(Editor::Zed, &dir);
        let config = dir.join("config");
        assert!(config.is_dir());
        for entry in std::fs::read_dir(&config).unwrap().flatten() {
            let target = std::fs::read_link(entry.path()).unwrap();
            assert_eq!(target, glib::user_config_dir().join("zed").join(entry.file_name()));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_folders_in_use() {
        let dir = std::env::temp_dir().join(format!("insulr-editor-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!locked(Editor::VsCode, Some(&dir)));
        std::fs::write(dir.join("code.lock"), std::process::id().to_string()).unwrap();
        assert!(locked(Editor::VsCode, Some(&dir)));
        // which kill() takes for its own process group
        std::fs::write(dir.join("code.lock"), "0").unwrap();
        assert!(!locked(Editor::VsCodium, Some(&dir)));
        assert!(!locked(Editor::Zed, Some(&dir)));
        let socket = UnixDatagram::bind(dir.join("zed-stable.sock")).unwrap();
        assert!(locked(Editor::Zed, Some(&dir)));
        drop(socket);
        // left behind by an instance that's gone, once no program another
        // test is starting has a copy of it, as each does until it execs
        let gone = || !locked(Editor::Zed, Some(&dir));
        assert!((0..100).any(|_| gone() || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            false
        }));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
