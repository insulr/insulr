//! A window with an AppView, for trying programs in it.
//!
//!     cargo run -p insulr-compositor --example host -- firefox --new-instance --profile /tmp/ff
//!
//! The header has a text entry and a file to drag, for clipboard and drag
//! and drop tests, buttons to switch between the program's windows, and the
//! shown window's title. With `HOST_X11` naming xwayland-satellite, X11
//! programs run too, and with `HOST_SHORTCUTS=1` a program that asks for
//! every key gets them. `HOST_SECOND` is a command to run in a second view
//! of the same compositor, shown beside the first.
//!
//! `HOST_FILE_MAP=PREFIX` maps files as for programs on another computer,
//! which has this one's `/a/b` at `PREFIX/a/b`, and prints what is asked of
//! the map. A file named `refused` can't be given, and one that isn't
//! under `PREFIX` can't be had. Files dropped on the file to drag are
//! printed, and with `HOST_READ_FILES=1` so are those a program copies.

use std::path::PathBuf;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_compositor::{AppView, FileMap};

fn main() -> glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "insulr_keeper=info,insulr_compositor=info,smithay=warn".into()),
        )
        .with_target(false)
        .init();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let app = gtk::Application::builder()
        .application_id("dev.insulr.CompositorHost")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| build(app, &argv));
    app.run_with_args(&["host"])
}

/// The map `HOST_FILE_MAP` asks for. It answers after a moment, as one
/// that copies files would.
fn file_map(prefix: String) -> FileMap {
    let there = prefix.clone();
    FileMap {
        give: Box::new(move |here| {
            let prefix = there.clone();
            Box::pin(async move {
                glib::timeout_future(Duration::from_millis(200)).await;
                let refused = here.iter().any(|path| path.file_name().is_some_and(|name| name == "refused"));
                let there = (!refused).then(|| here.iter().map(|path| format!("{prefix}{}", path.display())).collect());
                println!("give {here:?} -> {there:?}");
                there
            })
        }),
        take: Box::new(move |there| {
            let prefix = prefix.clone();
            Box::pin(async move {
                glib::timeout_future(Duration::from_millis(200)).await;
                let here = there.iter().map(|path| path.strip_prefix(&prefix).map(PathBuf::from)).collect();
                println!("take {there:?} -> {here:?}");
                here
            })
        }),
    }
}

/// The paths of the files a `GdkFileList` read from GTK holds.
fn files(list: Result<glib::Value, glib::Error>) -> String {
    match list.map(|value| value.get::<Option<gdk::FileList>>()) {
        Ok(Ok(list)) => {
            let files = list.map(|list| list.files()).unwrap_or_default();
            format!("{:?}", files.iter().map(|file| file.path()).collect::<Vec<_>>())
        }
        Ok(Err(e)) => e.to_string(),
        Err(e) => e.to_string(),
    }
}

