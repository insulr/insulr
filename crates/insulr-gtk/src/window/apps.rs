//! Programs with windows that a pane's terminal asks for or starts, each
//! in an application pane beside that pane: one `insulr open app` has Insulr
//! run, as an application pane's launcher would, and one the terminal runs
//! itself, which found Insulr by the socket it listens on (see `ambient`).

use insulr_compositor::Compositor;

use super::opening::{Shown, last_window, pane_from, still_there, when_closed};
use super::*;
use crate::ambient::Origin;

/// Opens an application pane as `insulr open app` asks, run from the pane `from`
/// names in `cwd`: running the program asked for, else on its launcher. It
/// opens beside that pane unless a tab, a window or a side is asked for,
/// and in a tab of the window used last when `from` names none. It's in the
/// workspace asked for, else that pane's, and its program starts in the
/// directory asked for, else in `cwd`. With a connection asked for, the
/// program runs on the machine that reaches, once it's found by name, in
/// the directory asked for there. `answer` gets the pane's number at
/// once, or with `--wait`, how the program ended once it has.
pub fn app_from_command_line(
    application: &adw::Application,
    from: From,
    asked: cli::App,
    cwd: &Path,
    shown: Shown,
    answer: Answer,
) -> Result<(), String> {
    let dir = match (&asked.dir, &asked.connection) {
        // The other machine's to find.
        (dir, Some(_)) => dir.clone(),
        (Some(dir), None) => {
            let dir = cwd.join(dir);
            if !dir.is_dir() {
                return Err(format!("there's no directory {}", dir.display()));
            }
            dir.to_str().map(String::from)
        }
        (None, None) => cwd.to_str().map(String::from),
    };
    let shared = Shared::get();
    let workspace = match &asked.workspace {
        Some(name) => Some(shared.workspace_key(name)?),
        None => None,
    };
    let found = pane_from(&from);
    // Beside the pane it's run from unless told where; without that pane,
    // a split is of the active one, as `insulr open terminal` splits it.
    let place = match (asked.place, &found) {
        (Some(place), _) => place,
        (None, Some(_)) => cli::PanePlace::Open(cli::Place::Split(Direction::Right)),
        (None, None) => cli::PanePlace::Open(cli::Place::Tab),
    };
    // Insulr starting for this opens a window already, which a new window
    // would be one too many of.
    let mut started = false;
    let (app, beside) = match found {
        Some((app, leaf)) => (app, Some(leaf)),
        None => {
            let app = match shared.last() {
                Some(app) => app,
                None => {
                    started = true;
                    last_window(application)?
                }
            };
            let active = app.active_leaf();
            (app, active)
        }
    };
    let view = workspace
        .or_else(|| beside.as_ref().and_then(panes::view_of))
        .or_else(|| app.current_view())
        .unwrap_or_else(|| host_key(&app.profile_id()));
    // A pane splits one of its own workspace's.
    let beside = beside.filter(|leaf| panes::view_of(leaf).as_deref() == Some(view.as_str()));
    let opened = Opened { application: application.clone(), app, view, beside, started, place, asked, dir };
    let Some(name) = opened.asked.connection.clone() else {
        return opened.open(None, shown, answer);
    };
    let profile = opened.app.view_profile_of(&opened.view).id.clone();
    let reached = insulr_core::connections::Place {
        workspace: manage::workspace_of(&opened.view).map(String::from),
        dir: cwd.to_str().map(String::from),
    };
    // Put in place once the connection is found, as it would be now.
    let opening = panes::opening();
    glib::spawn_future_local(async move {
        match manage::connection_named(profile, reached, name).await {
            Ok(launch) => {
                // What goes wrong from here is the answer too.
                let answer = Rc::new(RefCell::new(Some(answer)));
                let later = answer.clone();
                let answered: Answer = Box::new(move |result| {
                    if let Some(answer) = later.borrow_mut().take() {
                        answer(result);
                    }
                });
                let Opened { app, beside, .. } = opened;
                let result = panes::opening_as(opening, || {
                    let (app, beside) = still_there(&opened.application, app, beside)?;
                    Opened { app, beside, ..opened }.open(Some(launch), shown, answered)
                });
                if let Err(e) = result
                    && let Some(answer) = answer.borrow_mut().take()
                {
                    answer(Err(e));
                }
            }
            Err(e) => answer(Err(e)),
        }
    });
    Ok(())
}

/// An application pane `insulr open app` asks for, and where it goes.
struct Opened {
    application: adw::Application,
    app: Rc<App>,
    view: String,
    beside: Option<gtk::Widget>,
    started: bool,
    place: cli::PanePlace,
    asked: cli::App,
    dir: Option<String>,
}

