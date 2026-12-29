//! `insulr open browser --reuse` and `insulr open editor --reuse`, run in
//! a pane's terminal: a web page in a browser of that pane's tab, and a
//! file in an editor of its workspace, else in a new one beside that pane. A page a script opens leaves the focus where it is. A
//! file to edit takes it, and with `--wait`, gives it back once it's
//! closed.

use super::*;

/// Answers a command line once what it asked for has happened, with what
/// to print or what went wrong. Until then the `insulr` that asked waits.
pub type Answer = Box<dyn FnOnce(Result<String, String>)>;

/// Hears the pane an `insulr open` opened, or showed what it was given in,
/// once it's there, for the command to print.
pub type Shown = Box<dyn FnOnce(&gtk::Widget)>;

/// The pane `from` names, and the window it's in.
pub(super) fn pane_from(from: &From) -> Option<(Rc<App>, gtk::Widget)> {
    let is_it = |leaf: &gtk::Widget| match from {
        From::Pane(id) => id.is_some() && panes::id(leaf) == *id,
        // In the built-in terminal, or in another one that shows it.
        From::Terminal(id) => terminal::kept(leaf).or_else(|| app::kept(leaf)).as_ref() == Some(id),
    };
    Shared::get().windows().into_iter().find_map(|app| {
        let leaf = app.views.borrow().values().find_map(|view| {
            (0..view.tabs.n_pages()).flat_map(|i| panes::every(&view.tabs.nth_page(i).child())).find(|leaf| is_it(leaf))
        });
        // Or one of the panes of its peeks, in no tab.
        let leaf = leaf.or_else(|| app.peek_panes().into_iter().find(|leaf| is_it(leaf)));
        Some((app.clone(), leaf?))
    })
}

/// The window used last, opening one when there's none.
pub(super) fn last_window(application: &adw::Application) -> Result<Rc<App>, String> {
    let shared = Shared::get();
    if let Some(app) = shared.last() {
        return Ok(app);
    }
    App::start(application, false);
    shared.last().ok_or_else(|| "Insulr has no window".to_string())
}

/// Where a pane goes that was to go in `app`, beside `beside`, once what
/// it's for has been looked up, as either can have closed meanwhile: the
/// window that `beside` is in by now, else, without it, `app`, else the
/// window used last.
pub(super) fn still_there(
    application: &adw::Application,
    app: Rc<App>,
    beside: Option<gtk::Widget>,
) -> Result<(Rc<App>, Option<gtk::Widget>), String> {
    let shared = Shared::get();
    if let Some((app, leaf)) = beside.and_then(|leaf| Some((shared.app_of(&leaf)?, leaf))) {
        return Ok((app, Some(leaf)));
    }
    let open = shared.windows().iter().any(|open| Rc::ptr_eq(open, &app));
    Ok((if open { app } else { last_window(application)? }, None))
}

/// The pane `from` names, its window and its view, else the window used
/// last, its active pane and the view it shows.
fn where_from(application: &adw::Application, from: &From) -> Result<(Rc<App>, Option<gtk::Widget>, String), String> {
    let (app, leaf) = match pane_from(from) {
        Some((app, leaf)) => (app, Some(leaf)),
        None => {
            let app = last_window(application)?;
            let active = app.active_leaf();
            (app, active)
        }
    };
    let view = leaf
        .as_ref()
        .and_then(panes::view_of)
        .or_else(|| app.current_view())
        .unwrap_or_else(|| host_key(&app.profile_id()));
    app.ensure_view(&view);
    Ok((app, leaf, view))
}

