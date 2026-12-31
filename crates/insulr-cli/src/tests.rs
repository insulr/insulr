use insulr_core::asked::*;

use super::*;
use crate::cli::{Cmd, EnvCmd, OpenArgs, ProfileCmd, TerminalArgs, TerminalCmd, WorkspaceCmd};

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}

fn parsed(line: &str) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("insulr").chain(line.split_whitespace()))
}

/// What the window is asked for `line`, or what's wrong with it.
fn asked(line: &str) -> Result<Asked, String> {
    asked_from(parsed(line).map_err(|e| e.to_string())?)
}

fn asked_from(cli: Cli) -> Result<Asked, String> {
    if cli.subcommand.as_ref().is_some_and(|c| !c.is_the_windows()) {
        return Err("insulrd answers this".into());
    }
    cli.asked().expect("the window answers this")
}

fn open(line: &str) -> Open {
    match asked(line).unwrap() {
        Asked::Open(open) => open,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_host_has_a_name() {
    let empty: [&[&str]; 2] =
        [&["insulr", "--host", "", "terminal", "list"], &["insulr", "--host=", "terminal", "list"]];
    for args in empty {
        let args = crate::host::after_the_command(args.iter().map(std::ffi::OsString::from).collect());
        let e = Cli::try_parse_from(&args).unwrap_err();
        assert_eq!(e.kind(), clap::error::ErrorKind::InvalidValue, "{args:?}");
    }
    assert_eq!(parsed("terminal list --host devbox").unwrap().host.as_deref(), Some("devbox"));
}

#[test]
fn a_mistyped_command_says_what_was_meant() {
    assert_eq!(distance("pnae", "pane"), 2);
    assert!(unknown("pnae").unwrap().contains("did you mean pane?"));
    assert!(unknown("workspaces").unwrap().contains("did you mean workspace?"));
    assert!(unknown("frobnicate").unwrap().contains("insulr -- COMMAND"));
    for known in ["open", "help", "workspace", "terminal"] {
        assert_eq!(unknown(known), None, "{known}");
    }
}

#[test]
fn commands_are_well_formed() {
    Cli::command().debug_assert();
}

/// Every command is a noun with verbs under it, but `open`, which takes
/// a kind of pane.
#[test]
fn commands_are_nouns_with_verbs() {
    let command = Cli::command();
    let leaves: Vec<&str> = ["daemon", "script", "agent", "browser", "debug"].into();
    for noun in command.get_subcommands().filter(|c| !c.is_hide_set()) {
        assert!(noun.has_subcommands(), "{} has no commands under it", noun.get_name());
        let listed = noun.find_subcommand("list").is_some();
        assert!(listed || leaves.contains(&noun.get_name()) || noun.get_name() == "open", "{}", noun.get_name());
    }
}

#[test]
fn alone_it_opens_insulr() {
    assert_eq!(asked("").unwrap(), Asked::Activate);
    assert_eq!(Asked::Activate.to_args(), Vec::<String>::new());
    assert!(parsed("spilt down").is_err(), "an unknown word is a mistake, not a command to run");
}

#[test]
fn what_the_window_is_asked_goes_across_as_it_is() {
    // through insulrd, as JSON
    let split = asked("open terminal --split down --name logs -- tail -f log.txt").unwrap();
    assert_eq!(serde_json::from_value::<Asked>(serde_json::to_value(&split).unwrap()).unwrap(), split);
    // and to insulr-app, for what it does where insulr runs
    let here = asked("open app --here -- weston-terminal").unwrap();
    assert_eq!(Asked::from_args(&here.to_args()).unwrap(), here);
    assert_eq!(Asked::from_args(&[]).unwrap(), Asked::Activate);
    assert!(Asked::from_args(&args("split down")).is_err());
}

#[test]
fn terminals_open_where_asked() {
    let tab = open("-w /tmp -- htop -d 5");
    assert_eq!((tab.place, tab.dir.as_deref()), (PanePlace::Open(Place::Tab), Some("/tmp")));
    assert_eq!(tab.command, Some(args("htop -d 5")));
    let split = open("open terminal --split down --name logs --workspace=app1 -e tail -f log.txt");
    assert_eq!(split.place, PanePlace::Open(Place::Split(Direction::Down)));
    assert_eq!((split.title.as_deref(), split.workspace.as_deref()), (Some("logs"), Some("app1")));
    assert_eq!(split.command, Some(args("tail -f log.txt")));
    assert_eq!(open("open terminal --window").place, PanePlace::Open(Place::Window));
    assert_eq!(open("open terminal --tab").command, None);
    assert_eq!(open("open terminal").place, PanePlace::Open(Place::Split(Direction::Right)));
    assert_eq!(open("open terminal --split right --pane 7").pane.as_deref(), Some("7"));
    assert_eq!(open("open terminal --split auto -- htop").place, PanePlace::Open(Place::SplitAuto));
    assert_eq!(open("open terminal --stack -- htop").place, PanePlace::Stack);
    assert_eq!(open("open terminal --child-tab").place, PanePlace::Child);
    assert!(!split.wait);
    for bad in ["open terminal --tab --window", "open terminal --split", "open terminal --split sideways"] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_terminal_can_be_waited_for() {
    let split = open("open terminal --split down --wait -- make test");
    assert_eq!(
        (split.place, split.wait, split.command),
        (PanePlace::Open(Place::Split(Direction::Down)), true, Some(args("make test")))
    );
    assert!(open("--wait -w /tmp -- cargo build").wait);
    let own = open("open terminal --tab -- ./run --wait");
    assert_eq!((own.wait, own.command), (false, Some(args("./run --wait"))));
    assert!(asked("open terminal --window --wait").is_err(), "there's nothing to wait for");
}

#[test]
fn a_named_command_needs_no_double_dash() {
    let tab = open("open terminal --tab --name logs npm run dev");
    assert_eq!((tab.title.as_deref(), tab.command), (Some("logs"), Some(args("npm run dev"))));
    assert_eq!(open("open terminal --split down htop").command, Some(args("htop")));
}

#[test]
fn a_command_line_is_split_as_a_shell_would() {
    let cli = Cli::try_parse_from(["insulr", "-e", "npm run 'dev server'"]).unwrap();
    let Asked::Open(one) = asked_from(cli).unwrap() else { panic!() };
    assert_eq!(one.command, Some(vec!["npm".into(), "run".into(), "dev server".into()]));
    let cli = Cli::try_parse_from(["insulr", "open", "terminal", "-x", "vim", "-O", "a", "b"]).unwrap();
    let Asked::Open(words) = asked_from(cli).unwrap() else { panic!() };
    assert_eq!(words.command, Some(args("vim -O a b")));
}

#[test]
fn panes_are_listed_gone_to_and_closed() {
    assert_eq!(asked("workspace archive app1").unwrap(), Asked::Archive("app1".into()));
    assert_eq!(asked("workspace unarchive work/app1").unwrap(), Asked::Unarchive("work/app1".into()));
    assert_eq!(asked("pane").unwrap(), Asked::Panes { json: false, usage: false, cursor: None });
    assert_eq!(asked("pane list --usage --json").unwrap(), Asked::Panes { json: true, usage: true, cursor: None });
    assert_eq!(asked("pane --json").unwrap(), Asked::Panes { json: true, usage: false, cursor: None });
    assert_eq!(
        asked("pane list --json --cursor").unwrap(),
        Asked::Panes { json: true, usage: false, cursor: Some(String::new()) }
    );
    assert_eq!(asked("pane focus").unwrap(), Asked::Focus(None));
    assert_eq!(asked("pane focus --pane 9a3f00112233aabb").unwrap(), Asked::Focus(Some("9a3f00112233aabb".into())));
    assert_eq!(asked("pane focus 7").unwrap(), Asked::Focus(Some("7".into())));
    assert!(asked("pane focus 7 --pane 8").is_err());
    assert_eq!(asked("pane output 7").unwrap(), Asked::Output(Some("7".into())));
    assert_eq!(asked("pane reconnect 7").unwrap(), Asked::Reconnect { pane: Some("7".into()), stop: false });
    assert_eq!(asked("pane reconnect --stop").unwrap(), Asked::Reconnect { pane: None, stop: true });
    assert_eq!(
        asked("pane close 12 --yes").unwrap(),
        Asked::Close { pane: Some("12".into()), yes: true, whole: false, within_ms: None }
    );
    assert_eq!(
        asked("pane close --pane 12 --yes").unwrap(),
        Asked::Close { pane: Some("12".into()), yes: true, whole: false, within_ms: None }
    );
    assert_eq!(
        asked("pane close --whole").unwrap(),
        Asked::Close { pane: None, yes: false, whole: true, within_ms: None }
    );
    assert_eq!(
        asked("pane close --timeout 1.5").unwrap(),
        Asked::Close { pane: None, yes: false, whole: false, within_ms: Some(1500) }
    );
    assert!(asked("pane close --yes --timeout 5").is_err());
    assert_eq!(
        asked("pane close --opened-by 9a3f00112233aabb").unwrap(),
        Asked::CloseOpened { opener: Some("9a3f00112233aabb".into()), all: false, yes: false, within_ms: None }
    );
    assert_eq!(
        asked("pane close --opened-by 3 --yes").unwrap(),
        Asked::CloseOpened { opener: Some("3".into()), all: false, yes: true, within_ms: None }
    );
    assert_eq!(
        asked("pane close --opened-by=3 --timeout 2").unwrap(),
        Asked::CloseOpened { opener: Some("3".into()), all: false, yes: false, within_ms: Some(2000) }
    );
    // Without a pane, those that the pane it's run in opened.
    assert_eq!(
        asked("pane close --opened-by").unwrap(),
        Asked::CloseOpened { opener: None, all: false, yes: false, within_ms: None }
    );
    assert_eq!(
        asked("pane close --opened-by --all --yes").unwrap(),
        Asked::CloseOpened { opener: None, all: true, yes: true, within_ms: None }
    );
    // It names the panes it closes by what opened them, not one pane.
    assert!(asked("pane close --opened-by 3 --pane 4").is_err());
    assert!(asked("pane close --opened-by 3 --whole").is_err());
    assert!(asked("pane close --all").is_err());
    assert_eq!(asked("action").unwrap(), Asked::Actions { json: false, all: false });
    assert_eq!(asked("action list").unwrap(), Asked::Actions { json: false, all: false });
    assert_eq!(asked("action --json").unwrap(), Asked::Actions { json: true, all: false });
    assert_eq!(asked("action list --all --json").unwrap(), Asked::Actions { json: true, all: true });
    let run = |action: &str, n, pane: Option<&str>| Asked::Run {
        action: action.into(),
        n,
        pane: pane.map(String::from),
        yes: false,
        within_ms: None,
    };
    assert_eq!(asked("action run next-tab").unwrap(), run("next-tab", None, None));
    assert_eq!(asked("action run go-to-tab 3").unwrap(), run("go-to-tab", Some(3), None));
    assert_eq!(asked("action run maximize-pane --pane 7").unwrap(), run("maximize-pane", None, Some("7")));
    let quit = |yes, within_ms| Asked::Run { action: "quit".into(), n: None, pane: None, yes, within_ms };
    assert_eq!(asked("action run quit --yes").unwrap(), quit(true, None));
    assert_eq!(asked("action run quit --timeout 0").unwrap(), quit(false, Some(0)));
    assert_eq!(asked("tab list --json").unwrap(), Asked::Tabs { json: true });
    assert_eq!(asked("tab").unwrap(), Asked::Tabs { json: false });
    assert_eq!(asked("window").unwrap(), Asked::Windows { json: false });
    assert_eq!(asked("window list --json").unwrap(), Asked::Windows { json: true });
    assert_eq!(asked("window toggle").unwrap(), Asked::ToggleWindow);
    for bad in [
        "pane list --all",
        "pane focus 12 13",
        "pane close a b",
        "action next-tab",
        "action run go-to-tab x",
        "tab list a",
        "workspace archive",
        "workspace archive a b",
        "pane --json focus",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn layouts_are_applied_and_saved() {
    let layout = |line: &str| match asked(line) {
        Ok(Asked::Layout(asked)) => asked,
        other => panic!("{other:?}"),
    };
    let apply = layout("layout apply dev --workspace app1");
    assert_eq!((apply.verb, apply.name.as_str(), apply.workspace.as_deref()), (LayoutVerb::Apply, "dev", Some("app1")));
    assert_eq!(layout("layout save dev --pane 3").pane.as_deref(), Some("3"));
    let startup = layout("layout startup save --workspace app1");
    assert_eq!((startup.verb, startup.workspace.as_deref()), (LayoutVerb::StartupSave, Some("app1")));
    assert_eq!(layout("layout startup open").verb, LayoutVerb::StartupOpen);
    assert_eq!(layout("layout startup delete").verb, LayoutVerb::StartupRemove);
    // the list is read where the layouts are
    assert!(!parsed("layout").unwrap().subcommand.unwrap().is_the_windows());
    assert!(!parsed("layout list --json").unwrap().subcommand.unwrap().is_the_windows());
    for bad in [
        "layout apply",
        "layout save a b",
        "layout save dev --workspace app1",
        "layout drop dev",
        "layout list x",
        "layout startup",
        "layout startup save dev",
        "layout startup remove",
        "layout apply dev --pane 3",
    ] {
        assert!(parsed(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_page_or_a_file_opens_in_a_new_pane_unless_one_is_reused() {
    let pane = |line: &str| match asked(line).unwrap() {
        Asked::OpenPane(open) => open,
        other => panic!("{other:?}"),
    };
    let browser = pane("open browser :5173");
    assert_eq!((browser.place, browser.kind.as_str(), browser.arg.as_deref()), (None, "browser", Some(":5173")));
    assert_eq!(pane("open browser").arg, None);
    let browse = |url: &str, pane: Option<&str>, into: Option<&str>, replace: bool| Asked::Browse {
        url: url.into(),
        pane: pane.map(String::from),
        into: into.map(String::from),
        replace,
        xdg_open: None,
    };
    assert_eq!(asked("open browser --reuse :5173").unwrap(), browse(":5173", None, None, false));
    assert_eq!(asked("open browser --reuse=2 example.com").unwrap(), browse("example.com", None, Some("2"), false));
    assert_eq!(
        asked("open browser --reuse --pane 3 example.com").unwrap(),
        browse("example.com", Some("3"), None, false)
    );
    // in place of the page shown, there or in that pane
    assert_eq!(asked("open browser --reuse --replace :5173").unwrap(), browse(":5173", None, None, true));
    assert_eq!(asked("open browser --replace --reuse=2 a.test").unwrap(), browse("a.test", None, Some("2"), true));
    // as Insulr's xdg-open asks, naming what ran it when it can
    assert_eq!(
        asked("open browser --reuse --xdg-open=gh https://github.com/login").unwrap(),
        Asked::Browse {
            url: "https://github.com/login".into(),
            pane: None,
            into: None,
            replace: false,
            xdg_open: Some("gh".into())
        }
    );
    assert_eq!(
        asked("open browser --reuse --xdg-open https://a.test/").unwrap(),
        Asked::Browse {
            url: "https://a.test/".into(),
            pane: None,
            into: None,
            replace: false,
            xdg_open: Some(String::new())
        }
    );
    // as it asks for a link clicked in a terminal
    assert_eq!(
        asked("open link --clicked-in=42 ./notes.md").unwrap(),
        Asked::Link { link: "./notes.md".into(), clicked_in: 42 }
    );
    let viewer = pane("open viewer --split down README.md --pane 3 -t Docs");
    assert_eq!(viewer.place, Some(PanePlace::Open(Place::Split(Direction::Down))));
    assert_eq!((viewer.pane.as_deref(), viewer.title.as_deref()), (Some("3"), Some("Docs")));
    assert_eq!(pane("open viewer").arg, None);
    assert_eq!(
        asked("open viewer --reuse notes.md").unwrap(),
        Asked::View { file: Some("notes.md".into()), pane: None, into: None }
    );
    assert_eq!(
        asked("open viewer --reuse=4 notes.md").unwrap(),
        Asked::View { file: Some("notes.md".into()), pane: None, into: Some("4".into()) }
    );
    for bad in [
        "open browser a b",
        "open browser --reuse",
        "open browser --reuse --tab :5173",
        "open browser --reuse=2 --pane 3 :5173",
        "open browser --xdg-open :5173",
        "open browser --replace :5173",
        "open browser --replace --tab :5173",
        "open viewer --reuse",
        "open viewer --reuse --split down a.md",
        "open viewer --reuse -t Docs a.md",
        "open viewer --reuse a.md b.md",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn files_are_edited_in_a_new_pane_unless_one_is_reused() {
    let pane = |line: &str| match asked(line).unwrap() {
        Asked::OpenPane(open) => open,
        other => panic!("{other:?}"),
    };
    let edit = |line: &str| match asked(line).unwrap() {
        Asked::Edit(edit) => edit,
        other => panic!("{other:?}"),
    };
    assert_eq!(pane("open editor src/main.rs:42").arg.as_deref(), Some("src/main.rs:42"));
    assert_eq!(pane("open editor +42 src/main.rs").arg.as_deref(), Some("src/main.rs:42"));
    assert_eq!(pane("open editor --stack").place, Some(PanePlace::Stack));
    assert_eq!(pane("open editor").arg, None);
    assert_eq!(
        edit("open editor --reuse src/main.rs:42"),
        Edit { file: "src/main.rs:42".into(), line: None, wait: false, reuse: true, pane: None, into: None }
    );
    assert_eq!(
        edit("open editor --reuse --wait +3 COMMIT_EDITMSG"),
        Edit { file: "COMMIT_EDITMSG".into(), line: Some(3), wait: true, reuse: true, pane: None, into: None }
    );
    assert_eq!(
        edit("open editor --wait COMMIT_EDITMSG"),
        Edit { file: "COMMIT_EDITMSG".into(), line: None, wait: true, reuse: false, pane: None, into: None }
    );
    assert_eq!(edit("open editor --reuse=5 a.rs").into.as_deref(), Some("5"));
    for bad in [
        "open editor a b",
        "open editor +x a",
        "open editor +3",
        "open editor --now a",
        "open editor --wait",
        "open editor --reuse",
        "open editor --wait --tab a",
        "open editor --reuse --split down a",
        "open editor --reuse=5 --wait a",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn programs_run_in_application_panes() {
    let app = |line: &str| match asked(line).unwrap() {
        Asked::App(app) => app,
        other => panic!("{other:?}"),
    };
    let plain = app("open app -- gitg --all");
    assert_eq!((plain.place, plain.command.clone()), (None, Some(args("gitg --all"))));
    assert!(!plain.wait && !plain.here && !plain.env);
    let split = app("open app --split down --wait -w /tmp --name Diff -- meld a b");
    assert_eq!(split.place, Some(PanePlace::Open(Place::Split(Direction::Down))));
    assert_eq!((split.dir.as_deref(), split.title.as_deref()), (Some("/tmp"), Some("Diff")));
    assert_eq!((split.wait, split.command), (true, Some(args("meld a b"))));
    assert_eq!(app("open app --tab --workspace=app1 -- firefox").workspace.as_deref(), Some("app1"));
    assert_eq!(app("open app --pane 4 -- gitg").pane.as_deref(), Some("4"));
    assert_eq!(app("open app --split auto -- gitg").place, Some(PanePlace::Open(Place::SplitAuto)));
    assert_eq!(app("open app --stack -- gitg").place, Some(PanePlace::Stack));
    let here = app("open app --window --here -- cargo run");
    assert_eq!((here.here, here.place), (true, Some(PanePlace::Open(Place::Window))));
    // an option after the program is the program's
    let own = app("open app --here -- python3 plot.py --wait");
    assert_eq!((own.wait, own.command), (false, Some(args("python3 plot.py --wait"))));
    assert!(app("open app --env").env);
    // on the machine a connection reaches, where its launcher lists what's there
    let there = app("open app --connection devbox -w /srv --wait -- gitg");
    assert_eq!((there.connection.as_deref(), there.dir.as_deref(), there.wait), (Some("devbox"), Some("/srv"), true));
    assert_eq!(app("open app --connection devbox --tab").command, None);
    assert_eq!(plain.connection, None);
    // without a program, its launcher
    let launcher = match asked("open app --tab").unwrap() {
        Asked::OpenPane(open) => open,
        other => panic!("{other:?}"),
    };
    assert_eq!((launcher.kind.as_str(), launcher.place), ("app", Some(PanePlace::Open(Place::Tab))));
    for bad in [
        "open app gitg",
        "open app --env -- gitg",
        "open app --env --here",
        "open app --tab --env",
        "open app --env -t Plot",
        "open app --wait",
        "open app --here",
        "open app --wait --here -- gitg",
        "open app --here --workspace w -- gitg",
        "open app --here --connection devbox -- gitg",
        "open app --env --connection devbox",
        "open app --connection -- gitg",
        "open app --here --stack -- gitg",
        "open app --split -- gitg",
        "open app --split sideways -- gitg",
        "open app --tab --split down -- gitg",
        "open app --now -- gitg",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn places_go_by_name() {
    for place in
        [Place::Tab, Place::Window, Place::Split(Direction::Up), Place::Split(Direction::Right), Place::SplitAuto]
    {
        assert_eq!(Place::named(place.name()), Some(place));
    }
    assert_eq!(Place::named("sideways"), None);
}

#[test]
fn browser_panes_are_read_and_used() {
    let browsing = |line: &str| match asked(line).unwrap() {
        Asked::Browser(browsing) => browsing,
        other => panic!("{other:?}"),
    };
    assert_eq!(browsing("browser read"), Browsing { pane: None, verb: BrowserVerb::Read });
    assert_eq!(browsing("browser --pane 4 snapshot").pane.as_deref(), Some("4"));
    assert_eq!(browsing("browser click e3 --pane=2").pane.as_deref(), Some("2"));
    assert_eq!(browsing("browser click e3").verb, BrowserVerb::Click("e3".into()));
    assert_eq!(browsing("browser fill e5 hello there").verb, BrowserVerb::Fill("e5".into(), "hello there".into()));
    assert_eq!(browsing("browser fill e5 hello --pane 2").pane.as_deref(), Some("2"));
    assert_eq!(browsing("browser eval document.title").verb, BrowserVerb::Eval("document.title".into()));
    assert_eq!(browsing("browser fill e5 -- -5 apples").verb, BrowserVerb::Fill("e5".into(), "-5 apples".into()));
    assert_eq!(
        browsing("browser screenshot --full shot.png").verb,
        BrowserVerb::Screenshot { file: Some("shot.png".into()), full: true }
    );
    assert_eq!(browsing("browser console --clear").verb, BrowserVerb::Console { clear: true });
    for bad in ["browser", "browser read now", "browser click", "browser go", "browser read --full", "browser --x read"]
    {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn agents_ask_for_panes_and_take_pictures_of_them() {
    assert_eq!(asked("pane request-access").unwrap(), Asked::RequestAccess { pane: None, timeout_ms: None });
    assert_eq!(
        asked("pane request-access --pane 4 --timeout 1m").unwrap(),
        Asked::RequestAccess { pane: Some("4".into()), timeout_ms: Some(60_000) }
    );
    assert_eq!(
        asked("pane request-access --timeout 0").unwrap(),
        Asked::RequestAccess { pane: None, timeout_ms: Some(0) }
    );
    let shot = |line: &str| match asked(line).unwrap() {
        Asked::Screenshot(shot) => shot,
        other => panic!("{other:?}"),
    };
    assert_eq!(shot("pane screenshot"), Screenshot { tab: false, panes: Vec::new(), show: false, file: None });
    assert_eq!(
        shot("pane screenshot --pane 4 --pane a1 --show two.png"),
        Screenshot { tab: false, panes: vec!["4".into(), "a1".into()], show: true, file: Some("two.png".into()) }
    );
    assert_eq!(
        shot("tab screenshot --pane 3"),
        Screenshot { tab: true, panes: vec!["3".into()], show: false, file: None }
    );
    assert_eq!(Asked::Screenshot(shot("tab screenshot shot.png")).paths(), ["shot.png"]);
    for bad in [
        "pane request-access --timeout soon",
        "pane request-access 4",
        "tab screenshot --pane 3 --pane 4",
        "pane screenshot a.png b.png",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn panes_of_any_kind_open_anywhere() {
    let open = |line: &str| match asked(line).unwrap() {
        Asked::OpenPane(open) => open,
        other => panic!("{other:?}"),
    };
    assert_eq!(open("open browser --split auto").place, Some(PanePlace::Open(Place::SplitAuto)));
    assert_eq!(open("open local --stack").kind, "local");
    assert_eq!(open("open browser --child-tab").place, Some(PanePlace::Child));
    assert_eq!(open("open viewer --sibling-tab").place, Some(PanePlace::Sibling));
    assert_eq!(open("open type Lazygit --peek").place, Some(PanePlace::Peek));
    let tab = open("open connection devbox --tab --workspace=app1 -w /tmp");
    assert_eq!((tab.place, tab.workspace.as_deref()), (Some(PanePlace::Open(Place::Tab)), Some("app1")));
    assert_eq!(
        (tab.kind.as_str(), tab.arg.as_deref(), tab.dir.as_deref()),
        ("connection", Some("devbox"), Some("/tmp"))
    );
    assert_eq!(open("open connection").arg, None);
    let typed = open("open type Lazygit --split down");
    assert_eq!((typed.kind.as_str(), typed.arg.as_deref()), ("type", Some("Lazygit")));
    for bad in ["open", "open tab", "open local htop", "open type", "open browser --stack --tab", "open --now app"] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn panes_and_tabs_are_named_colored_and_moved() {
    let naming = |line: &str| match asked(line).unwrap() {
        Asked::Rename(naming) | Asked::Color(naming) => naming,
        other => panic!("{other:?}"),
    };
    assert_eq!(naming("pane rename build logs"), Naming { tab: false, pane: None, value: Some("build logs".into()) });
    assert_eq!(naming("tab rename --pane 4 --clear"), Naming { tab: true, pane: Some("4".into()), value: None });
    assert_eq!(naming("pane rename --clear"), Naming { tab: false, pane: None, value: None });
    // Taking the name away is asked for, not what a forgotten name does.
    assert!(asked("pane rename").is_err());
    assert!(asked("tab rename --pane 4").is_err());
    assert!(asked("pane rename logs --clear").is_err());
    assert_eq!(naming("tab color blue"), Naming { tab: true, pane: None, value: Some("blue".into()) });
    assert_eq!(naming("pane color teal"), Naming { tab: false, pane: None, value: Some("teal".into()) });
    assert_eq!(naming("tab color --pane 4 --clear"), Naming { tab: true, pane: Some("4".into()), value: None });
    assert_eq!(naming("pane color --clear"), Naming { tab: false, pane: None, value: None });
    assert!(asked("pane color").is_err());
    assert!(asked("tab color --pane 4").is_err());
    assert!(asked("pane color teal --clear").is_err());
    assert!(asked("pane color blue red").is_err());
    assert!(asked("pane rename --tab x").is_err());
    let moving = |line: &str| match asked(line).unwrap() {
        Asked::Move(moving) => moving,
        other => panic!("{other:?}"),
    };
    assert_eq!(moving("pane move tab").to, MoveTo::Tab(None));
    assert_eq!(
        moving("pane move --pane 3 tab 5"),
        Moving { pane: Some("3".into()), whole: false, tab: false, to: MoveTo::Tab(Some("5".into())) }
    );
    assert_eq!(
        moving("pane move --whole window"),
        Moving { pane: None, whole: true, tab: false, to: MoveTo::Window(None) }
    );
    assert_eq!(
        moving("tab move window 2"),
        Moving { pane: None, whole: false, tab: true, to: MoveTo::Window(Some(2)) }
    );
    assert_eq!(moving("tab move --pane 3 window").to, MoveTo::Window(None));
    assert_eq!(
        asked("pane change-to --pane 3 editor").unwrap(),
        Asked::Change { pane: Some("3".into()), kind: "editor".into() }
    );
    assert_eq!(
        asked("tab arrange").unwrap(),
        Asked::Arrange(Arranging { pane: None, name: None, main: None, share: None, mains: None, columns: None })
    );
    assert_eq!(
        asked("tab arrange --pane 3 main-stack --main right --share 60 --mains 2").unwrap(),
        Asked::Arrange(Arranging {
            pane: Some("3".into()),
            name: Some("main-stack".into()),
            main: Some("right".into()),
            share: Some(60),
            mains: Some(2),
            columns: None,
        })
    );
    assert_eq!(
        asked("tab arrange grid --columns 3").unwrap(),
        Asked::Arrange(Arranging {
            pane: None,
            name: Some("grid".into()),
            main: None,
            share: None,
            mains: None,
            columns: Some(3),
        })
    );
    assert!(asked("tab arrange grid --columns 9").is_err());
    assert!(asked("tab arrange grid --share 95").is_err());
    assert!(asked("tab arrange deck --mains 0").is_err());
    assert_eq!(asked("pane resize left 3").unwrap(), Asked::Resize { pane: None, side: Direction::Left, steps: 3 });
    assert_eq!(asked("pane resize up").unwrap(), Asked::Resize { pane: None, side: Direction::Up, steps: 1 });
    for bad in [
        "pane change-to",
        "pane change-to a b",
        "pane resize",
        "pane resize sideways",
        "pane resize up x",
        "tab move tab",
        "tab move window x",
        "tab move",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
    assert_eq!(moving("pane move left 9").to, MoveTo::Beside(Direction::Left, "9".into()));
    assert_eq!(moving("pane move stack 9").to, MoveTo::Stack("9".into()));
    assert_eq!(moving("pane move swap 9").to, MoveTo::Swap("9".into()));
    for bad in ["pane move", "pane move left", "pane move window 3", "pane move sideways 3", "pane move tab 3 4"] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn workspaces_queues_notifications_and_preferences() {
    assert_eq!(asked("workspace show app1").unwrap(), Asked::Show { view: Some("app1".into()), profile: None });
    assert_eq!(
        asked("workspace show host --profile work").unwrap(),
        Asked::Show { view: Some("host".into()), profile: Some("work".into()) }
    );
    assert_eq!(asked("profile show work").unwrap(), Asked::Show { view: None, profile: Some("work".into()) });
    assert!(asked("workspace show").is_err() && asked("workspace show a b").is_err());
    assert_eq!(
        asked("terminal paste --pane 2 a.png b.txt").unwrap(),
        Asked::Paste { pane: Some("2".into()), files: args("a.png b.txt") }
    );
    assert!(asked("terminal paste").is_err());
    assert_eq!(asked("queue").unwrap(), Asked::Queue(QueueAsk::List { json: false }));
    assert_eq!(asked("queue --json").unwrap(), Asked::Queue(QueueAsk::List { json: true }));
    assert_eq!(asked("queue aside --pane 3").unwrap(), Asked::Queue(QueueAsk::Aside(Some("3".into()))));
    assert_eq!(asked("queue later").unwrap(), Asked::Queue(QueueAsk::Later(None)));
    assert_eq!(asked("notification").unwrap(), Asked::History(HistoryAsk::List { json: false }));
    assert_eq!(asked("notification mark-read").unwrap(), Asked::History(HistoryAsk::Read(None)));
    assert_eq!(asked("notification delete 12").unwrap(), Asked::History(HistoryAsk::Remove(12)));
    for bad in [
        "queue now",
        "queue aside 3",
        "queue --json later",
        "notification mark-read x",
        "notification delete",
        "notification remove 12",
        "notification all",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
    let preferences = |line: &str| match asked(line).unwrap() {
        Asked::Settings(settings) => settings,
        other => panic!("{other:?}"),
    };
    assert_eq!(preferences("preferences"), SettingsAsk { profile: None, app: false, verb: SettingsVerb::Show });
    assert_eq!(
        preferences("preferences set font Monospace 12 --profile work"),
        SettingsAsk {
            profile: Some("work".into()),
            app: false,
            verb: SettingsVerb::Set("font".into(), "Monospace 12".into())
        }
    );
    assert_eq!(preferences("preferences get --app usage_seconds").verb, SettingsVerb::Get("usage_seconds".into()));
    assert_eq!(
        preferences("preferences set paste_tab_spaces -1").verb,
        SettingsVerb::Set("paste_tab_spaces".into(), "-1".into())
    );
    assert!(preferences("preferences --app set toured true").app);
    assert_eq!(preferences("preferences --profile work get font").profile, Some("work".into()));
    for bad in [
        "preferences get",
        "preferences --app --profile x",
        "preferences --app set font x --profile y",
        "preferences set font",
        "preferences drop font",
    ] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

#[test]
fn mistakes_are_said() {
    for bad in ["open terminal --split sideways", "tab --color red", "open terminal -w", "-e", "--version open"] {
        assert!(asked(bad).is_err(), "{bad}");
    }
}

/// What insulrd answers is never handed to the window.
#[test]
fn insulrd_answers_the_rest() {
    for line in [
        "terminal",
        "terminal list --json",
        "terminal read --pane 3",
        "terminal send --pane 3 hi",
        "terminal wait --pane 3 --exit",
        "terminal log --pane 3",
        "terminal attach a1",
        "terminal kill --pane a1",
        "event",
        "event --follow",
        "event list --follow",
        "event wait terminal.bell",
        "workspace",
        "workspace list --archived",
        "workspace create app1 --directory /src",
        "workspace shell app1 -- make",
        "profile",
        "profile create Work",
        "env",
        "connection",
        "layout",
        "agent guide",
        "agent state done",
        "daemon install",
        "daemon start",
        "daemon restart",
        "script usage-reporter --machine",
        "script link",
        "host",
        "host list --json",
        "host connect me@build.example.org --name build",
        "host open devbox",
        "host disconnect build",
        "host install devbox",
        "host forget build",
        "terminal attach a1 --host devbox --take EDITOR --take GIT_* --directory /src -- htop",
    ] {
        let cli = parsed(line).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert!(!cli.subcommand.unwrap().is_the_windows(), "{line}");
    }
}

/// `--host` goes after any command, and before it, where it's moved
/// behind the command first.
#[test]
fn a_host_goes_with_any_command() {
    let host = |line: &str| {
        let args = std::iter::once("insulr").chain(line.split_whitespace()).map(std::ffi::OsString::from).collect();
        let cli = Cli::try_parse_from(crate::host::after_the_command(args)).unwrap_or_else(|e| panic!("{line}: {e}"));
        cli.host
    };
    for line in [
        "terminal list --host devbox",
        "--host devbox terminal list",
        "--host=devbox terminal read --pane t1",
        "terminal attach t1 --host devbox -- bash -l",
        "--host devbox terminal attach t1 -- bash -l",
        "pane list --host devbox --json",
        "open terminal --host devbox -- make",
        "--host devbox",
        "workspace create app1 --host devbox",
        "--host devbox open terminal echo hi",
        "--host devbox open terminal --tab echo hi",
        "--host devbox terminal attach t1 bash",
        "--host devbox -e echo hi",
        "--host devbox --workspace app1 -- echo hi",
    ] {
        assert_eq!(host(line).as_deref(), Some("devbox"), "{line}");
    }
    assert_eq!(host("terminal list"), None);
    // what follows -- is the command's own
    assert_eq!(host("terminal attach t1 -- ssh --host other"), None);
    let Some(Cmd::Terminal(terminal)) =
        parsed("terminal attach t1 --host devbox -- ssh --host other").unwrap().subcommand
    else {
        panic!()
    };
    let Some(TerminalCmd::Attach(attach)) = terminal.command else { panic!() };
    assert_eq!(attach.command, ["ssh", "--host", "other"]);
    let args = ["insulr", "--host", "devbox", "terminal", "attach", "t1", "bash", "-l"].map(std::ffi::OsString::from);
    let cli = Cli::try_parse_from(crate::host::after_the_command(args.into())).unwrap();
    let Some(Cmd::Terminal(TerminalArgs { command: Some(TerminalCmd::Attach(attach)), .. })) = cli.subcommand else {
        panic!()
    };
    assert_eq!(attach.command, ["bash", "-l"]);
}

#[test]
fn profiles_and_variables_change_one_at_a_time() {
    let Some(Cmd::Profile(profile)) = parsed("profile rename work Office").unwrap().subcommand else { panic!() };
    assert!(matches!(profile.command, Some(ProfileCmd::Rename { .. })));
    assert!(parsed("profile rename work").is_err());
    assert!(parsed("profile create a b").is_err());
    let Some(Cmd::Env(env)) = parsed("env create GH_TOKEN --command gh --workspace app1").unwrap().subcommand else {
        panic!()
    };
    let Some(EnvCmd::Create { var, workspace, value, secret, command, off }) = env.command else { panic!() };
    assert_eq!(
        (var.as_str(), workspace.workspace.as_deref(), value, secret, command.as_deref(), off),
        ("GH_TOKEN", Some("app1"), None, false, Some("gh"), false)
    );
    let Some(Cmd::Env(env)) = parsed("env create RUST_LOG --value debug").unwrap().subcommand else { panic!() };
    assert!(matches!(env.command, Some(EnvCmd::Create { value: Some(v), .. }) if v == "debug"));
    // one source at a time
    assert!(parsed("env create A --value x --command y").is_err());
    assert!(parsed("env create A --secret --value x").is_err());
    assert!(parsed("env delete GH_TOKEN").is_ok());
    assert!(parsed("env add GH_TOKEN").is_err() && parsed("env remove GH_TOKEN").is_err());
    assert!(parsed("workspace shell app1 --env A --env B").is_ok());
    assert!(parsed("workspace shell app1 --no-env").is_ok());
    assert!(parsed("workspace connection app1 --keep there").is_ok());
    assert!(parsed("workspace create app1 --connection ssh --keep there").is_ok());
    assert!(parsed("workspace create app1 --keep there").is_err());
    assert!(parsed("workspace connection app1 --clear --keep here").is_err());
    let Some(Cmd::Workspace(workspace)) = parsed("workspace move app1 work").unwrap().subcommand else { panic!() };
    assert!(matches!(workspace.command, Some(WorkspaceCmd::Move { .. })));
}

#[test]
fn connections_are_listed_or_changed() {
    assert!(parsed("connection list --workspace app1 -w /tmp").is_ok());
    assert!(parsed("connection save prod --command ssh --profile work").is_ok());
    assert!(parsed("connection save prod --command ssh --color teal").is_ok());
    // one saved or listed already
    assert!(parsed("connection save prod --keep there").is_ok());
    assert!(parsed("connection save prod --clear-color").is_ok());
    assert!(parsed("connection save prod --clear-file-links").is_ok());
    assert!(parsed("connection delete prod --profile work").is_ok());
    for wrong in [
        "connection save prod --keep somewhere",
        "connection save prod --color teal --clear-color",
        "connection save prod --file-links ask --clear-file-links",
        "connection --command ssh",
        "connection delete",
        "connection forget prod",
        "connection enable ssh docker",
    ] {
        assert!(parsed(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn a_secret_is_sent_alone_and_keys_are_pressed_alone() {
    let send = |line: &str| match parsed(line).map(|cli| cli.subcommand) {
        Ok(Some(Cmd::Terminal(TerminalArgs { command: Some(TerminalCmd::Send(send)), .. }))) => Ok(send),
        Ok(other) => panic!("{other:?}"),
        Err(e) => Err(e),
    };
    assert!(send("terminal send --pane a1 --secret GH_TOKEN").unwrap().secret.is_some());
    assert!(send("terminal send --pane a1 --secret GH_TOKEN --paste").is_ok());
    assert_eq!(send("terminal send --pane a1 --key C-c --key Enter").unwrap().keys, args("C-c Enter"));
    for wrong in [
        "terminal send --pane a1",
        "terminal send --pane a1 --secret GH_TOKEN ls",
        "terminal send --pane a1 --secret GH_TOKEN --when-idle",
        "terminal send --pane a1 --key Enter ls",
        "terminal send --pane a1 --key Enter --paste",
        "terminal send --pane a1 --key Enter --wait",
        "terminal send --pane a1 --secret GH_TOKEN --wait",
        "terminal send --pane a1 --wait --paste ls",
        "terminal send --pane a1 --timeout 5 ls",
    ] {
        assert!(send(wrong).is_err(), "{wrong}");
    }
    let waited = send("terminal send --pane a1 --wait --timeout 10m cargo test").unwrap();
    assert!(waited.wait && !waited.when_idle && waited.timeout == Some(600.0));
    assert!(send("terminal send --pane a1 --when-idle --wait --confirm 5 go").unwrap().when_idle);
    assert!(send("terminal send --pane a1 --when-idle --timeout 5 go").is_ok());
}

#[test]
fn waits_say_what_for() {
    assert!(parsed("terminal wait --pane a1 --match ready").is_ok());
    assert!(parsed("terminal wait --pane a1 --settled").is_ok());
    assert!(parsed("event wait terminal.exited --pane a1").is_ok());
    assert!(parsed("event wait command.finished --where status!=0 --timeout 5").is_ok());
    assert!(parsed("terminal wait --pane a1 --prompt --timeout 5").is_ok());
    assert!(parsed("event wait pane.closed --after 6f1c:412 --where pane=3").is_ok());
    for wrong in [
        "terminal wait",
        "terminal wait --pane a1",
        "terminal wait --match ready",
        "terminal wait --exit",
        "terminal wait --pane a1 --match a --exit",
        "terminal wait --pane a1 --event terminal.bell",
        "terminal wait --pane a1 --prompt --exit",
        "event wait pane.closed --after soon",
        "event wait",
        "event wait nothing.such",
    ] {
        assert!(parsed(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn durations_take_units() {
    use crate::cli::duration;
    for (said, seconds) in [("90", 90.0), ("2.5", 2.5), ("500ms", 0.5), ("30s", 30.0), ("10m", 600.0), ("1h", 3600.0)] {
        assert_eq!(duration(said), Ok(seconds), "{said}");
    }
    assert_eq!(duration("1h30m"), Ok(5400.0));
    assert_eq!(duration("1m0.5s"), Ok(60.5));
    for bad in ["", "-1", "10x", "m", "1.2.3s", "10 m", "nan", "inf", "1h-5m", "5d"] {
        assert!(duration(bad).unwrap_err().contains("isn't a length of time"), "{bad:?}");
    }
    assert!(duration("1e10").unwrap_err().contains("100 years"));
    let Cli { subcommand: Some(Cmd::Terminal(TerminalArgs { command: Some(TerminalCmd::Wait(wait)), .. })), .. } =
        parsed("terminal wait --pane a1 --settled 500ms --timeout 2m").unwrap()
    else {
        panic!()
    };
    assert_eq!((wait.settled, wait.timeout), (Some(0.5), Some(120.0)));
}

#[test]
fn a_workspace_terminal_is_listed_by_what_it_runs() {
    let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
    let shell = words("/usr/bin/insulr workspace shell app1 --directory /src --login --integration");
    assert_eq!(crate::runs(&shell), "shell in app1");
    let program = words("/usr/bin/insulr workspace shell app1 --directory /src -- cargo test");
    assert_eq!(crate::runs(&program), "cargo test");
    assert_eq!(crate::runs(&words("bash -l")), "bash -l");
}

#[test]
fn a_command_line_to_wait_for_keeps_its_escapes_but_not_its_enter() {
    assert_eq!(command_line(r#"printf "a\nb\n""#), r#"printf "a\nb\n""#);
    assert_eq!(command_line(r"sed 's/\r//' f"), r"sed 's/\r//' f");
    assert_eq!(command_line(r"npm test\n"), "npm test");
    assert_eq!(command_line("make\\r\\n\n"), "make");
}

#[test]
fn open_prints_the_pane_as_json_when_asked() {
    let json = |line: &str| match parsed(line).unwrap().subcommand {
        Some(Cmd::Open(OpenArgs { json, .. })) => json,
        other => panic!("{other:?}"),
    };
    assert!(json("open terminal --json"));
    assert!(json("open --json viewer README.md"));
    assert!(json("open browser --reuse --json :5173"));
    assert!(!json("open terminal -- ls --json"));
    assert!(!json("open editor src/main.rs"));
    assert!(parsed("pane list --json").is_ok());
}

#[test]
fn open_says_where_the_focus_goes_and_how_panes_are_labeled() {
    let open = |line: &str| match parsed(line).unwrap().subcommand {
        Some(Cmd::Open(open)) => open,
        other => panic!("{other:?}"),
    };
    assert_eq!(open("open terminal").focus(), None);
    assert_eq!(open("open terminal --focus").focus(), Some(true));
    assert_eq!(open("open browser --no-focus https://example.com").focus(), Some(false));
    assert!(parsed("open terminal --focus --no-focus").is_err());
    let labeled = open("open terminal --label role=server --label run=7 -- npm run dev");
    assert_eq!(labeled.labels, [("role".into(), "server".into()), ("run".into(), "7".into())]);
    assert!(parsed("open terminal --label role").is_err());
    assert!(parsed("open terminal --label =x").is_err());
}

#[test]
fn panes_are_labeled() {
    let labels = |pairs: &[(&str, &str)]| -> insulr_core::windows::Labels {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    };
    assert_eq!(asked("pane label").unwrap(), Asked::Label { pane: None, set: labels(&[]), remove: Vec::new() });
    assert_eq!(
        asked("pane label --pane 4 role=server task=fix=it").unwrap(),
        Asked::Label {
            pane: Some("4".into()),
            set: labels(&[("role", "server"), ("task", "fix=it")]),
            remove: Vec::new()
        }
    );
    assert_eq!(
        asked("pane label --remove role --remove task").unwrap(),
        Asked::Label { pane: None, set: labels(&[]), remove: vec!["role".into(), "task".into()] }
    );
    assert!(asked("pane label role").is_err());
}