impl Opened {
    /// Opens it, its programs running on the machine `there` reaches when
    /// one is given, and says the pane with `shown`.
    fn open(self, there: Option<connection::Launch>, shown: Shown, answer: Answer) -> Result<(), String> {
        let Opened { application, app, view, beside, started, place, asked, dir } = self;
        let line = asked.command.as_ref().map(|words| editor::command_line(words));
        let made = |app: &Rc<App>| {
            let pane = app::new(&app.app_env(&view), Kind::App, line.as_deref(), dir.clone());
            app::set_there(&pane, there.clone());
            if line.is_some() {
                app::run(&pane, None);
            }
            if let Some(title) = &asked.title {
                panes::set_name(&pane, Some(title), &app.host());
            }
            pane
        };
        let pane = super::put_new(&application, &app, &view, beside.as_ref(), started, place, made)?;
        if !asked.wait {
            // For a script to go to or close.
            shown(&pane);
            answer(Ok(String::new()));
            return Ok(());
        }
        if !app::runs(&pane) {
            let program = asked.command.as_ref().and_then(|words| words.first()).cloned().unwrap_or_default();
            return Err(format!("{program} didn't start"));
        }
        shown(&pane);
        // The focus goes back to where it was run once it's over.
        let back = beside.map(|leaf| leaf.downgrade());
        when_closed(&pane, "the program", move |result| {
            if let Some(leaf) = back.and_then(|weak| weak.upgrade()).filter(|leaf| leaf.root().is_some()) {
                panes::focus(&leaf);
            }
            answer(result);
        });
        Ok(())
    }
}

/// How large a pane that opens at `place` of `beside` will be, about: what
/// a program's first window is sized for when the pane is out of sight.
fn size_beside(beside: Option<&gtk::Widget>, place: cli::Place) -> (i32, i32) {
    let size = beside.map(|leaf| (leaf.width(), leaf.height())).filter(|(w, h)| *w > 1 && *h > 1);
    let Some((width, height)) = size else { return app::UNSEEN_SIZE };
    match place {
        cli::Place::Split(Direction::Right | Direction::Left) => (width / 2, height),
        cli::Place::Split(Direction::Down | Direction::Up) => (width, height / 2),
        cli::Place::Tab | cli::Place::Window | cli::Place::SplitAuto => (width, height),
    }
}

/// The preferences of the profile whose pane `origin` names, else of the
/// profile the window used last shows, where the program's pane would
/// open.
pub fn settings_for(origin: &Origin) -> Option<Rc<RefCell<crate::settings::Settings>>> {
    if let Some((_, leaf)) = pane_from(&origin.from) {
        return settings_of(&leaf);
    }
    Some(Shared::get().last()?.current_profile().settings.clone())
}

/// Makes the pane for the windows of a program that connected by itself,
/// which `compositor` has, started where `origin` says: beside the pane
/// whose terminal started it, to the right unless `origin` names a place,
/// in that pane's workspace; in a tab of the window used last when it
/// names no pane that's still here. The pane takes the focus when the one
/// beside it has it, as when a command typed there opens a window, and
/// otherwise leaves it where it is, as it does for a program started by an
/// agent working in that terminal. What `origin` says of the focus goes
/// before both.
pub fn adopt(application: &adw::Application, origin: &Origin, compositor: &Compositor) -> Option<gtk::Widget> {
    let (app, beside) = match pane_from(&origin.from) {
        Some((app, leaf)) => (app, Some(leaf)),
        None => (last_window(application).ok()?, None),
    };
    let view = beside
        .as_ref()
        .and_then(panes::view_of)
        .or_else(|| app.current_view())
        .unwrap_or_else(|| host_key(&app.profile_id()));
    app.ensure_view(&view);
    let place = match (origin.place, &beside) {
        (Some(place), _) => panes::sided(place, beside.as_ref()),
        (None, Some(_)) => cli::Place::Split(Direction::Right),
        (None, None) => cli::Place::Tab,
    };
    let had_focus = app.active_leaf();
    let working = match &origin.from {
        From::Terminal(terminal) => {
            crate::agents::state_of(terminal).is_some_and(|state| state.state == insulr_core::agents::WORKING)
        }
        From::Pane(_) => false,
    };
    let focus = match (origin.focus, &beside) {
        (Some(focus), _) => focus,
        (None, Some(leaf)) => !working && (had_focus.as_ref() == Some(leaf) || !matches!(place, cli::Place::Split(_))),
        (None, None) => true,
    };
    let size = size_beside(beside.as_ref(), place);
    let pane = app::adopted(&app.app_env(&view), compositor, &origin.command, size, focus);
    if let Some(title) = &origin.title {
        panes::set_name(&pane, Some(title), &app.host());
    }
    match place {
        cli::Place::Window => {
            let new = App::new(application, &app.profile_id(), app.layout_for(&app.profile_id()));
            if !new.views.borrow().contains_key(&view) {
                new.make_view(&view);
            }
            new.add_tab(&view, &pane);
            new.present_new(&view);
        }
        cli::Place::Split(dir) if let Some(leaf) = &beside => {
            panes::split(leaf, &pane, dir);
            if let Some(had) = had_focus.filter(|_| !focus) {
                panes::focus(&had);
            }
        }
        cli::Place::Split(_) | cli::Place::SplitAuto | cli::Place::Tab => {
            let opening = panes::Opening { keeps_focus: !focus, ..panes::Opening::default() };
            panes::opening_as(opening, || app.add_tab(&view, &pane));
        }
    }
    let beside = beside.is_some() && matches!(place, cli::Place::Split(_));
    notes::tell(notes::Note::ProgramsInPanes, Some(&pane), &notes::opened_pane(&origin.command, beside));
    Some(pane)
}