/// Shows `target`, a web address, a port such as `:5173` or a file, in the
/// browser of the workspace of the pane `insulr open browser --reuse` was run from,
/// beside it (see `App::open_url_beside`), as a page a script opens, which
/// leaves the focus where it is. Without that pane, in the window used
/// last. With `replace`, it's in place of the page a built-in browser pane
/// of that tab shows, when there's one. `xdg_open` is the program that
/// Insulr's `xdg-open` asked for, when it asked, which the first time a
/// note names. `shown` gets the pane it's in.
pub fn browse_from_terminal(
    application: &adw::Application,
    from: From,
    target: &str,
    cwd: &Path,
    replace: bool,
    xdg_open: Option<&str>,
    shown: Shown,
) -> Result<(), String> {
    let found = pane_from(&from);
    let (app, leaf, view) = where_from(application, &from)?;
    if replace && browser_program(&app.view_profile_of(&view)).is_some() {
        return Err("--replace needs the built-in browser, and the profile picks another under Browsers".into());
    }
    let url = {
        let settings = app.view_profile_of(&view).settings.clone();
        let settings = settings.borrow();
        browser::address(target, cwd, &settings.search_engine.template(&settings.custom_search))?
    };
    let leaf = leaf.filter(|_| found.is_some());
    let replaced = replace.then(|| replace_in_tab(&app, leaf.as_ref(), &view, &url)).flatten();
    let pane = match &leaf {
        _ if replaced.is_some() => replaced,
        Some(leaf) => app.open_url_beside(leaf, &url, panes::takes_focus()),
        None => {
            let pane = app.open_url(&view, &url);
            if !panes::keeps_focus() {
                app.window.present();
            }
            pane
        }
    };
    if let Some(pane) = &pane {
        shown(pane);
    }
    if let Some(caller) = xdg_open {
        notes::tell(notes::Note::XdgOpen, leaf.as_ref(), &notes::browsed(caller));
    }
    Ok(())
}

/// Opens `link`, clicked in a terminal in an application pane, which ran
/// Insulr's `xdg-open` for it from process `clicked_in`: as a click in a
/// built-in terminal does, a web address in the workspace's browser and a
/// file a viewer shows in one. An error leaves the link to the real one.
pub fn open_link(from: &From, link: &str, clicked_in: u32) -> Result<(), String> {
    let leaf = app::clicked_in(clicked_in).or_else(|| Some(pane_from(from)?.1)).ok_or("no pane has that terminal")?;
    let (app, file) = opens_in(&leaf, link)?;
    if let Some(file) = file {
        app.view_file(&leaf, &file);
        return Ok(());
    }
    app.open_url_beside(&leaf, link, true);
    let terminal = app::terminal_name(&leaf).unwrap_or_default();
    notes::tell(notes::Note::XdgOpen, Some(&leaf), &notes::browsed(&terminal));
    Ok(())
}

/// Whether `open_link` opens `link`, clicked just now in the terminal
/// running as process `clicked_in` that panes share.
pub fn opens_link(link: &str, clicked_in: u32) -> bool {
    app::clicked_in(clicked_in).is_some_and(|leaf| opens_in(&leaf, link).is_ok())
}

/// The window that opens `link`, clicked in the terminal at `leaf`, in its
/// workspace, whose profile has its terminals use Insulr's `xdg-open`, and
/// the file it names when it isn't a web address.
fn opens_in(leaf: &gtk::Widget, link: &str) -> Result<(Rc<App>, Option<PathBuf>), String> {
    let app = Shared::get().app_of(leaf).ok_or("that pane has gone")?;
    let view = panes::view_of(leaf).filter(|view| !is_host(view)).ok_or("that pane isn't in a workspace")?;
    if !app.view_profile_of(&view).settings.borrow().xdg_open_in_workspace {
        return Err("its profile has links open on the desktop".into());
    }
    if link.starts_with("http://") || link.starts_with("https://") {
        return Ok((app, None));
    }
    // A terminal opens files by itself too, such as its settings from a menu.
    let file = terminal::viewable_file(leaf, link).filter(|_| app::link_clicked_here(leaf));
    Ok((app, Some(file.ok_or("a viewer doesn't show that")?)))
}