fn build(app: &gtk::Application, argv: &[String]) {
    let window = gtk::ApplicationWindow::new(app);
    // HOST_SIZE=WxH picks another size
    let (w, h) = std::env::var("HOST_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1280, 860));
    window.set_default_size(w, h);
    window.set_title(Some("AppView"));

    let header = gtk::HeaderBar::new();
    let title = gtk::Label::new(Some("AppView"));
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_max_width_chars(50);
    header.set_title_widget(Some(&title));
    let prev = gtk::Button::from_icon_name("go-previous-symbolic");
    let next = gtk::Button::from_icon_name("go-next-symbolic");
    prev.set_tooltip_text(Some("Previous window"));
    next.set_tooltip_text(Some("Next window"));
    header.pack_start(&prev);
    header.pack_start(&next);
    let entry = gtk::Entry::builder().placeholder_text("host entry").width_chars(18).build();
    header.pack_end(&entry);
    let drag_file = gtk::Label::new(Some("drag file"));
    drag_file.add_css_class("dim-label");
    let source = gtk::DragSource::new();
    source.set_actions(gdk::DragAction::COPY);
    source.connect_prepare(|_, _, _| {
        let path = std::env::temp_dir().join("insulr-drag-test.txt");
        std::fs::write(&path, "dragged from the GTK host\n").ok()?;
        let file = gio::File::for_path(&path);
        Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&[file]).to_value()))
    });
    drag_file.add_controller(source);
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    target.connect_drop(|_, value, _, _| {
        println!("dropped files: {}", files(Ok(value.clone())));
        true
    });
    drag_file.add_controller(target);
    header.pack_end(&drag_file);
    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    header.pack_end(&status);
    window.set_titlebar(Some(&header));

    let view = AppView::new();
    match std::env::var("HOST_SECOND") {
        Ok(command) => {
            let second = AppView::new();
            second.set_compositor(&view.compositor());
            second.spawn(&command.split_whitespace().collect::<Vec<_>>(), &[] as &[(&str, &str)], None);
            let views = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            views.set_homogeneous(true);
            views.append(&view);
            views.append(&second);
            window.set_child(Some(&views));
        }
        Err(_) => window.set_child(Some(&view)),
    }

    prev.connect_clicked(glib::clone!(
        #[weak]
        view,
        move |_| view.cycle_windows(-1)
    ));
    next.connect_clicked(glib::clone!(
        #[weak]
        view,
        move |_| view.cycle_windows(1)
    ));
    view.connect_windows_changed(glib::clone!(
        #[weak]
        title,
        #[weak]
        window,
        move |view| {
            let windows = view.windows().into_iter().filter(|w| w.main).count();
            let text = if windows > 1 { format!("{} ({windows} windows)", view.title()) } else { view.title() };
            title.set_text(&text);
            window.set_title(Some(&text));
        }
    ));
    view.connect_notify_local(
        Some("fullscreen"),
        glib::clone!(
            #[weak]
            window,
            #[weak]
            header,
            move |view, _| {
                if view.is_fullscreen() {
                    header.set_visible(false);
                    window.fullscreen();
                } else {
                    header.set_visible(true);
                    window.unfullscreen();
                }
            }
        ),
    );
    window.connect_fullscreened_notify(glib::clone!(
        #[weak]
        view,
        move |window| {
            // leaving fullscreen from outside (the desktop) takes the program out too
            if !window.is_fullscreen() && view.is_fullscreen() {
                view.unfullscreen();
            }
        }
    ));
    view.connect_exited(glib::clone!(
        #[weak]
        status,
        move |view, pid, code| {
            if !view.is_running() {
                status.set_text(&format!("pid {pid} exited ({code})"));
            }
        }
    ));
    window.connect_close_request(glib::clone!(
        #[weak]
        view,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |window| {
            if !view.is_running() {
                return glib::Propagation::Proceed;
            }
            // let the program close its windows (and save its session) first
            view.close(Duration::from_secs(5));
            let window = window.clone();
            view.connect_exited(move |view, _, _| {
                if !view.is_running() {
                    window.destroy();
                }
            });
            glib::Propagation::Stop
        }
    ));

    if let Some(satellite) = std::env::var_os("HOST_X11") {
        view.compositor().set_x11(Some(satellite.into()));
    }
    if std::env::var_os("HOST_SHORTCUTS").is_some() {
        view.allow_shortcuts(true);
    }
    if let Ok(prefix) = std::env::var("HOST_FILE_MAP") {
        view.compositor().set_file_map(Some(file_map(prefix)));
    }
    if std::env::var_os("HOST_READ_FILES").is_some() {
        window.clipboard().connect_changed(|clipboard| {
            // what GTK makes of the files a program copied
            if clipboard.is_local() && clipboard.formats().contain_mime_type("text/uri-list") {
                let list = gdk::FileList::static_type();
                clipboard.read_value_async(list, glib::Priority::DEFAULT, None::<&gio::Cancellable>, |list| {
                    println!("copied files: {}", files(list));
                });
            }
        });
    }
    view.connect_shortcuts_changed(|view| {
        println!("shortcuts: asked {}, has them {}", view.asks_for_shortcuts(), view.has_shortcuts());
    });
    if !argv.is_empty() {
        view.spawn(argv, &[] as &[(&str, &str)], None);
    }
    window.present();
    view.grab_focus();
}