/// Shows `url` in place of the page a built-in browser pane shows, in the
/// tab of the pane at `leaf`, or without one in the tab `view` shows,
/// which then takes the focus. That pane, or `None` when the tab has none.
fn replace_in_tab(app: &Rc<App>, leaf: Option<&gtk::Widget>, view: &str, url: &str) -> Option<gtk::Widget> {
    let root = match leaf {
        Some(leaf) => panes::holder_of(leaf),
        None => {
            app.select(view);
            app.tab_root()
        }
    };
    let browser = root.and_then(|root| panes::every(&root).into_iter().find(|l| l.widget_name() == "browser"));
    let browser = browser.filter(|browser| browser::replace_page(browser, url))?;
    if (leaf.is_none() && !panes::keeps_focus()) || panes::takes_focus() {
        panes::focus(&browser);
        app.window.present();
    }
    Some(browser)
}

/// Opens the file `insulr open editor --reuse` or `--wait` names in the
/// workspace of the pane it was run from: with `--reuse`, in an editor pane
/// there that takes files (Neovim, VS Code, VSCodium or Zed), else in a new
/// one beside that pane, at the line asked for, or with `--reuse=PANE` in
/// that pane. Without that pane, in the window used last. With `--wait`,
/// it's in a pane of its own, or for VS Code, VSCodium and Zed through
/// their own `--wait`, and `answer` waits until it's closed. `shown` gets
/// the pane it's in first.
pub fn edit_from_terminal(
    application: &adw::Application,
    from: From,
    edit: cli::Edit,
    cwd: &Path,
    shown: Shown,
    answer: Answer,
) -> Result<(), String> {
    let (file, at) = cli::file_and_line(&edit.file, |f| cwd.join(f).exists());
    let path = cwd.join(file);
    let line = edit.line.or(at);
    // A file that isn't there yet is one to write.
    if !path.exists() && !path.parent().is_some_and(Path::is_dir) {
        return Err(format!("there's no directory {}", path.parent().unwrap_or(&path).display()));
    }
    if let Some(into) = &edit.into {
        let (app, leaf) = control::find(into).ok_or_else(|| control::not_found(into))?;
        if panes::kind_of(&leaf) != Some(Kind::Editor) || path.is_dir() || !hand_file(&leaf, &path, line) {
            return Err(format!("pane {into} isn't an editor that takes files"));
        }
        app.show_pane(&leaf);
        shown(&leaf);
        answer(Ok(String::new()));
        return Ok(());
    }
    let (app, leaf, view) = where_from(application, &from)?;
    let beside = leaf.filter(|leaf| panes::view_of(leaf).as_deref() == Some(view.as_str()));
    match edit.wait {
        false => {
            shown(&app.edit_file(&view, beside.as_ref(), &path, line, edit.reuse));
            answer(Ok(String::new()));
        }
        true => shown(&app.edit_and_wait(&view, beside.as_ref(), &path, line, edit.reuse, answer)),
    }
    Ok(())
}

/// The program and socket of the Neovim the editor pane at `leaf` runs,
/// while it listens there.
fn server_of(leaf: &gtk::Widget) -> Option<(String, PathBuf)> {
    let server = SERVER.get(leaf);
    server.filter(|(_, socket)| editor::listening(socket))
}

/// Hands `path`, at `line`, to the editor running in the pane at `leaf`
/// when it takes files that way: a Neovim listening on its socket, or the
/// VS Code, VSCodium or Zed instance the pane shows.
pub(super) fn hand_file(leaf: &gtk::Widget, path: &Path, line: Option<u32>) -> bool {
    if let Some((program, socket)) = server_of(leaf) {
        return match editor::open_in_server(&program, &socket, path, line) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("insulr: {e}");
                false
            }
        };
    }
    match app::editor_shown(leaf) {
        Some(editor) => app::hand_to_editor(leaf, &editor::at_line(editor, &path.to_string_lossy(), line), None),
        None => false,
    }
}

/// How `what`, a program that ended with wait status `status`, did, for an
/// answer.
fn ended(what: &str, status: i32) -> Result<String, String> {
    match status {
        0 => Ok(String::new()),
        s if libc::WIFEXITED(s) => Err(format!("{what} ended with exit status {}", libc::WEXITSTATUS(s))),
        s if libc::WIFSIGNALED(s) => Err(format!("{what} was stopped by signal {}", libc::WTERMSIG(s))),
        s => Err(format!("{what} ended with status {s}")),
    }
}

/// Calls `done` once `what`, the editor or the program in the pane at
/// `leaf`, has ended, with how, or once the pane has closed.
pub(super) fn when_closed(leaf: &gtk::Widget, what: &'static str, done: impl FnOnce(Result<String, String>) + 'static) {
    when_over(leaf, move |status| done(status.map_or(Ok(String::new()), |status| ended(what, status))));
}

/// Calls `done` once the program in the pane at `leaf` has ended, with its
/// wait status, or with `None` once the pane has closed before that.
pub(super) fn when_over(leaf: &gtk::Widget, done: impl FnOnce(Option<i32>) + 'static) {
    type Done = Box<dyn FnOnce(Option<i32>)>;
    let done: Rc<RefCell<Option<Done>>> = Rc::new(RefCell::new(Some(Box::new(done))));
    let finish = {
        let done = done.clone();
        move |status: Option<i32>| {
            if let Some(done) = done.borrow_mut().take() {
                done(status);
            }
        }
    };
    if !terminal::when_ended(leaf, finish.clone()) {
        let finish = finish.clone();
        app::when_stopped(leaf, move |status| finish(Some(status)));
    }
    // Closed by hand meanwhile: out of every window for a few seconds, so
    // not on its way to another.
    let weak = leaf.downgrade();
    let away = Cell::new(0);
    glib::timeout_add_seconds_local(1, move || {
        if done.borrow().is_none() {
            return glib::ControlFlow::Break;
        }
        match weak.upgrade() {
            Some(leaf) if leaf.root().is_some() => away.set(0),
            _ => away.set(away.get() + 1),
        }
        if away.get() < 3 {
            return glib::ControlFlow::Continue;
        }
        finish(None);
        glib::ControlFlow::Break
    });
}

/// How long VS Code, VSCodium or Zed has to show a window in a new pane
/// before `insulr open editor --wait` stops waiting for it.
const EDITOR_START: std::time::Duration = std::time::Duration::from_secs(120);

impl App {
    /// The editor panes of `view` in this window: those in the tab of
    /// `beside` first.
    fn editors_of(&self, view: &str, beside: Option<&gtk::Widget>) -> Vec<gtk::Widget> {
        let roots: Vec<gtk::Widget> = match self.views.borrow().get(view) {
            Some(v) => (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i).child()).collect(),
            None => return Vec::new(),
        };
        let own = beside.and_then(panes::root_of);
        let (mine, others): (Vec<_>, Vec<_>) = roots.into_iter().partition(|root| Some(root) == own.as_ref());
        mine.into_iter()
            .chain(others)
            .flat_map(|root| panes::every(&root))
            .filter(|leaf| panes::kind_of(leaf) == Some(Kind::Editor))
            .collect()
    }

    /// A new editor pane in `view` on `path`, a file or a directory, at
    /// `line`, beside `beside`, else in a new tab. It opens the workspace's
    /// source folder when the file is in it, else the file's own.
    fn new_editor_beside(
        self: &Rc<Self>,
        view: &str,
        beside: Option<&gtk::Widget>,
        path: &Path,
        line: Option<u32>,
    ) -> gtk::Widget {
        let (folder, file) = match path.is_dir() {
            true => (Some(path.to_path_buf()), None),
            false => {
                let source = self.source_folder(view).map(PathBuf::from).filter(|s| path.starts_with(s));
                (source.or_else(|| path.parent().map(Path::to_path_buf)), Some(path))
            }
        };
        let folder = folder.and_then(|f| f.to_str().map(String::from));
        let pane = self.new_editor(view, folder, file, line);
        match beside {
            Some(leaf) => panes::split(leaf, &pane, Direction::Right),
            None => {
                self.add_tab(view, &pane);
                if !panes::keeps_focus() {
                    self.select(view);
                }
            }
        }
        pane
    }

    /// Opens `path`, at `line`, with `reuse` in an editor pane of `view`
    /// that takes files, else in a new one beside `beside`. It comes
    /// forward with the focus. Gives the pane.
    fn edit_file(
        self: &Rc<Self>,
        view: &str,
        beside: Option<&gtk::Widget>,
        path: &Path,
        line: Option<u32>,
        reuse: bool,
    ) -> gtk::Widget {
        let handed = match path.is_dir() || !reuse {
            true => None,
            false => self.editors_of(view, beside).into_iter().find(|leaf| hand_file(leaf, path, line)),
        };
        let pane = handed.unwrap_or_else(|| self.new_editor_beside(view, beside, path, line));
        self.show_pane(&pane);
        pane
    }

    /// Opens `path`, at `line`, for `insulr open editor --wait`, and
    /// `answer`s once it's closed, giving the focus back to `beside`. VS
    /// Code, VSCodium and Zed are asked to wait themselves, with `reuse` in
    /// the instance an editor pane of `view` shows, else in one a new pane
    /// starts; the others open it in a new pane beside `beside`, which
    /// closes with them. Gives the pane.
    fn edit_and_wait(
        self: &Rc<Self>,
        view: &str,
        beside: Option<&gtk::Widget>,
        path: &Path,
        line: Option<u32>,
        reuse: bool,
        answer: Answer,
    ) -> gtk::Widget {
        let back = beside.map(|leaf| leaf.downgrade());
        let done = move |result: Result<String, String>| {
            if let Some(leaf) = back.and_then(|weak| weak.upgrade()).filter(|leaf| leaf.root().is_some()) {
                panes::focus(&leaf);
            }
            answer(result);
        };
        let chosen = editor::chosen(&self.view_profile_of(view).settings.borrow());
        let Some(editor) = chosen.map(|c| c.editor).filter(|e| editor::has_profiles(*e) && !path.is_dir()) else {
            let pane = self.new_editor_beside(view, beside, path, line);
            self.show_pane(&pane);
            when_closed(&pane, "the editor", done);
            return pane;
        };
        let mut args = vec!["--wait".to_string()];
        args.extend(editor::at_line(editor, &path.to_string_lossy(), line));
        let running = match reuse {
            true => self.editors_of(view, beside).into_iter().find(|leaf| app::editor_shown(leaf) == Some(editor)),
            false => None,
        };
        let pane = match running {
            Some(pane) => pane,
            None => self.new_editor_beside(view, beside, path, line),
        };
        self.show_pane(&pane);
        // Once a window of it shows there, so that it's the instance
        // there that's asked.
        let weak = pane.downgrade();
        let since = std::time::Instant::now();
        let done = RefCell::new(Some(done));
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            let Some(pane) = weak.upgrade().filter(|pane| pane.root().is_some()) else {
                if let Some(done) = done.take() {
                    done(Err("the editor's pane closed".into()));
                }
                return glib::ControlFlow::Break;
            };
            if !app::shows_window(&pane) || app::editor_shown(&pane) != Some(editor) {
                if since.elapsed() < EDITOR_START {
                    return glib::ControlFlow::Continue;
                }
                if let Some(done) = done.take() {
                    done(Err(format!("{} didn't open a window", editor.label())));
                }
                return glib::ControlFlow::Break;
            }
            let Some(done) = done.take() else { return glib::ControlFlow::Break };
            let shared: Rc<RefCell<Option<Answer>>> = Rc::new(RefCell::new(Some(Box::new(done))));
            let finish = shared.clone();
            let ended_with = Box::new(move |status| {
                if let Some(done) = finish.borrow_mut().take() {
                    done(ended("the editor", status));
                }
            });
            if !app::hand_to_editor(&pane, &args, Some(ended_with))
                && let Some(done) = shared.borrow_mut().take()
            {
                done(Err(format!("couldn't hand the file to {}", editor.label())));
            }
            glib::ControlFlow::Break
        });
        pane
    }
}
