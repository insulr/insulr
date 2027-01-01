use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gio, glib};
use insulr_core::api::{Reply, Request, WorkspaceStatus};
use insulr_core::connections::Keep;
use insulr_core::terminals::Info;
use insulr_core::{DEFAULT_PROFILE, Workspace, paths};
use vte::prelude::*;

use crate::browser_profiles::{self, BrowserProfile};
use crate::connection::{self, Launch};
use crate::i18n::{self, Said, Text, gettext, gettext_noop, pgettext, pgettext_noop, said};
use crate::panes::Called;
use crate::profiles::{self, Profile};
use crate::settings::{
    self, Animations, AppProfile, Bell, Browser, BrowserTabs, Choice, CursorBlink, CursorShape, CustomLink, Editor,
    FileLinks, ImageFit, InUse, Launcher, Layout, MarkdownRenderer, OutputMark, PaneType, PasteCheck, PeekEscape,
    ProgramBackground, ProgramNotifications, QueueCount, SearchEngine, SidebarTabs, SyncScope, TabPlacement, Terminal,
    Theme, Trigger, TriggerAction, Viewer,
};
use crate::shortcuts::{self, Shortcut};
use crate::window::presets::KeyPreset;
use crate::window::{App, PANE_TITLE, PEEK_CLOSE, PREFIX, SHORTCUTS, asking, closing, control};
use crate::{
    a11y, app, daemon, editor, environment, finder, longer, look, panes, schemes, sketch, terminal, triggers, viewer,
};

mod search;

mod setup;
pub use setup::setup;

/// A dialog with Cancel and an action button in the header, a toast overlay
/// for errors, and `page` as its content.
pub fn form(title: &str, action: &str, page: &impl IsA<gtk::Widget>) -> (adw::Dialog, gtk::Button, adw::ToastOverlay) {
    let cancel = gtk::Button::builder().label(gettext("Cancel")).build();
    let ok = gtk::Button::builder().label(action).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&ok);
    let toasts = longer::toasts();
    toasts.set_child(Some(page));
    let view = adw::ToolbarView::builder().content(&toasts).build();
    view.add_top_bar(&header);
    let dialog = adw::Dialog::builder().title(title).content_width(680).content_height(760).child(&view).build();
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));
    (dialog, ok, toasts)
}

/// Presents `dialog` over `parent`, and gives `done` the person's response.
/// The binding's own `choose` gives libadwaita a reference to the dialog
/// that nothing lets go of, so each dialog stayed, with all that's in it.
pub fn choose(dialog: &adw::AlertDialog, parent: Option<&impl IsA<gtk::Widget>>, done: impl FnOnce(String) + 'static) {
    let done = Cell::new(Some(done));
    dialog.connect_response(None, move |_, response| {
        if let Some(done) = done.take() {
            done(response.to_string());
        }
    });
    dialog.present(parent);
}

fn toast(overlay: &adw::ToastOverlay, message: &str) {
    overlay.add_toast(plain_toast(message).timeout(8).build());
}

/// A toast that says `message` as it's written. One whose title is markup
/// has a screen reader say that, `&amp;` and all.
pub fn plain_toast(message: &str) -> adw::builders::ToastBuilder {
    adw::Toast::builder().title(message).use_markup(false)
}

/// Whether a command says `name` itself, as `ssh devbox` does devbox, or is
/// what it's named after.
fn says(command: &str, name: &str) -> bool {
    command == name || command.split(' ').any(|word| word == name)
}

/// A row for what a workspace's terminal panes run in place of a shell on
/// this computer, kept in `chosen`: a button chooses a connection, as a
/// connection pane's picker does, from `profile`'s and those its sources
/// list where `place` gives, and another goes back to the shell.
fn connection_row(
    profile: &str,
    place: impl Fn() -> connection::Place + 'static,
    chosen: &Rc<RefCell<Option<Launch>>>,
    changed: impl Fn() + 'static,
) -> adw::ActionRow {
    let row =
        adw::ActionRow::builder().title(gettext("Terminals connect to")).subtitle_lines(2).use_markup(false).build();
    let clear = gtk::Button::builder()
        .icon_name("edit-clear-symbolic")
        // Translators: A button that has new terminals run a shell here again,
        // rather than connect.
        .tooltip_text(gettext("A shell on this computer again"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let choose = gtk::Button::builder().label(gettext("Choose…")).valign(gtk::Align::Center).build();
    row.add_suffix(&clear);
    row.add_suffix(&choose);
    let show: Rc<dyn Fn()> = {
        let (row, clear, chosen) = (row.downgrade(), clear.downgrade(), chosen.clone());
        Rc::new(move || {
            let (Some(row), Some(clear)) = (row.upgrade(), clear.upgrade()) else { return };
            let chosen = chosen.borrow();
            clear.set_visible(chosen.is_some());
            row.set_subtitle(&match chosen.as_ref() {
                None => gettext(
                    // Translators: ssh is a command.
                    "Optional: what new terminal panes run instead of a shell here, such as ssh or a shell in a \
                         container",
                )
                .to_string(),
                Some(launch) if says(&launch.shown(), &launch.name) => launch.shown(),
                // Translators: {launch} is a connection, and {shown} the
                // command it runs.
                Some(launch) => gettext!("{launch}, with {shown}", launch = launch.name, shown = launch.shown()),
            });
            drop(chosen);
            changed();
        })
    };
    show();
    clear.connect_clicked(glib::clone!(
        #[strong]
        chosen,
        #[strong]
        show,
        move |_| {
            chosen.borrow_mut().take();
            show();
        }
    ));
    let profile = profile.to_string();
    let chosen = chosen.clone();
    choose.connect_clicked(move |button| {
        let (chosen, show) = (chosen.clone(), show.clone());
        connection::choose(button, &gettext("Terminals Connect To"), &profile, place(), move |launch| {
            *chosen.borrow_mut() = Some(launch);
            show();
        });
    });
    row
}

pub fn new_workspace(app: &Rc<App>) {
    workspace_dialog(app, None);
}

pub fn workspace_settings(app: &Rc<App>, name: &str) {
    let workspace = app.status.borrow().workspaces.iter().find(|w| w.name == name).cloned();
    if let Some(workspace) = workspace {
        workspace_dialog(app, Some(workspace));
    }
}

/// A new workspace, or with `editing` an existing one's settings. Both
/// show the same rows, so whatever a workspace's settings can change is
/// chosen as it's made too: its name, which can't change while it has panes
/// open, and with more than one profile, the profile it's in.
fn workspace_dialog(app: &Rc<App>, editing: Option<WorkspaceStatus>) {
    let status = app.status.borrow().clone();
    let profile_id = editing.as_ref().map_or_else(|| app.profile_id(), |w| w.profile.clone());
    let owner = app.profile(&profile_id);
    let named = editing.as_ref().map(|w| w.name.clone());

    let workspace_group = adw::PreferencesGroup::builder().title(gettext("Workspace")).build();
    let name = adw::EntryRow::builder()
        .title(gettext("Name"))
        .text(named.as_deref().map(Workspace::short).unwrap_or_default())
        .build();
    // Its shells and programs have its name in their environment.
    let in_use = named.as_ref().is_some_and(|n| app.workspace_in_use(n));
    if in_use {
        name.set_sensitive(false);
        name.set_title(&gettext("Name: close its panes to rename it"));
    }
    workspace_group.add(&name);
    let profile_ids: Vec<String> = status.profiles.iter().map(|p| p.id.clone()).collect();
    let profile_names: Vec<&str> = status.profiles.iter().map(|p| p.name.as_str()).collect();
    let profile_choice = adw::ComboRow::builder()
        .title(gettext("Profile"))
        .model(&gtk::StringList::new(&profile_names))
        .selected(profile_ids.iter().position(|id| *id == profile_id).unwrap_or(0) as u32)
        .visible(status.profiles.len() > 1)
        .build();
    if let Some(named) = named.as_ref().filter(|_| in_use) {
        let close = gettext!("Close {name}'s panes to move it to another profile", name = Workspace::short(named));
        profile_choice.set_use_markup(false);
        profile_choice.set_subtitle(&close);
        profile_choice.set_sensitive(false);
    }
    workspace_group.add(&profile_choice);

    // The folder its panes start in.
    let chosen_source = Rc::new(RefCell::new(editing.as_ref().and_then(|w| w.directory.clone())));
    let source_row = adw::ActionRow::builder().title(gettext("Source directory")).subtitle_selectable(true).build();
    let clear = gtk::Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text(gettext("No source directory: start in your home directory"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let show_source = {
        let (row, clear, chosen) = (source_row.downgrade(), clear.downgrade(), chosen_source.clone());
        move || {
            let (Some(row), Some(clear)) = (row.upgrade(), clear.upgrade()) else { return };
            let chosen = chosen.borrow();
            clear.set_visible(chosen.is_some());
            row.set_subtitle(&chosen.as_ref().map_or_else(
                || gettext("Optional: the directory its panes start in, instead of your home directory"),
                |s| glib::markup_escape_text(&s.to_string_lossy()).to_string(),
            ));
        }
    };
    show_source();
    let choose = gtk::Button::builder().label(gettext("Choose…")).valign(gtk::Align::Center).build();
    source_row.add_suffix(&clear);
    source_row.add_suffix(&choose);
    let (chosen, show, suggest) = (chosen_source.clone(), show_source.clone(), name.downgrade());
    let skipped = owner.settings.borrow().finder_skipped.clone();
    choose.connect_clicked(move |button| {
        // By typing, or with the desktop's file chooser.
        let from = chosen.borrow().clone().unwrap_or_else(glib::home_dir);
        let (chosen, show, suggest) = (chosen.clone(), show.clone(), suggest.clone());
        finder::pick(
            button,
            said!("Workspace Source"),
            &from,
            finder::Want::Folders,
            None,
            skipped.clone(),
            move |path| {
                if let Some(name) = suggest.upgrade().filter(|n| n.is_visible() && n.text().is_empty()) {
                    name.set_text(&suggest_name(&path));
                }
                *chosen.borrow_mut() = Some(path);
                show();
            },
        );
    });
    let (chosen, show) = (chosen_source.clone(), show_source.clone());
    clear.connect_clicked(move |_| {
        chosen.borrow_mut().take();
        show();
    });
    workspace_group.add(&source_row);

    // A new one's connections are those on this computer, in the source
    // folder, until there's a workspace for them to list in.
    let chosen_connection = Rc::new(RefCell::new(editing.as_ref().and_then(|w| w.connection.clone())));
    let editing = Rc::new(RefCell::new(editing));
    let place = {
        let (editing, chosen) = (editing.clone(), chosen_source.clone());
        move || connection::Place {
            workspace: editing.borrow().as_ref().map(|w| w.name.clone()),
            dir: chosen.borrow().as_ref().and_then(|s| s.to_str()).map(String::from),
        }
    };
    // Whether the machine it connects to shows under Host, which its
    // source has to say how to read.
    let machine = adw::SwitchRow::builder()
        .title(gettext("Show the connected machine's usage"))
        .active(named.as_ref().is_some_and(|n| owner.settings.borrow().workspace_hosts.contains(n)))
        .build();
    machine.set_subtitle(&gettext(
        // Translators: Host is the name of the entry for this computer, which
        // stays as it is, and Resource Usage a window. Its is the connected
        // machine's.
        "Its CPU, memory, and disk under Host, at the bottom of the sidebar, and in Resource Usage",
    ));
    // Whether its terminals run on that machine by themselves, kept by the
    // insulrd there, rather than for as long as they're connected.
    let keeps = adw::SwitchRow::builder().use_markup(false).build();
    let show_machine = {
        let (machine, keeps) = (machine.downgrade(), keeps.downgrade());
        let (chosen, profile) = (chosen_connection.clone(), profile_id.clone());
        move || {
            let (Some(machine), Some(keeps)) = (machine.upgrade(), keeps.upgrade()) else { return };
            let launch = chosen.borrow().clone();
            machine.set_visible(launch.as_ref().is_some_and(|l| connection::remote_sh(&profile, l).is_some()));
            let host = launch.as_ref().and_then(|l| connection::host(&profile, l));
            keeps.set_visible(host.is_some());
            keeps.set_active(launch.is_some_and(|l| l.keep == Keep::There));
            let Some(host) = host else { return };
            keeps.set_title(&gettext!("Keep terminals running on {host}", host = host));
            keeps.set_subtitle(&gettext!(
                // Translators: {host} is another computer.
                "New ones carry on there when the connection drops or this computer restarts. {host} needs Insulr \
                 too, which the first one offers to install",
                host
            ));
        }
    };
    workspace_group.add(&connection_row(&profile_id, place, &chosen_connection, show_machine));
    workspace_group.add(&keeps);
    workspace_group.add(&machine);
    let chosen = chosen_connection.clone();
    keeps.connect_active_notify(move |keeps| {
        if let Some(launch) = chosen.borrow_mut().as_mut() {
            launch.keep = if keeps.is_active() { Keep::There } else { Keep::Here };
        }
    });

    // How its sidebar rows look.
    let was = named.as_ref().and_then(|n| owner.settings.borrow().workspace_looks.get(n).cloned()).unwrap_or_default();
    let icon = if was.icon.is_empty() { profiles::DEFAULT_WORKSPACE_ICON } else { was.icon.as_str() };
    // A picture starts from its source directory, which may hold a logo.
    let pictures: Rc<dyn Fn() -> PathBuf> = {
        let chosen = chosen_source.clone();
        Rc::new(move || chosen.borrow().clone().unwrap_or_else(glib::home_dir))
    };
    let look = LookPicker::new(
        app,
        &was.color,
        icon,
        profiles::WORKSPACE_ICONS,
        (pgettext_noop("a color", "None"), None),
        &gettext("Workspace Color"),
        Some(pictures),
    );
    let color_group = adw::PreferencesGroup::builder()
        .title(gettext("Color"))
        // Translators: Under "Color", which goes before it. It is the
        // workspace.
        .description(gettext("Of its icon in the sidebar, unless that's a picture with colors of its own."))
        .build();
    color_group.add(&look.colors);
    let icon_group = adw::PreferencesGroup::builder().title(gettext("Icon")).build();
    icon_group.add(&look.icons);
    if let Some(picture) = &look.picture {
        icon_group.add(picture);
    }

    // The browser profiles of the profile the workspace belongs to.
    let mut profile_list =
        vec![BrowserProfile::Isolated, BrowserProfile::Shared(browser_profiles::DEFAULT_SHARED.into())];
    profile_list
        .extend(owner.settings.borrow().shared_browser_profiles.iter().map(|n| BrowserProfile::Shared(n.clone())));
    profile_list.push(BrowserProfile::Private);
    let current = named
        .as_ref()
        .and_then(|n| owner.settings.borrow().workspace_browser_profiles.get(n).map(|k| BrowserProfile::from_key(k)))
        .unwrap_or(BrowserProfile::Isolated);
    let labels: Vec<String> = profile_list.iter().map(|p| p.label()).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let profile_row = adw::ComboRow::builder()
        .title(gettext("Browser profile for new browser panes"))
        .subtitle(gettext(
            // Translators: Isolated and Shared are kinds of browser profile,
            // named as their own texts have them.
            "Isolated keeps this workspace's cookies to itself; Shared profiles let workspaces share logins",
        ))
        .model(&gtk::StringList::new(&labels))
        .selected(profile_list.iter().position(|p| *p == current).unwrap_or(0) as u32)
        .build();
    longer::whole_choices(&profile_row);
    let browser = adw::PreferencesGroup::builder().title(gettext("Browser")).build();
    browser.add(&profile_row);

    let env_editor = environment::Editor::new(editing.borrow().as_ref().map_or(&[], |w| w.environment.as_slice()));
    let page = adw::PreferencesPage::new();
    page.add(&workspace_group);
    page.add(&color_group);
    page.add(&icon_group);
    page.add(&browser);
    page.add(&env_editor.group);

    let settings_of = |name: &str| said!("{workspace} Settings", workspace = Workspace::short(name));
    let (title, action) = match &named {
        Some(name) => (settings_of(name), gettext("Save")),
        None => (said!("New Workspace"), gettext("Create")),
    };
    let (dialog, ok, toasts) = form(&title.shown, &action, &page);
    asking::titled(&dialog, title);
    let look_css = look.css.clone();
    dialog.connect_closed(move |dialog| {
        gtk::style_context_remove_provider_for_display(&WidgetExt::display(dialog), &look_css);
    });
    if named.is_none() {
        ok.set_sensitive(false);
        dialog.set_default_widget(Some(&ok));
    }
    // A name is taken by another workspace of the profile chosen, whose key
    // it would have.
    let taken: Vec<String> =
        status.workspaces.iter().map(|w| w.name.clone()).filter(|n| Some(n) != named.as_ref()).collect();
    let (choice, ids) = (profile_choice.downgrade(), profile_ids.clone());
    let check = glib::clone!(
        #[weak]
        ok,
        move |entry: &adw::EntryRow| {
            let text = entry.text();
            let profile = choice.upgrade().and_then(|c| ids.get(c.selected() as usize).cloned()).unwrap_or_default();
            let free = !taken.contains(&Workspace::key(&profile, text.trim()));
            let valid = Workspace::validate_name(text.trim()).is_ok();
            ok.set_sensitive(valid && free);
            // Say why Create stays off rather than leaving it to guesswork.
            if (valid && free) || text.is_empty() {
                entry.remove_css_class("error");
                entry.set_title(&gettext("Name"));
            } else if !free {
                entry.add_css_class("error");
                entry.set_title(&gettext("Name: this profile has a workspace called that"));
            } else {
                entry.add_css_class("error");
                entry.set_title(&gettext("Name: up to 64 characters, without / or a - @ or . to start"));
            }
        }
    );
    let recheck = (check.clone(), name.downgrade());
    name.connect_changed(move |entry| check(entry));
    profile_choice.connect_selected_notify(move |_| {
        if let Some(name) = recheck.1.upgrade() {
            (recheck.0)(&name);
        }
    });
    let chosen_profile = move || profile_ids[profile_choice.selected() as usize].clone();

    // What Insulr keeps for the workspace named `name` itself, rather than
    // the daemon: its browser profile and how its rows look, in the profile
    // with id `profile`.
    let keep_looks = move |owner: &Rc<profiles::Profile>, name: &str, shows_machine: bool| {
        let mut settings = owner.settings.borrow_mut();
        settings.workspace_hosts.retain(|n| n != name);
        if shows_machine {
            settings.workspace_hosts.push(name.to_string());
        }
        match &profile_list[profile_row.selected() as usize] {
            BrowserProfile::Isolated => settings.workspace_browser_profiles.remove(name),
            profile => settings.workspace_browser_profiles.insert(name.to_string(), profile.key()),
        };
        // Only a chosen icon is kept, so the default can change.
        let icon = look.icon.borrow().clone();
        let chosen = settings::WorkspaceLook {
            color: look.color.borrow().clone(),
            icon: if icon == profiles::DEFAULT_WORKSPACE_ICON { String::new() } else { icon },
        };
        if chosen == settings::WorkspaceLook::default() {
            settings.workspace_looks.remove(name);
        } else {
            settings.workspace_looks.insert(name.to_string(), chosen);
        }
        settings.save()
    };
    let profiles = app.clone();
    let (machine_shown, machine_chosen) = (machine.downgrade(), chosen_connection.clone());
    let keep = Rc::new(move |name: &str, profile: &str| {
        let owner = profiles.profile(profile);
        let shows_machine = machine_shown.upgrade().is_some_and(|m| m.is_active())
            && machine_chosen.borrow().as_ref().and_then(|l| connection::remote_sh(profile, l)).is_some();
        let result = keep_looks(&owner, name, shows_machine);
        profiles.sync_hosts();
        result
    });

    let (shown_by, focus) = (app.clone(), name.clone());
    let app = app.clone();
    ok.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |button| {
            let Some(was) = editing.borrow().clone() else {
                let name = name.text().trim().to_string();
                // What's wrong with a variable is said before anything is made.
                let environment = match env_editor.defs() {
                    Ok(environment) => environment,
                    Err(e) => return toast(&toasts, &e),
                };
                let profile = chosen_profile();
                let key = Workspace::key(&profile, &name);
                let request = Request::Create {
                    name: name.clone(),
                    directory: chosen_source.borrow().clone(),
                    profile: Some(profile.clone()),
                    environment,
                    connection: chosen_connection.borrow().clone(),
                };
                let values = env_editor.value_requests(&key);
                button.set_sensitive(false);
                let (app, toasts, button, keep) = (app.clone(), toasts.clone(), button.clone(), keep.clone());
                glib::spawn_future_local(async move {
                    if let Err(e) = daemon::call(request).await {
                        toast(&toasts, &e);
                        button.set_sensitive(true);
                        return;
                    }
                    // The workspace is there by now, so what can't be kept
                    // is said in the window, and chosen again in its
                    // settings. In another profile, they go with it there.
                    if let Err(e) = keep(&key, &profile) {
                        app.toast(&gettext!(
                            "{name} was created, but its settings weren't saved: {error}",
                            name,
                            error = e
                        ));
                    }
                    app.show_workspaces();
                    for request in values {
                        if let Err(e) = daemon::call(request).await {
                            app.toast(&gettext!(
                                "{name} was created, but a secret's value wasn't stored: {error}",
                                name,
                                error = e
                            ));
                            break;
                        }
                    }
                    app.tour.happened(crate::tour::WORKSPACE);
                    app.select_when_created(key.clone());
                    dialog.close();
                });
                return;
            };
            // Renamed, it's the new name from the first request on, and
            // what Insulr keeps for it is kept under that once it is.
            let was_name = was.name.clone();
            let typed = name.text().trim().to_string();
            let renamed = (typed != Workspace::short(&was_name)).then(|| Workspace::key(&was.profile, &typed));
            let name = renamed.clone().unwrap_or_else(|| was_name.clone());
            if renamed.is_none() {
                if let Err(e) = keep(&name, &was.profile) {
                    return toast(&toasts, &e);
                }
                app.show_workspaces();
            }
            let mut requests = match env_editor.requests(&name) {
                Ok(requests) => requests,
                Err(e) => return toast(&toasts, &e),
            };
            let connection = chosen_connection.borrow().clone();
            if connection != was.connection {
                requests.insert(0, Request::SetConnection { name: name.clone(), connection });
            }
            let directory = chosen_source.borrow().clone();
            if directory != was.directory {
                requests.insert(0, Request::SetDirectory { name: name.clone(), directory });
            }
            if renamed.is_some() {
                let (name, new_name) = (was_name.clone(), typed.clone());
                requests.insert(0, Request::RenameWorkspace { name, new_name, close: false });
            }
            let profile = chosen_profile();
            let moved = (profile != was.profile).then_some(profile);
            // Its new name can be another's in the profile it leaves, and
            // then it's renamed once it has left.
            let taken = |key: &str| app.status.borrow().workspaces.iter().any(|w| w.name == key);
            if let (Some(profile), true) = (&moved, renamed.as_deref().is_some_and(taken)) {
                button.set_sensitive(false);
                let (app, toasts, button, editing, profile) =
                    (app.clone(), toasts.clone(), button.clone(), editing.clone(), profile.clone());
                glib::spawn_future_local(async move {
                    let there = app.workspace_to_profile(&was_name, &profile).await;
                    button.set_sensitive(true);
                    match there {
                        Ok(name) => {
                            editing.replace(Some(WorkspaceStatus { name, profile, ..was }));
                            button.emit_clicked();
                        }
                        Err(e) => toast(&toasts, &e),
                    }
                });
                return;
            }
            if requests.is_empty() {
                if let Some(profile) = &moved {
                    app.move_workspace(&name, profile);
                }
                dialog.close();
                return;
            }
            let left = match renamed.is_some() && moved.is_some() {
                // Shown by its new name, it would open a pane, and not move.
                true => app.leave_workspace(&was_name),
                false => Vec::new(),
            };
            button.set_sensitive(false);
            let (app, toasts, button, keep, from) =
                (app.clone(), toasts.clone(), button.clone(), keep.clone(), was.profile.clone());
            let (editing, env_editor) = (editing.clone(), env_editor.clone());
            glib::spawn_future_local(async move {
                for request in requests {
                    let renaming = matches!(request, Request::RenameWorkspace { .. });
                    if let Err(e) = daemon::call(request.clone()).await {
                        // What went well before this, and a rename whose
                        // files couldn't all move, isn't asked for again.
                        let now = daemon::workspace_now(was_name.clone(), name).await;
                        if now.as_ref().is_none_or(|now| now.name == was_name) {
                            App::back_to_workspace(&was_name, &left);
                        }
                        if let Some(now) = now {
                            asking::titled(&dialog, settings_of(&now.name));
                            editing.replace(Some(now));
                        }
                        toast(&toasts, &e);
                        button.set_sensitive(true);
                        return;
                    }
                    env_editor.done(&request);
                    if renaming {
                        app.workspace_renamed(&was_name, &name, &from);
                        if let Err(e) = keep(&name, &from) {
                            app.toast(&gettext!(
                                "{name} was renamed, but its settings weren't saved: {error}",
                                name = typed,
                                error = e
                            ));
                        }
                        app.show_workspaces();
                    }
                }
                if let Some(profile) = &moved {
                    app.move_workspace(&name, profile);
                }
                dialog.close();
            });
        }
    ));
    shown_by.show_form(&dialog);
    if named.is_none() {
        focus.grab_focus();
    }
}

/// How often what's used is read, for every window and profile: one
/// reading covers all of them.
fn usage_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let every = adw::SpinRow::builder()
        // Translators: Before a number of seconds.
        .title(gettext("Refresh every"))
        .subtitle(gettext("Seconds between readings of what panes and hosts use, Resource Usage's too"))
        .adjustment(&gtk::Adjustment::new(f64::from(app.usage_seconds().clamp(1, 60)), 1.0, 60.0, 1.0, 5.0, 0.0))
        .build();
    let weak = Rc::downgrade(app);
    every.connect_value_notify(move |row| {
        if let Some(app) = weak.upgrade() {
            app.set_usage_seconds(row.value() as u32);
        }
    });
    let group = adw::PreferencesGroup::builder().title(gettext("Resource usage")).build();
    group.add(&every);
    group
}

/// Whether quitting asks first, which its own question can turn off.
fn quitting_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let row = adw::SwitchRow::builder()
        .title(gettext("Ask before quitting"))
        // Translators: It is Insulr, before it closes.
        .subtitle(gettext("It always asks while a terminal it doesn't keep is running something"))
        .active(app.asks_before_quit())
        .build();
    let weak = Rc::downgrade(app);
    row.connect_active_notify(move |row| {
        if let Some(app) = weak.upgrade() {
            app.set_ask_before_quit(row.is_active());
        }
    });
    let group = adw::PreferencesGroup::builder().title(pgettext("a heading", "Quitting")).build();
    group.add(&row);
    group
}

/// Whether the command palette asks before it changes a preference, which
/// its own question can turn off.
fn palette_group(app: &Rc<App>) -> adw::PreferencesGroup {
    let row = adw::SwitchRow::builder()
        .title(gettext("Ask before changing a preference"))
        .active(app.asks_before_palette_changes())
        .build();
    let weak = Rc::downgrade(app);
    row.connect_active_notify(move |row| {
        if let Some(app) = weak.upgrade() {
            app.set_ask_before_palette_changes(row.is_active());
        }
    });
    let group = adw::PreferencesGroup::builder().title(gettext("Command palette")).build();
    group.add(&row);
    group
}

/// Whether GNOME Shell's search finds panes and workspaces, whether
/// Insulr's icon counts the panes that need attention, and whether it has
/// one in the tray, for every profile.
fn desktop_group(prefs: &Prefs) -> adw::PreferencesGroup {
    let search = adw::SwitchRow::builder()
        .title(gettext("Find panes and workspaces in the Activities overview"))
        .subtitle(gettext("GNOME Shell's search lists those whose names match, while Insulr is open"))
        .active(crate::window::search::on())
        .build();
    let told = prefs.clone();
    search.connect_active_notify(move |row| {
        if let Err(e) = crate::window::search::set_on(row.is_active()) {
            told.add_toast(plain_toast(&e).build());
        }
    });
    let count = adw::SwitchRow::builder()
        .title(gettext("Count panes that need attention on Insulr's icon"))
        .subtitle(gettext("In docks that show a count on an app's icon, such as Dash to Dock and Plasma's"))
        .active(crate::window::icon_count())
        .build();
    let told = prefs.clone();
    count.connect_active_notify(move |row| {
        if let Err(e) = crate::window::set_icon_count(row.is_active()) {
            told.add_toast(plain_toast(&e).build());
        }
    });
    let tray = adw::SwitchRow::builder()
        .title(gettext("Show Insulr in the tray"))
        .subtitle(gettext("With the panes in the queue. GNOME Shell needs the AppIndicator extension for a tray"))
        .active(crate::window::tray::on())
        .build();
    let told = prefs.clone();
    tray.connect_active_notify(move |row| {
        if let Err(e) = crate::window::tray::set_on(row.is_active()) {
            told.add_toast(plain_toast(&e).build());
        }
    });
    let group = adw::PreferencesGroup::builder().title(pgettext("a heading", "Desktop")).build();
    group.add(&search);
    group.add(&count);
    group.add(&tray);
    group
}

/// Saves a change to a profile's layout, and shows it in each window
/// showing the profile.
type ChangeLayout = Rc<dyn Fn(&dyn Fn(&mut Layout))>;
/// One of a layout's settings that's on or off.
type LayoutSwitch = fn(&mut Layout) -> &mut bool;

/// What a page needs to change a profile's layout: its pictures of the
/// window, drawn again as the layout changes, the layout as it is, and the
/// change, saved and shown in the profile's windows.
#[derive(Clone)]
struct Layouts {
    sketches: sketch::Sketches,
    current: Rc<dyn Fn() -> Layout>,
    change: ChangeLayout,
}

impl Layouts {
    fn new(app: &Rc<App>, profile: &Rc<Profile>) -> Layouts {
        let sketches = sketch::Sketches::default();
        let current: Rc<dyn Fn() -> Layout> = {
            let profile = profile.clone();
            Rc::new(move || profile.settings.borrow().layout.clone())
        };
        let change: ChangeLayout = {
            let (app, profile, sketches) = (Rc::downgrade(app), profile.clone(), sketches.clone());
            Rc::new(move |f: &dyn Fn(&mut Layout)| {
                let result = {
                    let mut settings = profile.settings.borrow_mut();
                    let mut layout = settings.layout.clone();
                    f(&mut layout);
                    (settings.layout != layout).then(|| {
                        settings.layout = layout;
                        settings.save()
                    })
                };
                sketches.redraw();
                let (Some(result), Some(app)) = (result, app.upgrade()) else { return };
                if let Err(e) = result {
                    app.toast(&e);
                }
                app.profile_layout_changed(&profile.id);
            })
        };
        Layouts { sketches, current, change }
    }

    /// A switch for one of the layout's settings.
    fn switch(&self, title: &str, subtitle: &str, on: LayoutSwitch) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder().title(title).active(*on(&mut (self.current)())).build();
        if !subtitle.is_empty() {
            row.set_subtitle(subtitle);
        }
        let change = self.change.clone();
        row.connect_active_notify(move |row| {
            let active = row.is_active();
            change(&|l| *on(l) = active);
        });
        row
    }

    /// How new tabs arrange their panes, a picture of each.
    fn arrangement(&self) -> adw::PreferencesRow {
        let (change, drawn) = (self.change.clone(), self.current.clone());
        sketch::choice(
            &self.sketches,
            &gettext("Arrangement"),
            &gettext(
                "How a new tab arranges its panes. The Arrange button in the header bar, and each tab's menu, change \
             its own",
            ),
            &[
                (settings::Arrangement::Scroll, &settings::arrangement_about(settings::Arrangement::Scroll).get()),
                (
                    settings::Arrangement::MainStack,
                    &settings::arrangement_about(settings::Arrangement::MainStack).get(),
                ),
                (settings::Arrangement::Deck, &settings::arrangement_about(settings::Arrangement::Deck).get()),
                (settings::Arrangement::Grid, &settings::arrangement_about(settings::Arrangement::Grid).get()),
                (settings::Arrangement::Monocle, &settings::arrangement_about(settings::Arrangement::Monocle).get()),
                (settings::Arrangement::Manual, &settings::arrangement_about(settings::Arrangement::Manual).get()),
            ],
            (self.current)().arrangement,
            move |chosen: settings::Arrangement| change(&|l| l.arrangement = chosen),
            move |pen, how| sketch::arrangement(pen, &drawn(), how),
        )
    }

    /// Whether tabs have a list of their own or are in the workspace list,
    /// and where their own list is, in that order. The second is off while
    /// they're in the workspace list.
    fn tabs(&self) -> [adw::PreferencesRow; 2] {
        let (change, drawn) = (self.change.clone(), self.current.clone());
        let list = sketch::choice(
            &self.sketches,
            &gettext("Tab list"),
            &gettext("Where tabs are listed while they have a list of their own"),
            &[
                (TabPlacement::Top, &gettext("A bar along the top")),
                (TabPlacement::Left, &gettext("A sidebar left of the panes, as a tree")),
                (TabPlacement::Right, &gettext("A sidebar right of the panes, as a tree")),
            ],
            (self.current)().workspace_tabs,
            move |chosen: TabPlacement| change(&|l| l.workspace_tabs = chosen),
            move |pen, placed| sketch::workspace_tabs(pen, &drawn(), placed),
        );
        list.set_sensitive((self.current)().tabs_in_sidebar == SidebarTabs::Apart);
        let (change, drawn, own) = (self.change.clone(), self.current.clone(), list.downgrade());
        let listed = sketch::choice(
            &self.sketches,
            &gettext("Tabs and workspaces"),
            &gettext("Whether tabs have a list of their own, or are in the workspace list with their workspaces"),
            &[
                // Translators: Where tabs are. Tab list is the name of another
                // setting.
                (SidebarTabs::Apart, &gettext("In a list of their own, where Tab list puts it")),
                // Translators: Each workspace's tabs, under "Tabs and
                // workspaces".
                (SidebarTabs::Grouped, &gettext("Each open workspace's as a tree under its row")),
                (
                    SidebarTabs::Mixed,
                    // Translators: Every workspace's tabs, under "Tabs and
                    // workspaces".
                    &gettext("Every open workspace's in one tree, each marked with its workspace's icon"),
                ),
            ],
            (self.current)().tabs_in_sidebar,
            move |chosen: SidebarTabs| {
                change(&|l| l.tabs_in_sidebar = chosen);
                if let Some(own) = own.upgrade() {
                    own.set_sensitive(chosen == SidebarTabs::Apart);
                }
            },
            move |pen, listed| sketch::sidebar_tabs(pen, &drawn(), listed),
        );
        [listed, list]
    }
}

/// Profile `profile`'s Window page: how its windows are laid out, and the
/// other hosts they show; and its Arrangements page: how its tabs arrange
/// their panes, and what a split makes.
fn window_page(app: &Rc<App>, profile: &Rc<Profile>) -> (adw::PreferencesPage, adw::PreferencesPage) {
    // Pictures of the window, drawn as it's laid out now.
    let layouts = Layouts::new(app, profile);
    let Layouts { sketches, current, change } = layouts.clone();
    let now = profile.settings.borrow().layout.clone();
    let switch = |title: &str, subtitle: &str, on: LayoutSwitch| layouts.switch(title, subtitle, on);
    // A switch over a picture of how it is, drawn by `draw`.
    let pictured = |title: &str, subtitle: &str, on: LayoutSwitch, draw: fn(&sketch::Pen, &Layout, bool)| {
        let (change, current) = (change.clone(), current.clone());
        sketch::switch(
            &sketches,
            title,
            subtitle,
            *on(&mut now.clone()),
            move |active| change(&|l| *on(l) = active),
            move |pen, active| draw(pen, &current(), active),
        )
    };

    let sidebars = adw::PreferencesGroup::builder().title(gettext("Sidebars")).build();
    let (side, drawn) = (change.clone(), current.clone());
    sidebars.add(&sketch::choice(
        &sketches,
        &gettext("Workspace list"),
        "",
        &[],
        now.sidebar_side,
        move |chosen: settings::Side| side(&|l| l.sidebar_side = chosen),
        move |pen, side| sketch::workspace_list(pen, &drawn(), side),
    ));
    sidebars.add(&switch(
        &gettext("Queue"),
        &gettext("The panes that need attention and the agents at work, above the host usage"),
        |l| &mut l.sidebar_queue,
    ));
    sidebars.add(&switch(
        // Translators: What each machine uses of its CPU, memory, and disk,
        // not only the entry called Host.
        &gettext("Host usage"),
        &gettext("Each machine's CPU, memory, and disk, at the bottom"),
        |l| &mut l.sidebar_meter,
    ));
    sidebars.add(&switch(
        &gettext("Insulr's name and logo"),
        &gettext("At the top, or the logo alone in the compact sidebar"),
        |l| &mut l.sidebar_brand,
    ));
    for row in layouts.tabs() {
        sidebars.add(&row);
    }

    let header = adw::PreferencesGroup::builder().title(gettext("Header bar")).build();
    let shown = change.clone();
    header.add(&sketch::choice(
        &sketches,
        // Translators: The name of a setting: when the header bar shows.
        &pgettext("a setting", "Show"),
        "",
        &[
            (settings::HeaderBar::Always, &gettext("Also in fullscreen")),
            (settings::HeaderBar::Windowed, &gettext("In fullscreen, only while the pointer is at the top edge")),
            (settings::HeaderBar::TopEdge, &gettext("Only while the pointer is at the top edge")),
        ],
        now.header_bar,
        move |chosen: settings::HeaderBar| shown(&|l| l.header_bar = chosen),
        sketch::header_bar,
    ));

    let new_tabs = adw::PreferencesGroup::builder().title(gettext("New tabs")).build();
    new_tabs.add(&layouts.arrangement());
    let tabs = adw::PreferencesGroup::builder().title(gettext("Workspace tabs")).build();
    tabs.add(&switch(&gettext("Name new tabs"), &gettext("Ask for a name as each new tab opens"), |l| {
        &mut l.name_new_tabs
    }));
    let most = f64::from(crate::strip::MOST_COLUMNS);
    let new_column = adw::SpinRow::builder()
        .title(gettext("Columns"))
        .subtitle(gettext("How many fit across the tab: a new column takes that share of it"))
        .adjustment(&gtk::Adjustment::new(f64::from(now.scroll_columns).clamp(1.0, most), 1.0, most, 1.0, 1.0, 0.0))
        .build();
    let widths = adw::EntryRow::builder()
        // Translators: Alt+Shift+W are keys.
        .title(gettext("Widths Alt+Shift+W steps through, in percent"))
        .text(now.column_widths.iter().map(u32::to_string).collect::<Vec<_>>().join(" "))
        .show_apply_button(true)
        .build();
    let set_widths = {
        let (change, new_column, widths) = (change.clone(), new_column.downgrade(), widths.downgrade());
        move || {
            let (Some(new_column), Some(widths)) = (new_column.upgrade(), widths.upgrade()) else { return };
            let steps: Vec<u32> =
                widths.text().split([' ', ',']).filter_map(|w| w.trim().trim_end_matches('%').parse().ok()).collect();
            let new = new_column.value() as u32;
            change(&|l| {
                l.scroll_columns = new;
                l.column_widths = steps.clone();
            });
        }
    };
    let apply = set_widths.clone();
    new_column.connect_value_notify(move |_| apply());
    widths.connect_apply(move |_| set_widths());
    let columns = adw::PreferencesGroup::builder().title(gettext("Tabs that scroll sideways")).build();
    columns.add(&new_column);
    columns.add(&widths);
    columns.add(&pictured(
        &gettext("Edge markers"),
        &gettext("Mark where more columns are off-screen"),
        |l| &mut l.edge_marks,
        |pen, _, on| sketch::edge_marks(pen, on),
    ));
    columns.add(&switch(
        &gettext("Wheel scrolls by column"),
        &gettext("Each click of a mouse wheel moves one column, rather than a short way"),
        |l| &mut l.wheel_by_column,
    ));
    columns.add(&switch(
        &gettext("Scroll sideways without Alt"),
        &gettext(
            "Scrolling sideways on a touchpad or tilting wheel moves along the columns. Off, it goes to the pane, and \
         scrolling with Alt held moves along them",
        ),
        |l| &mut l.sideways_scroll,
    ));

    let arranged = adw::PreferencesGroup::builder().title(gettext("Tabs with a main pane")).build();
    let (main_side, drawn) = (change.clone(), current.clone());
    arranged.add(&sketch::choice(
        &sketches,
        &gettext("Main pane"),
        &gettext("The side it starts on"),
        &[],
        now.main_side,
        move |chosen: settings::MainSide| main_side(&|l| l.main_side = chosen),
        move |pen, side| sketch::main_side(pen, &drawn(), side),
    ));
    let main_share = percent_row(
        &gettext("Main pane's share"),
        // Translators: Under "Main pane's share", which goes before it: how
        // much of the tab it takes.
        &gettext("Of the tab"),
        now.main_share.min(90),
        10,
    );
    // A main pane leaves a tenth of the tab for the rest.
    main_share.adjustment().set_upper(90.0);
    let share = change.clone();
    main_share.connect_value_notify(move |row| {
        let percent = row.value() as u32;
        share(&|l| l.main_share = percent);
    });
    arranged.add(&main_share);

    let grid = adw::PreferencesGroup::builder().title(gettext("Tabs in a grid")).build();
    let most = panes::MAX_COLUMNS as f64;
    let grid_columns = adw::SpinRow::builder()
        .title(gettext("Columns"))
        .subtitle(gettext("With rows enough for the rest. Auto has about as many columns as rows"))
        .adjustment(&gtk::Adjustment::new(f64::from(now.grid_columns).clamp(0.0, most), 0.0, most, 1.0, 1.0, 0.0))
        .build();
    grid_columns.connect_output(|row| {
        if row.value() >= 1.0 {
            return false;
        }
        row.set_text(&pgettext("how many columns", "Auto"));
        true
    });
    let columns_now = change.clone();
    grid_columns.connect_value_notify(move |row| {
        let columns = row.value() as u32;
        columns_now(&|l| l.grid_columns = columns);
    });
    grid.add(&grid_columns);

    let pane_group = adw::PreferencesGroup::builder()
        .title(gettext("Panes"))
        .description(gettext("Hidden headers appear over the top of their pane while the pointer is at its top edge."))
        .build();
    let keep_room = pictured(
        &gettext("Keep room for headers"),
        &gettext(
            "The other panes keep an empty strip where their header goes, so panes keep their sizes as the focus \
         moves",
        ),
        |l| &mut l.pane_headers_keep_room,
        |pen, _, keep| sketch::header_room(pen, keep),
    );
    let without = adw::ExpanderRow::builder()
        .title(gettext("Headers only at the top edge"))
        .subtitle(gettext("For these kinds of pane, whichever pane has the focus"))
        .build();
    // Each shows only for the choices it changes anything for.
    let show_for = {
        let (keep_room, without) = (keep_room.downgrade(), without.downgrade());
        move |shown: settings::PaneHeaders| {
            if let (Some(keep_room), Some(without)) = (keep_room.upgrade(), without.upgrade()) {
                keep_room.set_visible(shown == settings::PaneHeaders::Focused);
                without.set_visible(shown != settings::PaneHeaders::TopEdge);
            }
        }
    };
    show_for(now.pane_headers);
    let headers_shown = change.clone();
    pane_group.add(&sketch::choice(
        &sketches,
        &gettext("Headers"),
        "",
        &[
            (settings::PaneHeaders::Always, &gettext("Above every pane")),
            (settings::PaneHeaders::Focused, &gettext("Above the pane with the focus in its tab")),
            (settings::PaneHeaders::TopEdge, &gettext("Only while the pointer is at a pane's top edge")),
        ],
        now.pane_headers,
        move |chosen| {
            headers_shown(&|l| l.pane_headers = chosen);
            show_for(chosen);
        },
        sketch::pane_headers,
    ));
    pane_group.add(&keep_room);
    for kind in panes::Kind::ALL {
        let row = adw::SwitchRow::builder()
            .title(kind.label())
            .active(now.pane_headers_off.iter().any(|k| k == kind.name()))
            .build();
        let change = change.clone();
        row.connect_active_notify(move |row| {
            let off = row.is_active();
            change(&|l| {
                l.pane_headers_off.retain(|k| k != kind.name());
                if off {
                    l.pane_headers_off.push(kind.name().to_string());
                }
            });
        });
        without.add_row(&row);
    }
    pane_group.add(&without);
    let stack = change.clone();
    pane_group.add(&sketch::choice(
        &sketches,
        // Translators: Where a stack of panes has its tabs. Not an action.
        &gettext("Stack tabs"),
        &gettext(
            "Where a stack of panes starts with its tabs. The button in its header moves its own, and new stacks start \
         as the last was set",
        ),
        &[
            (settings::StackTabs::Top, &gettext("Along the header, where the title is")),
            (settings::StackTabs::Left, &gettext("Down the left of the stack")),
            (settings::StackTabs::Right, &gettext("Down the right of the stack")),
            (
                settings::StackTabs::Accordion,
                // Translators: The pane in front shows under its own header.
                &gettext("Every pane's header in view, the one in front open under its own"),
            ),
        ],
        now.stack_tabs,
        move |chosen| stack(&|l| l.stack_tabs = chosen),
        sketch::stack_tabs,
    ));
    pane_group.add(&switch(
        &gettext("Mouse side buttons go back and forward"),
        // Translators: Under "Side buttons go back and forward", which goes
        // before it. Back and Forward are commands.
        &gettext("Through the panes used, as Back and Forward do. Browsers and applications keep them for their pages"),
        |l| &mut l.side_buttons,
    ));
    pane_group.add(&switch(
        &gettext("Focus follows the pointer"),
        &gettext("Moving the pointer into a pane gives it the focus"),
        |l| &mut l.focus_follows_mouse,
    ));
    let manual = adw::PreferencesGroup::builder().title(gettext("Tabs arranged by hand")).build();
    let even = change.clone();
    manual.add(&choice_row(
        &gettext("Even out panes"),
        &gettext("As a pane opens or closes in a Manual tab, the panes of each row and column share it evenly again"),
        &[
            (
                settings::EvenPanes::Off,
                &gettext("A new pane takes half of the one it splits, and a closed one's space goes beside it"),
            ),
            (
                settings::EvenPanes::KeepDragged,
                &gettext("Dividers you've dragged or moved with the keys stay where you put them"),
            ),
            (settings::EvenPanes::All, &gettext("Every divider moves, those you've placed too")),
        ],
        now.even_panes,
        move |chosen: settings::EvenPanes| even(&|l| l.even_panes = chosen),
    ));

    let splitting = adw::PreferencesGroup::builder()
        .title(pgettext("a heading", "Splitting"))
        .description(gettext(
            "The header bar's split buttons, and letting go of a keyboard split's keys, make a terminal. For the \
             kinds of pane switched on here they make another pane like the one split instead. Splitting a \
             terminal always makes a terminal.",
        ))
        .build();
    for (name, title, subtitle) in [
        (
            "connection",
            gettext("Connection panes"),
            // Translators: What a new connection pane is, made by splitting
            // one: that one is the pane split.
            gettext("Connected to the same connection, while that one is"),
        ),
        (
            "browser",
            gettext("Browsers"),
            // Translators: What a new browser is at, made by splitting one.
            gettext("At the same page"),
        ),
        (
            "viewer",
            gettext("Viewers"),
            // Translators: What a new viewer does, made by splitting one.
            gettext("Showing the same file"),
        ),
        (
            "editor",
            gettext("Editors"),
            // Translators: Where a new editor is, made by splitting one.
            gettext("In the same directory"),
        ),
        (
            "app",
            gettext("Application panes"),
            // Translators: What a new application pane does, made by splitting
            // one.
            gettext("Running the same program"),
        ),
        (
            settings::SPLIT_TYPES,
            gettext("Pane types of your own"),
            // Translators: What splitting a pane of a type of your own makes.
            gettext("Another of the same type"),
        ),
    ] {
        let row = adw::SwitchRow::builder()
            .title(title)
            .subtitle(subtitle)
            .active(now.split_alike.iter().any(|alike| alike == name))
            .build();
        let change = change.clone();
        row.connect_active_notify(move |row| {
            let on = row.is_active();
            change(&|l| {
                l.split_alike.retain(|alike| alike != name);
                if on {
                    l.split_alike.push(name.to_string());
                }
            });
        });
        splitting.add(&row);
    }

    // How the window and its panes look, beyond how they're laid out.
    let look = adw::PreferencesGroup::builder().title(pgettext("a heading", "Look")).build();
    let opacity = percent_row(
        &gettext("Pane opacity"),
        &gettext(
            "Below 100%, the desktop shows through the panes. Ghostty, Kitty, and the other terminals draw their own",
        ),
        now.opacity,
        terminal::MIN_OPACITY,
    );
    let chrome = percent_row(
        &gettext("Header bar and sidebar opacity"),
        &gettext("Below 100%, the desktop shows through the header bar, the tab bar, and the sidebars"),
        now.chrome_opacity,
        terminal::MIN_OPACITY,
    );
    let dim = percent_row(&gettext("Dim unfocused panes"), "", now.dim.min(look::MAX_DIM), 0);
    dim.adjustment().set_upper(f64::from(look::MAX_DIM));
    let set = {
        let (change, profile) = (change.clone(), profile.clone());
        let (opacity, chrome, dim) = (opacity.downgrade(), chrome.downgrade(), dim.downgrade());
        move || {
            let (Some(opacity), Some(chrome), Some(dim)) = (opacity.upgrade(), chrome.upgrade(), dim.upgrade()) else {
                return;
            };
            let (opacity, chrome, dim) = (opacity.value() as u32, chrome.value() as u32, dim.value() as u32);
            change(&|l| {
                l.opacity = opacity;
                l.chrome_opacity = chrome;
                l.dim = dim;
            });
            profile.terminals.apply_all();
        }
    };
    let (set_opacity, set_chrome) = (set.clone(), set.clone());
    opacity.connect_value_notify(move |_| set_opacity());
    chrome.connect_value_notify(move |_| set_chrome());
    dim.connect_value_notify(move |_| set());
    look.add(&opacity);
    look.add(&chrome);
    const BLURS: Text = gettext_noop(
        "What shows through the background is blurred, on desktops that can, such as GNOME 51, KDE \
                         Plasma 6.7, and niri 26.04",
    );
    let blur_behind = switch(&gettext("Blur behind the window"), &BLURS.get(), |l| &mut l.blur_behind);
    // It only blurs while something shows through, which the Terminals
    // tab's spanning picture stops.
    let blur_shown = {
        let (row, opacity, chrome, profile) =
            (blur_behind.downgrade(), opacity.downgrade(), chrome.downgrade(), profile.clone());
        move || {
            let (Some(row), Some(opacity), Some(chrome)) = (row.upgrade(), opacity.upgrade(), chrome.upgrade()) else {
                return;
            };
            let spanned = {
                let settings = profile.settings.borrow();
                !settings.terminal_background_image.trim().is_empty()
                    && settings.terminal_image_fit == settings::ImageFit::Span
            };
            let (sensitive, subtitle) = if !look::desktop_blurs() {
                (false, gettext("This desktop doesn't blur what shows through windows"))
            } else if spanned {
                (false, gettext("The terminals' background image spans the window, so nothing shows through"))
            } else {
                (opacity.value() < 100.0 || chrome.value() < 100.0, BLURS.get())
            };
            row.set_sensitive(sensitive);
            row.set_subtitle(&subtitle);
        }
    };
    blur_shown();
    let (blur_opacity, blur_chrome) = (blur_shown.clone(), blur_shown.clone());
    opacity.connect_value_notify(move |_| blur_opacity());
    chrome.connect_value_notify(move |_| blur_chrome());
    blur_behind.connect_map(move |_| blur_shown());
    look.add(&blur_behind);
    look.add(&switch(
        &gettext("Blur behind dialogs"),
        &gettext("The panes behind the palette, Go To, a peek, a preview, a dialog, and the expo are blurred"),
        |l| &mut l.blur_dialogs,
    ));
    // A length in pixels, from none to `most`.
    let pixels = |title: &str, subtitle: &str, most: u32, on: fn(&mut Layout) -> &mut u32| {
        let value = (*on(&mut now.clone())).min(most);
        let row = adw::SpinRow::builder()
            .title(title)
            .subtitle(subtitle)
            .adjustment(&gtk::Adjustment::new(f64::from(value), 0.0, f64::from(most), 1.0, 4.0, 0.0))
            .build();
        let change = change.clone();
        row.connect_value_notify(move |row| {
            let value = row.value() as u32;
            change(&|l| *on(l) = value);
        });
        row
    };
    let gaps = pixels(
        &gettext("Gaps"),
        &gettext(
            "Pixels between panes and around them, where the window's background shows. With none, a line parts them",
        ),
        look::MAX_GAPS,
        |l| &mut l.gaps,
    );
    look.add(&gaps);
    let corners = pixels(
        &gettext("Rounded corners"),
        &gettext("How round panes' corners are, in pixels, with gaps between them"),
        look::MAX_CORNERS,
        |l| &mut l.corners,
    );
    look.add(&corners);
    look.add(&pixels(
        &gettext("Terminal padding"),
        &gettext("Pixels between a built-in terminal's text and the edges of its pane"),
        look::MAX_PADDING,
        |l| &mut l.terminal_padding,
    ));

    let focus = adw::PreferencesGroup::builder().title(pgettext("a heading", "Focus")).build();
    let border = pixels(
        &pgettext("around a pane", "Border"),
        &gettext("How wide the border around the focused pane is, in pixels"),
        look::MAX_BORDER,
        |l| &mut l.border,
    );
    focus.add(&border);
    let gradient = gradient_row(&now, change.clone());
    focus.add(&gradient);
    let glow = pixels(
        &pgettext("around a pane", "Glow"),
        &gettext("How far the focused pane glows into the gaps around it, in pixels"),
        look::MAX_GLOW,
        |l| &mut l.glow,
    );
    focus.add(&glow);
    // What only shows along with a gap or a border.
    let shows = {
        let (gaps, border) = (gaps.downgrade(), border.downgrade());
        let (corners, gradient, glow) = (corners.downgrade(), gradient.downgrade(), glow.downgrade());
        move || {
            let (Some(gaps), Some(border)) = (gaps.upgrade(), border.upgrade()) else {
                return;
            };
            let gaps = gaps.value() > 0.0;
            if let Some(corners) = corners.upgrade() {
                corners.set_sensitive(gaps);
            }
            if let Some(glow) = glow.upgrade() {
                glow.set_sensitive(gaps);
            }
            if let Some(gradient) = gradient.upgrade() {
                gradient.set_sensitive(border.value() > 0.0);
            }
        }
    };
    shows();
    for row in [&gaps, &border] {
        let shows = shows.clone();
        row.connect_value_notify(move |_| shows());
    }
    let motion = change.clone();
    let border_motion = choice_row(
        &gettext("Border as the focus moves"),
        // Translators: Under "Border as the focus moves", which goes before
        // it.
        &gettext("Not as a pane opens or closes, which shows where the focus went"),
        &[
            // Translators: How the active pane's border moves: it glides.
            (settings::BorderMotion::Glides, &gettext("From the pane that had the focus to the one that has it")),
            (
                settings::BorderMotion::Fades,
                // Translators: How the active pane's border moves: it fades.
                &gettext("Out on the pane that had the focus, and in on the one that has it"),
            ),
            // Translators: How the active pane's border moves: it jumps.
            (settings::BorderMotion::Jumps, &gettext("To the pane that has the focus, at once")),
        ],
        now.border_motion,
        move |chosen: settings::BorderMotion| motion(&|l| l.border_motion = chosen),
    );
    focus.add(&border_motion);
    focus.add(&dim);
    // A share in percent, from none to `most`.
    let share = |title: &str, subtitle: &str, most: u32, on: fn(&mut Layout) -> &mut u32| {
        let row = percent_row(title, subtitle, (*on(&mut now.clone())).min(most), 0);
        row.adjustment().set_upper(f64::from(most));
        let change = change.clone();
        row.connect_value_notify(move |row| {
            let value = row.value() as u32;
            change(&|l| *on(l) = value);
        });
        row
    };
    focus.add(&share(
        &gettext("Fade unfocused panes"),
        &gettext("What's behind them shows through"),
        look::MAX_FADE,
        |l| &mut l.fade,
    ));
    focus.add(&share(
        &gettext("Desaturate unfocused panes"),
        // Translators: They are the panes that aren't active.
        &gettext("They lose their color, towards gray"),
        100,
        |l| &mut l.desaturate,
    ));

    let motion = adw::PreferencesGroup::builder()
        .title(pgettext("a heading", "Motion"))
        // Translators: After what an animation does. Animations is the name of
        // a setting, and Appearance of a page of Preferences.
        .description(gettext("While Animations, on the Appearance page, lets Insulr animate."))
        .build();
    let speed = adw::SpinRow::builder()
        .title(gettext("Animation speed"))
        .subtitle(gettext("In percent: 200% takes half as long"))
        .adjustment(&gtk::Adjustment::new(
            f64::from(now.animation_speed.clamp(look::SLOWEST, look::FASTEST)),
            f64::from(look::SLOWEST),
            f64::from(look::FASTEST),
            25.0,
            50.0,
            0.0,
        ))
        .build();
    let set_speed = change.clone();
    speed.connect_value_notify(move |row| {
        let percent = row.value() as u32;
        set_speed(&|l| l.animation_speed = percent);
    });
    motion.add(&speed);
    let gliding = switch(
        &gettext("Panes glide"),
        // Translators: Under "Panes glide", which goes before it.
        &gettext("To their places as they open, close, move, and change size"),
        |l| &mut l.animate_panes,
    );
    motion.add(&gliding);
    let sliding = switch(
        &gettext("Stacks slide"),
        &gettext("The pane coming in front of a stack slides in from the side of its tab"),
        |l| &mut l.animate_stacks,
    );
    motion.add(&sliding);
    // What does nothing while Insulr doesn't animate.
    let moving: Vec<glib::WeakRef<gtk::Widget>> =
        [speed.upcast_ref::<gtk::Widget>(), gliding.upcast_ref(), sliding.upcast_ref(), border_motion.upcast_ref()]
            .into_iter()
            .map(|row| row.downgrade())
            .collect();
    let animate = move |gtk_settings: &gtk::Settings| {
        for row in moving.iter().filter_map(|row| row.upgrade()) {
            row.set_sensitive(gtk_settings.is_gtk_enable_animations());
        }
    };
    let gtk_settings = motion.settings();
    animate(&gtk_settings);
    let animating = std::cell::Cell::new(Some(gtk_settings.connect_gtk_enable_animations_notify(animate)));
    motion.connect_destroy(move |_| {
        if let Some(handler) = animating.take() {
            gtk_settings.disconnect(handler);
        }
    });

    let usage = adw::PreferencesGroup::builder()
        .title(gettext("Resource usage"))
        .description(gettext("Where to show what panes' processes use."))
        .build();
    usage.add(&switch(&gettext("Pane headers"), "", |l| &mut l.usage_in_panes));
    usage.add(&switch(&gettext("Tab sidebar"), "", |l| &mut l.usage_in_tabs));
    usage.add(&switch(
        &gettext("Tab figures on a second line"),
        &gettext("Under each tab's name. Beside it, a tab given a name of its own hides them when both don't fit"),
        |l| &mut l.usage_tabs_below,
    ));
    usage.add(&switch(&gettext("Workspace list"), "", |l| &mut l.usage_in_workspaces));
    usage.add(&switch(&gettext("Header bar"), "", |l| &mut l.usage_in_profiles));
    let figures = adw::PreferencesGroup::builder()
        .title(gettext("Resource usage figures"))
        .description(gettext("What those show. Resource Usage itself shows them all."))
        .build();
    figures
        // Translators: Top is a program, and %CPU a column of its.
        .add(&switch("CPU", &gettext("The share of one core the processes use, as top's %CPU"), |l| &mut l.usage_cpu));
    // Translators: Top is a program, and RES a column of its.
    let resident = gettext("The memory the processes have resident, as top's RES");
    figures.add(&switch(&gettext("Memory"), &resident, |l| &mut l.usage_memory));
    figures.add(&switch(
        &gettext("Processes"),
        // Translators: Under "Processes", which goes before it.
        &gettext("How many in pane headers, and how many panes in tab rows"),
        |l| &mut l.usage_processes,
    ));
    figures.add(&switch(
        &gettext("Listening ports"),
        // Translators: Under "Listening ports", which goes before it.
        &gettext("Their numbers in pane headers, and a mark in tab rows, while there are any"),
        |l| &mut l.usage_ports,
    ));

    let page = adw::PreferencesPage::builder()
        .name("window")
        .title(gettext("Window"))
        .icon_name("preferences-desktop-display-symbolic")
        .build();
    for group in [&sidebars, &header, &tabs, &pane_group, &look, &focus, &motion, &usage, &figures] {
        page.add(group);
    }
    page.add(&other_hosts_group(app, profile));
    let arrangements = adw::PreferencesPage::builder()
        .name("arrangements")
        .title(gettext("Arrangements"))
        .icon_name("view-grid-symbolic")
        .build();
    for group in [&new_tabs, &columns, &arranged, &grid, &manual, &splitting] {
        arrangements.add(group);
    }
    (page, arrangements)
}

/// Whether the focused pane's border runs from the accent color into
/// another, and which.
fn gradient_row(now: &Layout, change: ChangeLayout) -> adw::ExpanderRow {
    let chosen = profiles::color(now.border_gradient.trim());
    let row = adw::ExpanderRow::builder()
        .title(gettext("Gradient border"))
        .subtitle(gettext("The border runs from the accent color into another"))
        .show_enable_switch(true)
        .enable_expansion(chosen.is_some())
        .build();
    // A violet to start from, as it sits well beside every accent color.
    let button = gtk::ColorDialogButton::builder()
        .dialog(&gtk::ColorDialog::builder().title(gettext("Gradient Border")).with_alpha(false).build())
        .rgba(&chosen.unwrap_or(gtk::gdk::RGBA::new(0.57, 0.25, 0.67, 1.0)))
        .valign(gtk::Align::Center)
        .build();
    a11y::name(&button, &gettext("Gradient Border"));
    // Translators: The gradient border's second color, which its first runs
    // into.
    let into = adw::ActionRow::builder().title(gettext("Runs into")).build();
    into.add_suffix(&button);
    row.add_row(&into);
    let set = {
        let (row, button) = (row.downgrade(), button.downgrade());
        move || {
            let (Some(row), Some(button)) = (row.upgrade(), button.upgrade()) else { return };
            let color = if row.enables_expansion() { profiles::hex(button.rgba()) } else { String::new() };
            change(&|l| l.border_gradient = color.clone());
        }
    };
    let on_switch = set.clone();
    row.connect_enable_expansion_notify(move |_| on_switch());
    button.connect_rgba_notify(move |_| set());
    row
}

/// Profile `profile`'s other machines, whose memory, CPU and disk show with
/// this computer's, each a name and the command that runs sh there.
fn other_hosts_group(app: &Rc<App>, profile: &Rc<Profile>) -> adw::PreferencesGroup {
    let add = gtk::Button::builder()
        .child(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label(gettext("Add")).build())
        .css_classes(["flat"])
        .build();
    let group = adw::PreferencesGroup::builder()
        // Translators: Other machines, whose usage shows too.
        .title(gettext("Other hosts"))
        .description(gettext(
            // Translators: Host is the name of the entry for this computer,
            // which stays as it is, and Resource Usage a window. Their is the
            // other machines'. sh, ssh devbox sh, and docker exec -i box sh
            // are commands.
            "Their memory, CPU, and disk show under Host, at the bottom of the sidebar and in Resource Usage. Each \
             command runs sh on the host, reading what to run from its input, such as ssh devbox sh or docker exec \
             -i box sh. A connection that reports its usage from inside shows there too while it does.",
        ))
        .header_suffix(&add)
        .build();
    let hosts = Rc::new(RefCell::new(profile.settings.borrow().usage_hosts.clone()));
    let rows: Rc<RefCell<Vec<adw::ExpanderRow>>> = Rc::default();
    type Fill = Rc<RefCell<Option<Box<dyn Fn(Option<usize>)>>>>;
    let fill: Fill = Rc::default();
    let save = {
        let (app, profile, hosts) = (Rc::downgrade(app), profile.clone(), hosts.clone());
        move || {
            let result = {
                let mut settings = profile.settings.borrow_mut();
                settings.usage_hosts = hosts.borrow().clone();
                settings.save()
            };
            if let Some(app) = app.upgrade() {
                if let Err(e) = result {
                    app.toast(&e);
                }
                app.sync_hosts();
            }
        }
    };
    let filler = {
        // Weak, as the closure is kept in `fill` itself.
        let (group, hosts, rows, fill_again, save) =
            (group.downgrade(), hosts.clone(), rows.clone(), Rc::downgrade(&fill), save.clone());
        move |open: Option<usize>| {
            let Some(group) = group.upgrade() else { return };
            for row in rows.borrow_mut().drain(..) {
                group.remove(&row);
            }
            for (i, host) in hosts.borrow().iter().enumerate() {
                let row = adw::ExpanderRow::builder()
                    // Translators: Another machine whose usage shows too,
                    // until it has a name.
                    .title(if host.name.is_empty() { gettext("New host") } else { host.name.clone() })
                    .subtitle(&host.command)
                    .use_markup(false)
                    .expanded(open == Some(i))
                    .build();
                let field = |title: &str, value: &str, set: fn(&mut settings::OtherHost, String)| {
                    let entry = adw::EntryRow::builder().title(title).text(value).show_apply_button(true).build();
                    let (hosts, save) = (hosts.clone(), save.clone());
                    let shown = row.downgrade();
                    entry.connect_apply(move |entry| {
                        if let Some(host) = hosts.borrow_mut().get_mut(i) {
                            set(host, entry.text().trim().to_string());
                            if let Some(row) = shown.upgrade() {
                                row.set_title(&if host.name.is_empty() {
                                    gettext("New host")
                                } else {
                                    host.name.clone()
                                });
                                row.set_subtitle(&host.command);
                            }
                        }
                        save();
                    });
                    row.add_row(&entry);
                };
                field(&gettext("Name"), &host.name, |h, v| h.name = v);
                // Translators: Before a command, which runs sh on the other
                // machine. sh is a command too.
                field(&gettext("Runs sh there with"), &host.command, |h, v| h.command = v);
                let delete =
                    adw::ButtonRow::builder().title(gettext("Delete")).css_classes(["destructive-action"]).build();
                let (hosts, save, fill) = (hosts.clone(), save.clone(), fill_again.clone());
                delete.connect_activated(move |delete| {
                    // Once: its index is stale until the rows are made again.
                    delete.set_sensitive(false);
                    if i < hosts.borrow().len() {
                        hosts.borrow_mut().remove(i);
                    }
                    save();
                    let fill = fill.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(fill) = fill.upgrade()
                            && let Some(fill) = fill.borrow().as_ref()
                        {
                            fill(None);
                        }
                    });
                });
                row.add_row(&delete);
                group.add(&row);
                rows.borrow_mut().push(row);
            }
        }
    };
    *fill.borrow_mut() = Some(Box::new(filler));
    if let Some(fill) = fill.borrow().as_ref() {
        fill(None);
    }
    add.connect_clicked(move |_| {
        let count = {
            let mut hosts = hosts.borrow_mut();
            hosts.push(settings::OtherHost::default());
            hosts.len()
        };
        if let Some(fill) = fill.borrow().as_ref() {
            fill(Some(count - 1));
        }
    });
    group
}

/// A toggle for each of `T`'s choices, with a tooltip for those `tips`
/// gives one.
fn toggles<T: Choice>(tips: &[(T, &str)]) -> adw::ToggleGroup {
    let group = adw::ToggleGroup::builder().valign(gtk::Align::Center).build();
    for c in T::ALL {
        let toggle = adw::Toggle::builder().name(c.name()).label(c.label());
        let tip = tips.iter().find(|(of, _)| of == c).map(|(_, tip)| *tip);
        group.add(if let Some(tip) = tip { toggle.tooltip(tip) } else { toggle }.build());
    }
    group
}

/// A row that picks one of `T`'s choices with toggles, calling `chosen`
/// with each one picked. `tips` are the choices' tooltips.
fn choice_row<T: Choice>(
    title: &str,
    subtitle: &str,
    tips: &[(T, &str)],
    current: T,
    chosen: impl Fn(T) + 'static,
) -> adw::ActionRow {
    let group = toggles(tips);
    group.set_active_name(Some(current.name()));
    group.connect_active_name_notify(move |group| chosen(T::from_name(&group.active_name().unwrap_or_default())));
    let row = adw::ActionRow::builder().title(title).build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row.add_suffix(&unsqueezed(group));
    row
}

/// Sets `row`'s subtitle to `subtitle`, after `note` when there is one.
fn with_note(row: &impl IsA<adw::ActionRow>, subtitle: &str, note: Option<String>) {
    let row = row.upcast_ref::<adw::ActionRow>();
    match note {
        Some(note) => row.set_subtitle(&i18n::notes(&[note.as_str(), subtitle])),
        None => row.set_subtitle(subtitle),
    }
}

/// Profile `profile`'s pages of Preferences, its own tabs there, and what
/// saves what's changed on them as Preferences close.
fn profile_pages(app: &Rc<App>, profile: &Rc<Profile>, prefs: &Prefs) -> (Vec<adw::PreferencesPage>, Rc<dyn Fn()>) {
    let profile = profile.clone();
    let new_page = |name: &str, title: &str, icon: &str| {
        adw::PreferencesPage::builder().name(name).title(title).icon_name(icon).build()
    };

    // Saves an edit to the profile's settings; errors become toasts.
    let edit = {
        let (app, profile) = (Rc::downgrade(app), profile.clone());
        move |f: &dyn Fn(&mut settings::Settings)| {
            let result = {
                let mut settings = profile.settings.borrow_mut();
                f(&mut settings);
                settings.save()
            };
            if let (Err(e), Some(app)) = (result, app.upgrade()) {
                app.toast(&e);
            }
        }
    };
    let shared_edit: Rc<Edit> = Rc::new(edit.clone());

    // General.
    let style = style_row(app, &profile);
    let appearance = adw::PreferencesGroup::builder().title(gettext("Appearance")).build();
    appearance.add(&style);
    let interface_font = font_row(
        app,
        &profile,
        &gettext("Interface font"),
        &gettext("Defaults to the desktop's font"),
        |s| &mut s.interface_font,
        false,
    );
    appearance.add(&interface_font);
    appearance.add(&animations_row(&Rc::downgrade(app), &profile, shared_edit.clone()));

    let keep = keep_panes_row(&profile, edit.clone());
    let end_leftovers = adw::SwitchRow::builder()
        .title(gettext("End what's left when a terminal closes"))
        .subtitle(gettext("Stops programs that outlive closing their terminal, such as nohup jobs, a second later. Applies to new terminals"))
        .active(profile.settings.borrow().end_leftovers)
        .build();
    let edit_leftovers = edit.clone();
    end_leftovers.connect_active_notify(move |row| {
        let on = row.is_active();
        edit_leftovers(&|s| s.end_leftovers = on);
    });
    let session = adw::PreferencesGroup::builder().title(pgettext("a heading", "Session")).build();
    session.add(&keep);
    session.add(&end_leftovers);

    let general = new_page("appearance", &gettext("Appearance"), "preferences-desktop-appearance-symbolic");
    general.add(&appearance);

    // Terminals.
    let (which_terminal, terminal_choice) = terminal_row(&profile, true);
    let custom_terminal = command_row(
        // Translators: foot is a command, typed as it is.
        &gettext("Command, such as foot"),
        &profile.settings.borrow().custom_terminal,
        true,
        edit.clone(),
        |s, text| s.custom_terminal = text,
    );
    let custom_terminal_exec = command_row(
        // Translators: The terminal's option for the command to run. -e is
        // typed as it is.
        &gettext("Execute option, such as -e"),
        &profile.settings.borrow().custom_terminal_exec,
        false,
        edit.clone(),
        |s, text| s.custom_terminal_exec = text,
    );
    let login_shells = switch_row(
        &gettext("Login shells"),
        // Translators: ~/.profile is a file.
        &gettext("Shells read ~/.profile as they start, for a desktop that doesn't. Applies to new terminals"),
        profile.settings.borrow().login_shells,
        edit.clone(),
        |s, on| s.login_shells = on,
    );
    let shell_integration = switch_row(
        &gettext("Shell integration"),
        &integration_note(insulr_core::integration::vte_sh().as_deref()),
        profile.settings.borrow().shell_integration,
        edit.clone(),
        |s, on| s.shell_integration = on,
    );
    let term_program = command_row(
        // Translators: TERM_PROGRAM is an environment variable.
        &gettext("TERM_PROGRAM, empty for none"),
        &profile.settings.borrow().term_program,
        false,
        edit.clone(),
        |s, text| s.term_program = text,
    );
    let terminals = adw::PreferencesGroup::builder().title(gettext("Terminals")).build();
    terminals.add(&which_terminal);
    terminals.add(&custom_terminal);
    terminals.add(&custom_terminal_exec);
    terminals.add(&login_shells);
    terminals.add(&shell_integration);
    terminals.add(&term_program);

    let (scheme, scheme_preview) = Schemes::rows(&profile, shared_edit.clone(), prefs);
    let terminal_font = font_row(
        app,
        &profile,
        &gettext("Font"),
        &gettext("Defaults to the desktop's monospace font"),
        |s| &mut s.terminal_font,
        true,
    );
    let scrollback = adw::SpinRow::builder()
        .title(gettext("Scrollback"))
        .subtitle(gettext(
            "Lines kept per terminal. Terminals kept while Insulr is closed get this many back when it reopens \
             them, up to 100,000",
        ))
        .adjustment(&gtk::Adjustment::new(
            f64::from(profile.settings.borrow().terminal_scrollback),
            0.0,
            f64::from(MAX_SCROLLBACK),
            1000.0,
            10_000.0,
            0.0,
        ))
        .build();
    let (edit_scrollback, scrollback_profile) = (edit.clone(), profile.clone());
    scrollback.connect_value_notify(move |row| {
        let lines = row.value().clamp(0.0, f64::from(MAX_SCROLLBACK)) as u32;
        edit_scrollback(&|s| s.terminal_scrollback = lines);
        scrollback_profile.terminals.apply_all();
    });
    // Each applies to open terminals at once.
    let restyle = {
        let (edit, profile) = (edit.clone(), profile.clone());
        move |f: &dyn Fn(&mut settings::Settings)| {
            edit(f);
            profile.terminals.apply_all();
        }
    };
    let restyle_cursor = restyle.clone();
    let cursor = choice_row(
        &gettext("Cursor shape"),
        "",
        &[],
        profile.settings.borrow().terminal_cursor,
        move |shape: CursorShape| restyle_cursor(&|s| s.terminal_cursor = shape),
    );
    let restyle_blink = restyle.clone();
    let blink = choice_row(
        &gettext("Cursor blinking"),
        "",
        &[(CursorBlink::System, &gettext("Follows the desktop's setting"))],
        profile.settings.borrow().terminal_cursor_blink,
        move |blink: CursorBlink| restyle_blink(&|s| s.terminal_cursor_blink = blink),
    );
    let restyle_bell = restyle.clone();
    let bell = choice_row(
        &pgettext("a terminal", "Bell"),
        &gettext("Also when a program in an application pane asks for attention"),
        &[
            (Bell::Mark, &gettext("Flashes the pane, or marks it when it's out of sight")),
            (Bell::Sound, &gettext("Marks the pane and plays the desktop's alert sound")),
        ],
        profile.settings.borrow().terminal_bell,
        move |bell: Bell| restyle_bell(&|s| s.terminal_bell = bell),
    );
    let restyle_program = restyle.clone();
    let program_background = choice_row(
        &gettext("Program background"),
        &gettext("Where the color a full-screen program such as Neovim draws its text on also shows"),
        &[
            (ProgramBackground::Padding, &gettext("Fills the space around the text")),
            (ProgramBackground::Header, &gettext("Fills the space around the text, and the pane's header")),
            (ProgramBackground::Off, &gettext("The scheme's background stays around the text")),
        ],
        profile.settings.borrow().terminal_program_background,
        move |chosen: ProgramBackground| restyle_program(&|s| s.terminal_program_background = chosen),
    );
    let tint = percent_row(&gettext("Profile color in the background"), "", profile.settings.borrow().terminal_tint, 0);
    let restyle_tint = restyle.clone();
    tint.connect_value_notify(move |row| {
        let percent = row.value() as u32;
        restyle_tint(&|s| s.terminal_tint = percent);
    });
    let builtin_terminal = adw::PreferencesGroup::builder().title(gettext("Built-in terminal")).build();
    builtin_terminal.add(&scheme);
    builtin_terminal.add(&scheme_preview);
    builtin_terminal.add(&tint);
    builtin_terminal.add(&program_background);
    builtin_terminal.add(&terminal_font);
    builtin_terminal.add(&scrollback);
    builtin_terminal.add(&cursor);
    builtin_terminal.add(&blink);
    builtin_terminal.add(&bell);
    let title =
        adw::EntryRow::builder().title(gettext("Pane title")).text(&profile.settings.borrow().terminal_title).build();
    let restyle_title = restyle.clone();
    title.connect_changed(move |row| {
        let text = row.text().to_string();
        restyle_title(&|s| s.terminal_title = text.clone());
    });
    title.add_suffix(&title_variables(&title));
    builtin_terminal.add(&title);
    // Off where it can't be on, rather than on and grayed out.
    let images = switch_row(
        &gettext("SIXEL images"),
        &gettext("Show images from programs such as chafa and yazi"),
        profile.settings.borrow().terminal_sixel && terminal::draws_sixel(),
        restyle.clone(),
        |s, on| s.terminal_sixel = on,
    );
    if !terminal::draws_sixel() {
        images.set_sensitive(false);
        images.set_subtitle(&gettext("The installed VTE was built without SIXEL support"));
    }
    builtin_terminal.add(&images);

    // A picture behind the text, or behind the whole window.
    let restyle_look = {
        let (restyle, app) = (restyle.clone(), Rc::downgrade(app));
        move |f: &dyn Fn(&mut settings::Settings)| {
            restyle(f);
            if let Some(app) = app.upgrade() {
                app.apply_looks();
            }
        }
    };
    let image = adw::ActionRow::builder().title(gettext("Background image")).build();
    let choose = gtk::Button::builder().label(gettext("Choose…")).valign(gtk::Align::Center).build();
    let clear = gtk::Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text(gettext("No image"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    image.add_suffix(&clear);
    image.add_suffix(&choose);
    let fit = sketch::choice(
        &sketch::Sketches::default(),
        &gettext("Image fit"),
        "",
        &[(
            ImageFit::Span,
            &gettext("Behind the whole window, each terminal showing its part, and the gaps between panes"),
        )],
        profile.settings.borrow().terminal_image_fit,
        glib::clone!(
            #[strong]
            restyle_look,
            move |fit: ImageFit| restyle_look(&|s| s.terminal_image_fit = fit)
        ),
        sketch::image_fit,
    );
    let opacity = percent_row(&gettext("Image opacity"), "", profile.settings.borrow().terminal_image_opacity, 0);
    let restyle_opacity = restyle.clone();
    opacity.connect_value_notify(move |row| {
        let percent = row.value() as u32;
        restyle_opacity(&|s| s.terminal_image_opacity = percent);
    });
    let blur = adw::SpinRow::builder()
        .title(gettext("Image blur"))
        .subtitle(gettext("How far the image is blurred"))
        .adjustment(&gtk::Adjustment::new(
            f64::from(profile.settings.borrow().terminal_image_blur.min(crate::backdrop::MAX_BLUR)),
            0.0,
            f64::from(crate::backdrop::MAX_BLUR),
            1.0,
            4.0,
            0.0,
        ))
        .build();
    let restyle_blur = restyle_look.clone();
    blur.connect_value_notify(move |row| {
        let radius = row.value() as u32;
        restyle_blur(&|s| s.terminal_image_blur = radius);
    });
    let show_image = {
        let (image, clear, fit, opacity, blur) =
            (image.downgrade(), clear.downgrade(), fit.downgrade(), opacity.downgrade(), blur.downgrade());
        let profile = profile.clone();
        move || {
            let path = profile.settings.borrow().terminal_background_image.clone();
            let set = !path.trim().is_empty();
            if let Some(image) = image.upgrade() {
                image.set_subtitle(&if set {
                    glib::markup_escape_text(&path).to_string()
                } else {
                    pgettext("an image", "None")
                });
            }
            let parts = [
                clear.upgrade().map(|w| w.upcast::<gtk::Widget>()),
                fit.upgrade().map(|w| w.upcast()),
                opacity.upgrade().map(|w| w.upcast()),
                blur.upgrade().map(|w| w.upcast()),
            ];
            for row in parts.into_iter().flatten() {
                row.set_visible(set);
            }
        }
    };
    show_image();
    let (restyle_clear, show) = (restyle_look.clone(), show_image.clone());
    clear.connect_clicked(move |_| {
        restyle_clear(&|s| s.terminal_background_image.clear());
        show();
    });
    choose.connect_clicked(glib::clone!(
        #[strong]
        restyle_look,
        #[strong]
        show_image,
        move |button| {
            let images = gtk::FileFilter::new();
            images.set_name(Some(&gettext("Images")));
            images.add_mime_type("image/*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&images);
            let chooser =
                gtk::FileDialog::builder().title(gettext("Background Image")).filters(&filters).modal(true).build();
            let window = button.root().and_downcast::<gtk::Window>();
            let (restyle, show) = (restyle_look.clone(), show_image.clone());
            chooser.open(window.as_ref(), None::<&gio::Cancellable>, move |result| {
                let Some(path) = result.ok().and_then(|f| f.path()) else { return };
                let path = path.display().to_string();
                restyle(&|s| s.terminal_background_image = path.clone());
                show();
            });
        }
    ));
    let background = adw::PreferencesGroup::builder()
        .title(pgettext("a heading", "Background"))
        // Translators: Look is the heading of a group of settings, and Window
        // of a page of Preferences.
        .description(gettext("The window's background opacity is under Look on the Window page."))
        .build();
    background.add(&image);
    background.add(&fit);
    background.add(&opacity);
    background.add(&blur);

    // Pasting, and typing secrets.
    let pasting = adw::PreferencesGroup::builder().title(gettext("Typing, pasting, and copying")).build();
    let edit_check = edit.clone();
    pasting.add(&choice_row(
        &gettext("Ask before pasting"),
        &gettext("Shows the text first, to edit or cancel"),
        &[
            // Translators: sudo is a command.
            (PasteCheck::Sudo, &gettext("Text with sudo in it")),
            // Translators: sudo is a command.
            (PasteCheck::Lines, &gettext("Text with sudo in it, or lines that would run at once")),
        ],
        profile.settings.borrow().paste_check,
        move |check: PasteCheck| edit_check(&|s| s.paste_check = check),
    ));
    pasting.add(&switch_row(
        // Translators: Whether to remove the $ or # a shell's prompt ends with
        // from the start of a command that's pasted.
        &gettext("Strip $ and # prompts"),
        "",
        profile.settings.borrow().paste_strip_prompt,
        edit.clone(),
        |s, on| s.paste_strip_prompt = on,
    ));
    pasting.add(&switch_row(
        &gettext("Trim trailing whitespace"),
        "",
        profile.settings.borrow().paste_strip_trailing,
        edit.clone(),
        |s, on| s.paste_strip_trailing = on,
    ));
    pasting.add(&switch_row(
        // Translators: Enter is a key, pressed in the terminal once the secret
        // is typed.
        &gettext("Press Enter after a secret"),
        // Translators: Type a Secret is an item of a terminal's menu, which
        // the setting is for.
        &gettext("For Type a Secret"),
        profile.settings.borrow().secret_enter,
        edit.clone(),
        |s, on| s.secret_enter = on,
    ));
    pasting.add(&switch_row(
        // Translators: Programs are allowed to copy. It copies nothing itself.
        &gettext("Let programs copy to the clipboard"),
        &gettext(
            // Translators: OSC 52 is what programs print to copy.
            "With OSC 52, as Neovim and tmux do, over ssh too, in terminals Insulr keeps running. Never reading it. A \
         pane's menu changes this for its own terminal",
        ),
        profile.settings.borrow().terminal_copy,
        restyle.clone(),
        |s, on| s.terminal_copy = on,
    ));
    pasting.add(&switch_row(
        &gettext("Pass on the click that activates a pane"),
        &gettext(
            // Translators: What happens while this setting is off.
            "Off, a left click on a terminal pane that isn't active only makes it active, so a program that reads the \
         mouse, such as vim or an agent, doesn't act on it",
        ),
        profile.settings.borrow().terminal_focus_click,
        edit.clone(),
        |s, on| s.terminal_focus_click = on,
    ));
    let edit_scope = edit.clone();
    pasting.add(&choice_row(
        &gettext("Synchronize Input reaches"),
        &gettext(
            "Its own tab's terminals, or those of every tab that synchronizes input in the workspace or the profile",
        ),
        &[
            (SyncScope::Tab, &gettext("The tab's terminals")),
            (
                SyncScope::Workspace,
                &gettext("The terminals of every tab of the workspace that synchronizes input, in every window"),
            ),
            (
                SyncScope::Profile,
                &gettext("The terminals of every tab of the profile that synchronizes input, in every window"),
            ),
        ],
        profile.settings.borrow().sync_scope,
        move |scope: SyncScope| edit_scope(&|s| s.sync_scope = scope),
    ));

    let links = Patterns::group(PatternList::Links, &profile, shared_edit.clone(), prefs);
    let triggers_group = Patterns::group(PatternList::Triggers, &profile, shared_edit.clone(), prefs);
    // What the choice of terminal shows, as the settings are now. The
    // built-in terminal's rows stay open whatever is picked: it stands in
    // for one that isn't installed, and its scrollback is what insulrd
    // keeps for the others.
    let show_terminal = {
        let (profile, row) = (profile.clone(), which_terminal.downgrade());
        let (custom, exec) = (custom_terminal.downgrade(), custom_terminal_exec.downgrade());
        move || {
            let settings = profile.settings.borrow();
            let other = settings.terminal == Terminal::Custom;
            for entry in [&custom, &exec].into_iter().filter_map(|r| r.upgrade()) {
                entry.set_visible(other);
            }
            if let Some(row) = row.upgrade() {
                with_note(
                    &row,
                    &gettext(
                        "The others run in application panes, with their own settings. Connection panes use the one \
                     picked too",
                    ),
                    fallbacks(&settings).terminal,
                );
            }
        }
    };
    show_terminal();
    let (edit_terminal, show) = (edit.clone(), show_terminal.clone());
    terminal_choice.connect_active_name_notify(move |group| {
        let terminal = Terminal::from_name(&group.active_name().unwrap_or_default());
        edit_terminal(&|s| s.terminal = terminal);
        show();
    });
    let show = show_terminal.clone();
    custom_terminal.connect_changed(move |_| show());

    let terminals_page = new_page("terminals", &gettext("Terminals"), "utilities-terminal-symbolic");
    // The profile's connection sources, which connection panes also open,
    // saved as Preferences close.
    // Only the sources: their dialog says what sources are.
    let connections_page = new_page("connections", &gettext("Connections"), "network-server-symbolic");
    let file_links = adw::ComboRow::builder()
        .title(gettext("File links"))
        .subtitle(gettext(
            "What a Ctrl+click on a file's path does in a connection pane, where the file is on the other machine. \
             A source or a saved connection can say otherwise",
        ))
        .model(&gtk::StringList::from_iter(FileLinks::labels()))
        .selected(
            FileLinks::ALL.iter().position(|l| *l == profile.settings.borrow().connection_file_links).unwrap_or(0)
                as u32,
        )
        .build();
    longer::whole_choices(&file_links);
    let edit_links = edit.clone();
    file_links.connect_selected_notify(move |row| {
        let Some(&chosen) = FileLinks::ALL.get(row.selected() as usize) else { return };
        edit_links(&|s| s.connection_file_links = chosen);
    });
    let in_panes = adw::PreferencesGroup::builder().title(gettext("Connection panes")).build();
    let reconnect = switch_row(
        &gettext("Reconnect dropped connections"),
        &gettext(
            "When a shell over ssh loses its connection, as when the computer sleeps or changes networks, the pane \
         connects again once it can. Only where ssh logs in without asking for anything",
        ),
        profile.settings.borrow().reconnect_dropped,
        edit.clone(),
        |s, on| s.reconnect_dropped = on,
    );
    reconnect.connect_active_notify(|_| crate::reconnecting::preference_changed());
    in_panes.add(&reconnect);
    in_panes.add(&file_links);
    connections_page.add(&in_panes);
    let toasts = prefs.clone();
    let toast = Rc::new(move |message: &str| toasts.add_toast(plain_toast(message).build()));
    let save_sources = connection::sources_on(&connections_page, &profile.id, toast);
    terminals_page.add(&terminals);
    terminals_page.add(&session);
    terminals_page.add(&builtin_terminal);
    terminals_page.add(&background);
    terminals_page.add(&pasting);
    terminals_page.add(&links);
    terminals_page.add(&triggers_group);

    // Browsers.
    let (which, choice) = browser_row(&profile, true);
    let custom_browser = command_row(
        // Translators: epiphany is a command, typed as it is.
        &gettext("Command, such as epiphany"),
        &profile.settings.borrow().custom_browser,
        true,
        edit.clone(),
        |s, text| s.custom_browser = text,
    );
    let app_browser_profile_row = profile_choice(
        &gettext("Firefox and Chromium profile"),
        &gettext("Only one browser instance can use each at a time"),
        // Translators: The browser's own profile.
        &gettext("The browser's own, as outside Insulr"),
        profile.settings.borrow().app_browser_profile,
        edit.clone(),
        |s, mode| s.app_browser_profile = mode,
    );
    let browse_here = switch_row(
        &gettext("Workspace terminals open pages in the workspace's browser"),
        // Translators: BROWSER is an environment variable, and insulr open
        // browser --reuse a command.
        &gettext("Their BROWSER runs insulr open browser --reuse, in terminals opened from now on"),
        profile.settings.borrow().browse_in_workspace,
        edit.clone(),
        |s, on| s.browse_in_workspace = on,
    );
    let xdg_open_here = switch_row(
        // Translators: xdg-open is a command.
        &gettext("Workspace terminals have Insulr's xdg-open"),
        &gettext(
            "First on their PATH, it opens web addresses in the workspace's browser for programs that don't read BROWSER",
        ),
        profile.settings.borrow().xdg_open_in_workspace,
        edit.clone(),
        |s, on| s.xdg_open_in_workspace = on,
    );
    let through_connection = switch_row(
        &gettext("Browse through a workspace's connection"),
        &gettext(
            "Where its terminals connect to a machine whose source says how to tunnel there, as ssh and Docker Sandboxes \
         do, its own browser profile goes through it, so :5173 is a port there",
        ),
        profile.settings.borrow().browse_through_connection,
        edit.clone(),
        |s, on| s.browse_through_connection = on,
    );
    let browser_agents = switch_row(
        &gettext("Agents can use every browser pane"),
        &gettext(
            // Translators: insulr browser is a command. Let Agents Use This
            // Pane is an item of the pane's menu.
            "Agents in a workspace's terminals read and use its built-in browser panes with insulr browser, and take \
         screenshots of the others, without Let Agents Use This Pane. They're signed in as you",
        ),
        profile.settings.borrow().agents_use_browser_panes,
        edit.clone(),
        |s, on| s.agents_use_browser_panes = on,
    );
    browser_agents.connect_active_notify(|_| crate::window::access::refresh());
    let browser = adw::PreferencesGroup::builder().title(gettext("Browsers")).build();
    browser.add(&which);
    browser.add(&custom_browser);
    browser.add(&app_browser_profile_row);
    browser.add(&browse_here);
    browser.add(&xdg_open_here);
    browser.add(&through_connection);
    browser.add(&browser_agents);

    let engine = adw::ComboRow::builder()
        .title(gettext("Search engine"))
        .model(&gtk::StringList::from_iter(SearchEngine::labels()))
        .selected(
            SearchEngine::ALL.iter().position(|e| *e == profile.settings.borrow().search_engine).unwrap_or(0) as u32
        )
        .build();
    let custom_search = adw::EntryRow::builder()
        // Translators: %s is typed as it is.
        .title(gettext("Search URL, with %s for the query"))
        .text(&profile.settings.borrow().custom_search)
        .build();
    // Translators: %s stays as it is: what is searched for goes there in an
    // address.
    let needs = gtk::Label::builder().label(gettext("Needs %s")).css_classes(["caption", "dim-label"]).build();
    custom_search.add_suffix(&needs);
    let show_needs = move |row: &adw::EntryRow| {
        let text = row.text();
        needs.set_visible(!text.trim().is_empty() && !text.contains("%s"));
    };
    show_needs(&custom_search);
    let edit_search = edit.clone();
    custom_search.connect_changed(move |row| {
        let text = row.text().trim().to_string();
        edit_search(&|s| s.custom_search = text.clone());
        show_needs(row);
    });
    custom_search.set_visible(profile.settings.borrow().search_engine == SearchEngine::Custom);
    let edit_engine = edit.clone();
    engine.connect_selected_notify(glib::clone!(
        #[weak]
        custom_search,
        move |row| {
            let Some(&chosen) = SearchEngine::ALL.get(row.selected() as usize) else { return };
            edit_engine(&|s| s.search_engine = chosen);
            custom_search.set_visible(chosen == SearchEngine::Custom);
        }
    ));
    let edit_tabs = edit.clone();
    let vertical = sketch::choice(
        &sketch::Sketches::default(),
        &gettext("Tabs"),
        // Translators: Off and Stack are what the setting can be, named as
        // their own texts have them. The sentence says what each does.
        &gettext("Off opens each page in its own Insulr tab, Stack in a pane stacked on the one it came from"),
        &[
            (BrowserTabs::Hidden, &gettext("The pane has tabs but doesn't list them")),
            (BrowserTabs::Stack, &gettext("Each page is a pane, stacked on the one that opened it")),
        ],
        profile.settings.borrow().browser_tabs,
        move |tabs: BrowserTabs| edit_tabs(&|s| s.browser_tabs = tabs),
        sketch::browser_tabs,
    );
    let builtin_browser = adw::PreferencesGroup::builder().title(gettext("Built-in browser")).build();
    builtin_browser.add(&engine);
    builtin_browser.add(&custom_search);
    builtin_browser.add(&vertical);

    let profiles_group = adw::PreferencesGroup::builder()
        .title(gettext("Built-in browser profiles"))
        .description(gettext(
            "Shared logins and cookies for built-in browser panes. Add one from a pane's profile menu.",
        ))
        .build();
    let named = profile.settings.borrow().shared_browser_profiles.clone();
    if named.is_empty() {
        profiles_group.add(&adw::ActionRow::builder().title(gettext("Only the built-in Shared profile")).build());
    }
    for shared in named {
        let row = adw::ActionRow::builder().title(&shared).build();
        let forget = gtk::Button::builder()
            .label(gettext("Forget"))
            // Translators: Its is a browser profile's, which is deleted.
            .tooltip_text(gettext("Its data stays on disk"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let edit_shared = edit.clone();
        let row_weak = row.downgrade();
        let group_weak = profiles_group.downgrade();
        forget.connect_clicked(move |_| {
            edit_shared(&|s| {
                s.shared_browser_profiles.retain(|p| *p != shared);
                let key = BrowserProfile::Shared(shared.clone()).key();
                s.workspace_browser_profiles.retain(|_, v| *v != key);
            });
            if let (Some(group), Some(row)) = (group_weak.upgrade(), row_weak.upgrade()) {
                group.remove(&row);
            }
        });
        row.add_suffix(&forget);
        profiles_group.add(&row);
    }

    let show_browser = {
        let (profile, row, custom) = (profile.clone(), which.downgrade(), custom_browser.downgrade());
        let groups = [builtin_browser.downgrade(), profiles_group.downgrade()];
        move || {
            let settings = profile.settings.borrow();
            if let Some(custom) = custom.upgrade() {
                custom.set_visible(settings.browser == Browser::Custom);
            }
            for group in groups.iter().filter_map(|g| g.upgrade()) {
                group.set_sensitive(app::browser_for(&settings).is_none());
            }
            if let Some(row) = row.upgrade() {
                with_note(
                    &row,
                    // Translators: Other is what the setting can be, for a
                    // browser of your own. Firefox and Chromium are programs.
                    &gettext("Firefox, Chromium, and Other run in application panes"),
                    fallbacks(&settings).browser,
                );
            }
        }
    };
    show_browser();
    let (edit_browser, show) = (edit.clone(), show_browser.clone());
    choice.connect_active_name_notify(move |group| {
        let browser = Browser::from_name(&group.active_name().unwrap_or_default());
        edit_browser(&|s| s.browser = browser);
        show();
    });
    let show = show_browser.clone();
    custom_browser.connect_changed(move |_| show());

    let browsers_page = new_page("browsers", &gettext("Browsers"), "web-browser-symbolic");
    browsers_page.add(&browser);
    browsers_page.add(&builtin_browser);
    browsers_page.add(&profiles_group);

    // Viewers, editors and application panes.
    let viewer_choice = adw::ToggleGroup::builder().valign(gtk::Align::Center).build();
    for v in Viewer::ALL {
        viewer_choice.add(adw::Toggle::builder().name(v.name()).label(v.label()).build());
    }
    viewer_choice.set_active_name(Some(profile.settings.borrow().viewer.name()));
    let which_viewer = adw::ActionRow::builder().title(gettext("Viewer")).build();
    which_viewer.add_suffix(&unsqueezed(viewer_choice.clone()));
    let custom_viewer = command_row(
        // Translators: zathura is a command, typed as it is.
        &gettext("Command, such as zathura"),
        &profile.settings.borrow().custom_viewer,
        true,
        edit.clone(),
        |s, text| s.custom_viewer = text,
    );
    let custom_viewer_types = command_row(
        // Translators: pdf and png are typed as they are.
        &gettext("File types, such as pdf png; empty for all"),
        &profile.settings.borrow().custom_viewer_types,
        false,
        edit.clone(),
        |s, text| s.custom_viewer_types = text,
    );
    let custom_viewer_terminal = adw::SwitchRow::builder()
        .title(gettext("Viewer runs in a terminal"))
        .active(profile.settings.borrow().custom_viewer_in_terminal)
        .build();
    let edit_viewer_terminal = edit.clone();
    custom_viewer_terminal.connect_active_notify(move |row| {
        let on = row.is_active();
        edit_viewer_terminal(&|s| s.custom_viewer_in_terminal = on);
    });
    let edit_renderer = edit.clone();
    let renderer_row = choice_row(
        &gettext("Markdown renderer"),
        &gettext("GitHub sends each file to GitHub's API"),
        &[],
        profile.settings.borrow().markdown_renderer,
        move |renderer: MarkdownRenderer| edit_renderer(&|s| s.markdown_renderer = renderer),
    );
    let smooth = adw::SwitchRow::builder()
        .title(gettext("Smooth scrolling"))
        .active(profile.settings.borrow().viewer_smooth_scrolling)
        .build();
    let edit_smooth = edit.clone();
    smooth.connect_active_notify(move |row| {
        let on = row.is_active();
        edit_smooth(&|s| s.viewer_smooth_scrolling = on);
        viewer::apply_all();
    });
    let (width_now, full_now, wrap_now) = {
        let settings = profile.settings.borrow();
        (settings.viewer_page_width, settings.viewer_full_width, settings.viewer_wrap_lines)
    };
    let page_width = adw::SpinRow::builder()
        .title(gettext("Page width"))
        .subtitle(gettext("In pixels. GitHub's is 980"))
        .adjustment(&gtk::Adjustment::new(f64::from(width_now.clamp(400, 4000)), 400.0, 4000.0, 10.0, 100.0, 0.0))
        .sensitive(!full_now)
        .build();
    let edit_width = edit.clone();
    page_width.connect_value_notify(move |row| {
        let width = row.value() as u32;
        edit_width(&|s| s.viewer_page_width = width);
        viewer::apply_all();
    });
    let full_width = adw::SwitchRow::builder()
        .title(gettext("Full width"))
        .subtitle(gettext("Pages fill the pane"))
        .active(full_now)
        .build();
    let (edit_full, width_row) = (edit.clone(), page_width.downgrade());
    full_width.connect_active_notify(move |row| {
        let on = row.is_active();
        edit_full(&|s| s.viewer_full_width = on);
        if let Some(width_row) = width_row.upgrade() {
            width_row.set_sensitive(!on);
        }
        viewer::apply_all();
    });
    let wrap_lines = adw::SwitchRow::builder()
        .title(gettext("Wrap long lines"))
        .subtitle(gettext("Code and source wrap rather than scroll sideways"))
        .active(wrap_now)
        .build();
    let edit_wrap = edit.clone();
    wrap_lines.connect_active_notify(move |row| {
        let on = row.is_active();
        edit_wrap(&|s| s.viewer_wrap_lines = on);
        viewer::apply_all();
    });
    let show_viewer = {
        let (profile, row) = (profile.clone(), which_viewer.downgrade());
        let others: [glib::WeakRef<gtk::Widget>; 3] = [
            custom_viewer.upcast_ref::<gtk::Widget>().downgrade(),
            custom_viewer_types.upcast_ref::<gtk::Widget>().downgrade(),
            custom_viewer_terminal.upcast_ref::<gtk::Widget>().downgrade(),
        ];
        move || {
            let settings = profile.settings.borrow();
            for other in others.iter().filter_map(|r| r.upgrade()) {
                other.set_visible(settings.viewer == Viewer::Custom);
            }
            if let Some(row) = row.upgrade() {
                with_note(
                    &row,
                    // Translators: Other is what the setting can be, for a
                    // viewer of your own.
                    &gettext("The built-in viewer still shows file types that Other doesn't take"),
                    fallbacks(&settings).viewer,
                );
            }
        }
    };
    show_viewer();
    let (edit_viewer, show) = (edit.clone(), show_viewer.clone());
    viewer_choice.connect_active_name_notify(move |group| {
        let viewer = Viewer::from_name(&group.active_name().unwrap_or_default());
        edit_viewer(&|s| s.viewer = viewer);
        show();
    });
    let show = show_viewer.clone();
    custom_viewer.connect_changed(move |_| show());
    let viewer_group = adw::PreferencesGroup::builder().title(gettext("Viewer")).build();
    viewer_group.add(&which_viewer);
    viewer_group.add(&custom_viewer);
    viewer_group.add(&custom_viewer_types);
    viewer_group.add(&custom_viewer_terminal);
    viewer_group.add(&renderer_row);
    viewer_group.add(&page_width);
    viewer_group.add(&full_width);
    viewer_group.add(&wrap_lines);
    viewer_group.add(&smooth);
    let skipped = adw::EntryRow::builder()
        .title(gettext("Directories finding a file skips, separated by spaces"))
        .text(profile.settings.borrow().finder_skipped.join(" "))
        .show_apply_button(true)
        .build();
    let edit_skipped = edit.clone();
    skipped.connect_apply(move |row| {
        let names: Vec<String> = row.text().split_whitespace().map(String::from).collect();
        edit_skipped(&|s| s.finder_skipped = names.clone());
    });
    viewer_group.add(&skipped);

    let installed: Vec<Editor> =
        Editor::ALL.into_iter().filter(|e| *e == Editor::Custom || editor::program(*e).is_some()).collect();
    // The one picked when it's listed, Other with a missing command
    // included, else the one that runs.
    let current = {
        let settings = profile.settings.borrow();
        settings
            .editor
            .filter(|e| installed.contains(e))
            .or_else(|| editor::chosen(&settings).map(|c| c.editor))
            .unwrap_or(Editor::Custom)
    };
    let editor_row = adw::ComboRow::builder()
        .title(gettext("Editor"))
        .model(&installed.iter().map(|e| e.label()).collect::<gtk::StringList>())
        .selected(installed.iter().position(|e| *e == current).unwrap_or(0) as u32)
        .build();
    let custom_editor = command_row(
        // Translators: kate is a command, typed as it is.
        &gettext("Command, such as kate"),
        &profile.settings.borrow().custom_editor,
        true,
        edit.clone(),
        // Typed with nothing picked yet, as when no editor Insulr knows
        // is installed, Other is what it's for.
        |s, text| {
            s.custom_editor = text;
            s.editor.get_or_insert(Editor::Custom);
        },
    );
    let custom_editor_terminal = adw::SwitchRow::builder()
        .title(gettext("Editor runs in a terminal"))
        .active(profile.settings.borrow().custom_editor_in_terminal)
        .build();
    let edit_editor_terminal = edit.clone();
    custom_editor_terminal.connect_active_notify(move |row| {
        let on = row.is_active();
        edit_editor_terminal(&|s| s.custom_editor_in_terminal = on);
    });
    let show_editor = {
        let (profile, row) = (profile.clone(), editor_row.downgrade());
        let (custom, in_terminal) = (custom_editor.downgrade(), custom_editor_terminal.downgrade());
        let only_other = installed.len() == 1;
        move |picked: Editor| {
            if let Some(custom) = custom.upgrade() {
                custom.set_visible(picked == Editor::Custom);
            }
            if let Some(in_terminal) = in_terminal.upgrade() {
                in_terminal.set_visible(picked == Editor::Custom);
            }
            let subtitle = if only_other {
                gettext("No editor that Insulr knows is installed")
            } else {
                gettext("Terminal editors run in the terminal chosen on the Terminals page")
            };
            if let Some(row) = row.upgrade() {
                with_note(&row, &subtitle, fallbacks(&profile.settings.borrow()).editor);
            }
        }
    };
    show_editor(current);
    let (edit_editor, show) = (edit.clone(), show_editor.clone());
    editor_row.connect_selected_notify(move |row| {
        if let Some(&chosen) = installed.get(row.selected() as usize) {
            edit_editor(&|s| s.editor = Some(chosen));
            show(chosen);
        }
    });
    custom_editor.connect_changed(move |_| show_editor(Editor::Custom));
    let editor_profile_row = profile_choice(
        &gettext("Editor data directory"),
        &gettext("For VS Code, VSCodium, and Zed. Only one editor instance can use each at a time"),
        // Translators: The editor's own data directory.
        &gettext("The editor's own, as outside Insulr"),
        profile.settings.borrow().editor_profile,
        edit.clone(),
        |s, mode| s.editor_profile = mode,
    );
    let edit_here = switch_row(
        &gettext("Workspace terminals edit files in an editor pane"),
        &gettext(
            // Translators: EDITOR and VISUAL are environment variables, and
            // insulr open editor --reuse --wait and git commit commands.
            "Their EDITOR and VISUAL run insulr open editor --reuse --wait, so git commit opens the message beside the terminal, in \
         terminals opened from now on",
        ),
        profile.settings.borrow().edit_in_workspace,
        edit.clone(),
        |s, on| s.edit_in_workspace = on,
    );
    let editor_group = adw::PreferencesGroup::builder().title(gettext("Editor")).build();
    editor_group.add(&editor_row);
    editor_group.add(&custom_editor);
    editor_group.add(&custom_editor_terminal);
    editor_group.add(&editor_profile_row);
    editor_group.add(&edit_here);

    let app_panes = adw::PreferencesGroup::builder().title(gettext("Application panes")).build();
    app_panes.add(&seconds_row(
        // Translators: A number of seconds follows, set in the row.
        &gettext("Stop a closed pane's program after"),
        &gettext("Seconds it has to close its windows once its pane has closed, unless other panes show it"),
        profile.settings.borrow().app_stop_seconds,
        edit.clone(),
        |s, secs| s.app_stop_seconds = secs.min(600),
    ));
    app_panes.add(&switch_row(
        &gettext("Terminals show the programs they start in panes"),
        // Translators: WAYLAND_DISPLAY is an environment variable.
        &gettext("Their WAYLAND_DISPLAY names Insulr, in terminals opened from now on; X11 programs still open on the desktop"),
        profile.settings.borrow().programs_in_panes,
        edit.clone(),
        |s, on| s.programs_in_panes = on,
    ));
    app_panes.add(&switch_row(
        &gettext("Programs from terminals use the clipboard without a window"),
        // Translators: wl-copy and wl-paste are programs. Any program such as
        // them can then read the clipboard at any time.
        &gettext("As wl-copy and wl-paste do, which can then read it at any time"),
        profile.settings.borrow().programs_clipboard,
        edit.clone(),
        |s, on| s.programs_clipboard = on,
    ));
    app_panes.add(&switch_row(
        &gettext("New windows stack on their program's pane"),
        &gettext("Each in a pane of its own, once it has stayed open a moment. Off, it shows in the program's pane, and the pane's \
         windows menu switches between them"),
        profile.settings.borrow().stack_new_windows,
        edit.clone(),
        |s, on| s.stack_new_windows = on,
    ));
    app_panes.add(&switch_row(
        &gettext("Programs can take Insulr's shortcuts"),
        &gettext(
            "When a program asks for every key, as remote desktops and games do. Otherwise its pane's header asks",
        ),
        profile.settings.borrow().programs_take_shortcuts,
        edit.clone(),
        |s, on| s.programs_take_shortcuts = on,
    ));
    let satellite = glib::find_program_in_path("xwayland-satellite").is_some();
    let x11 = switch_row(
        &gettext("X11 programs run in panes"),
        &if satellite {
            gettext("Through xwayland-satellite, started when the first one connects")
        } else {
            gettext("Needs xwayland-satellite, which isn't installed")
        },
        profile.settings.borrow().x11_in_panes,
        edit.clone(),
        |s, on| s.x11_in_panes = on,
    );
    x11.set_sensitive(satellite);
    app_panes.add(&x11);
    let app_agents = switch_row(
        &gettext("Agents can take screenshots of every application pane"),
        &gettext(
            // Translators: insulr pane screenshot is a command. Let Agents Use
            // This Pane is an item of the pane's menu.
            "Agents in a workspace's terminals take them with insulr pane screenshot, without Let Agents Use This Pane",
        ),
        profile.settings.borrow().agents_use_app_panes,
        edit.clone(),
        |s, on| s.agents_use_app_panes = on,
    );
    app_agents.connect_active_notify(|_| crate::window::access::refresh());
    app_panes.add(&app_agents);
    let apps_page = new_page("apps", &gettext("Apps"), "view-app-grid-symbolic");
    apps_page.add(&viewer_group);
    apps_page.add(&editor_group);
    apps_page.add(&app_panes);
    apps_page.add(&Launchers::group(&profile, shared_edit.clone(), prefs));
    apps_page.add(&PaneTypes::group(app, &profile, shared_edit, prefs));
    let (window, arrangements) = window_page(app, &profile);
    let (agents, agents_on) = agents_page(&profile, edit.clone());
    let notifications = notifications_page(app, &profile, edit.clone(), &agents_on);
    (
        vec![
            general,
            window,
            arrangements,
            terminals_page,
            agents,
            notifications,
            connections_page,
            browsers_page,
            apps_page,
        ],
        save_sources,
    )
}

/// A profile's Agents page: what it shows of what AI agents in its
/// terminals say they're doing (`settings::AgentSettings`). Each change
/// shows in every window at once.
fn agents_page(
    profile: &Rc<Profile>,
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + Clone + 'static,
) -> (adw::PreferencesPage, adw::SwitchRow) {
    let edit = move |f: &dyn Fn(&mut settings::Settings)| {
        edit(f);
        crate::window::mark_agents_again();
        // Which states mark a pane decide what's in the queue too.
        crate::queue::changed();
    };
    let look = profile.settings.borrow().agents.clone();
    let page = adw::PreferencesPage::builder()
        .name("agents")
        .title(gettext("Agents"))
        .icon_name("chat-message-new-symbolic")
        .build();

    let on = switch_row(
        &gettext("Read agent status"),
        &gettext("As agents report it with OSC 7501"),
        look.enabled,
        edit.clone(),
        |s, on| s.agents.enabled = on,
    );
    let main = adw::PreferencesGroup::builder()
        .description(unbroken(&gettext(
            // Translators: ${agent_state} stays as it is. insulr agent state
            // and insulr agent guide are commands.
            "A coding agent in a terminal can say what it's doing: working, done, or waiting for you. Insulr shows \
             that state on the pane's tab, lists the panes waiting on you in the queue, and fills in \
             ${agent_state} in titles. Claude Code says it by itself. Other agents say it from their hooks with \
             insulr agent state, which insulr agent guide tells them how to set up.",
        )))
        .build();
    main.add(&on);
    page.add(&main);

    // Each state's color, and whether it shows at all for those that
    // needn't, the switches lined up with the colors beside them.
    let states = adw::PreferencesGroup::builder().title(pgettext("a heading", "States")).build();
    let state_switch = |active: bool, set: SetSwitch| {
        let switch = gtk::Switch::builder().active(active).valign(gtk::Align::Center).build();
        let edit = edit.clone();
        switch.connect_active_notify(move |switch| {
            let on = switch.is_active();
            edit(&|s| set(s, on));
        });
        switch
    };
    let done = state_switch(look.done, |s, on| s.agents.done = on);
    let working = state_switch(look.working, |s, on| s.agents.working = on);
    let password = state_switch(look.password_prompts, |s, on| s.agents.password_prompts = on);
    let accent = adw::StyleManager::default().accent_color_rgba();
    // Its name, what it is, its color and the default, and its switch.
    type StateRow<'a> = (&'a str, &'a str, Option<(ColorOf, gtk::gdk::RGBA)>, Option<&'a gtk::Switch>);
    let state_rows: [StateRow; 5] = [
        (
            &pgettext("a state of agents", "Needs you"),
            &gettext("Waiting for permission, an answer, or a sign-in"),
            Some((|s| &mut s.agents.blocked_color, rgba("#e5a50a"))),
            None,
        ),
        (
            &pgettext("a state of agents", "Password prompts"),
            &gettext("A program out of sight asks for one, and needs you"),
            None,
            Some(&password),
        ),
        (
            &pgettext("a state of agents", "Failed"),
            &gettext("Stopped with an error"),
            Some((|s| &mut s.agents.error_color, rgba("#e01b24"))),
            None,
        ),
        (
            &pgettext("a state of agents", "Done"),
            &gettext("Until you look at its pane"),
            Some((|s| &mut s.agents.done_color, accent)),
            Some(&done),
        ),
        (
            &pgettext("a state of agents", "Working"),
            &gettext("A turning arc on its pane and its tab"),
            None,
            Some(&working),
        ),
    ];
    let switch_width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    for (title, subtitle, color, switch) in state_rows {
        let row = adw::ActionRow::builder().title(title).subtitle(subtitle).build();
        if let Some((color, default)) = color {
            row.add_suffix(&color_picker(profile, title, color, default, edit.clone()));
        }
        let slot: gtk::Widget = match switch {
            Some(switch) => {
                row.set_activatable_widget(Some(switch));
                switch.clone().upcast()
            }
            None => gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast(),
        };
        switch_width.add_widget(&slot);
        row.add_suffix(&slot);
        states.add(&row);
    }
    page.add(&states);

    // Where the states show, and what agents say: a column each for a mark,
    // the state's color and the message, in the places that have them,
    // all as wide as the widest heading.
    const COLUMNS: [Text; 3] = [
        // Translators: Over a column that says where an agent's state shows as
        // a mark.
        pgettext_noop("a column of a table", "Mark"),
        gettext_noop("Color"),
        pgettext_noop("a column of a table", "Message"),
    ];
    const COLUMN_SPACING: i32 = 12;
    let places = adw::PreferencesGroup::builder().title(gettext("Where it shows")).build();
    let column_width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    let heads = gtk::Box::builder().spacing(COLUMN_SPACING).valign(gtk::Align::End).margin_end(12).build();
    for column in COLUMNS {
        let head = gtk::Label::builder().label(column.get()).css_classes(["caption", "dim-label"]).build();
        column_width.add_widget(&head);
        heads.append(&head);
    }
    places.set_header_suffix(Some(&heads));
    type Cell = Option<(bool, SetSwitch)>;
    let cell = |active: bool, set: SetSwitch| Some((active, set));
    let place_rows: [(&str, [Cell; 3]); 5] = [
        (
            &pgettext("where a state shows", "Pane header"),
            [
                cell(look.pane_header, |s, on| s.agents.pane_header = on),
                cell(look.header_tint, |s, on| s.agents.header_tint = on),
                cell(look.said_in_pane, |s, on| s.agents.said_in_pane = on),
            ],
        ),
        (
            &pgettext("where a state shows", "Tab"),
            [
                cell(look.tab, |s, on| s.agents.tab = on),
                None,
                cell(look.said_in_tab, |s, on| s.agents.said_in_tab = on),
            ],
        ),
        (
            &gettext("Workspace list"),
            [
                cell(look.workspace_mark, |s, on| s.agents.workspace_mark = on),
                None,
                cell(look.said_under_workspace, |s, on| s.agents.said_under_workspace = on),
            ],
        ),
        (
            &pgettext("where a state shows", "Window title"),
            [cell(look.window_title, |s, on| s.agents.window_title = on), None, None],
        ),
        (&gettext("Header bar"), [None, None, cell(look.said_in_header_bar, |s, on| s.agents.said_in_header_bar = on)]),
    ];
    for (title, cells) in place_rows {
        let row = adw::ActionRow::builder().title(title).build();
        let row_cells = gtk::Box::builder().spacing(COLUMN_SPACING).build();
        for (cell, column) in cells.into_iter().zip(COLUMNS) {
            // Set, so that the check's expanding doesn't widen the row's end.
            let slot = gtk::Box::builder().hexpand(false).build();
            column_width.add_widget(&slot);
            row_cells.append(&slot);
            let Some((active, set)) = cell else { continue };
            let check = gtk::CheckButton::builder()
                .active(active)
                .hexpand(true)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();
            check.update_property(&[gtk::accessible::Property::Label(&i18n::labeled(title, &column.get()))]);
            let edit = edit.clone();
            check.connect_toggled(move |check| {
                let on = check.is_active();
                edit(&|s| set(s, on));
            });
            slot.append(&check);
        }
        row.add_suffix(&row_cells);
        places.add(&row);
    }
    let while_working =
        switch_row(&gettext("Messages while working"), "", look.said_while_working, edit.clone(), |s, on| {
            s.agents.said_while_working = on
        });
    working.bind_property("active", &while_working, "sensitive").sync_create().build();
    places.add(&while_working);
    page.add(&places);

    // The rest only matters while it's on.
    for group in [&states, &places] {
        on.bind_property("active", group, "sensitive").sync_create().build();
    }

    (page, on)
}

/// A profile's Notifications page: what says something about its panes,
/// and how. Agents' and terminals' notifications, new output's marks, the
/// queue of panes that need attention (`settings::QueueSettings`), what
/// says a notification while Insulr is in use and what the history keeps
/// (`settings::NotificationSettings`). Each change shows in every window at
/// once.
fn notifications_page(
    app: &Rc<App>,
    profile: &Rc<Profile>,
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + Clone + 'static,
    agents_on: &adw::SwitchRow,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .name("notifications")
        .title(gettext("Notifications"))
        .icon_name(crate::window::BELL_ICON)
        .build();
    let now = profile.settings.borrow().clone();

    // Agents', each with the desktop's alert sound or without, which only
    // goes with its notification. They need agents' status read.
    let agents = adw::PreferencesGroup::builder().title(gettext("Agents")).build();
    let notify_rows: [(&str, bool, SetSwitch, bool, SetSwitch); 2] = [
        (
            &pgettext("a state of agents", "Needs you"),
            now.agents.notify_blocked,
            |s, on| s.agents.notify_blocked = on,
            now.agents.sound_blocked,
            |s, on| s.agents.sound_blocked = on,
        ),
        (
            &gettext("Done or failed"),
            now.agents.notify_done,
            |s, on| s.agents.notify_done = on,
            now.agents.sound_done,
            |s, on| s.agents.sound_done = on,
        ),
    ];
    let show_sound = |sound: &gtk::ToggleButton| {
        sound.set_icon_name(if sound.is_active() {
            "audio-volume-high-symbolic"
        } else {
            "audio-volume-muted-symbolic"
        });
    };
    for (title, notified, set_notified, sounds, set_sounds) in notify_rows {
        let row = adw::ActionRow::builder().title(title).build();
        let sound = gtk::ToggleButton::builder()
            .active(sounds)
            .tooltip_text(gettext("Sound"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        sound.update_property(&[gtk::accessible::Property::Label(&gettext("Sound"))]);
        show_sound(&sound);
        let edit_sound = edit.clone();
        sound.connect_toggled(move |sound| {
            show_sound(sound);
            let on = sound.is_active();
            edit_sound(&|s| set_sounds(s, on));
        });
        let switch = gtk::Switch::builder().active(notified).valign(gtk::Align::Center).build();
        let edit_notified = edit.clone();
        switch.connect_active_notify(move |switch| {
            let on = switch.is_active();
            edit_notified(&|s| set_notified(s, on));
        });
        switch.bind_property("active", &sound, "sensitive").sync_create().build();
        row.add_suffix(&sound);
        row.add_suffix(&switch);
        row.set_activatable_widget(Some(&switch));
        agents.add(&row);
    }
    agents_on.bind_property("active", &agents, "sensitive").sync_create().build();
    page.add(&agents);

    // Terminals' desktop notifications.
    let terminals = adw::PreferencesGroup::builder()
        .title(gettext("Terminals"))
        .description(gettext("Sent while the pane is out of sight."))
        .build();
    terminals.add(&switch_row(
        &gettext("When a command finishes"),
        // Translators: Shell integration is the name of a setting, and
        // Terminals of a page of Preferences.
        &gettext("Needs Shell integration, on the Terminals page"),
        now.notify_command_done,
        edit.clone(),
        |s, on| s.notify_command_done = on,
    ));
    terminals.add(&seconds_row(
        // Translators: It is the command, and a number of seconds follows, set
        // in the row.
        &gettext("Once it has run for"),
        &pgettext("a setting", "Seconds"),
        now.notify_command_seconds,
        edit.clone(),
        |s, secs| s.notify_command_seconds = secs,
    ));
    terminals.add(&switch_row(
        &gettext("When a program rings the bell"),
        &gettext("Or asks for attention, in an application pane"),
        now.notify_bell,
        edit.clone(),
        |s, on| s.notify_bell = on,
    ));
    terminals.add(&seconds_row(
        // Translators: Before a number of seconds.
        &gettext("Quiet for"),
        // Translators: Notify When Quiet is an item of a terminal's menu,
        // which the setting is for.
        &gettext("Seconds, for Notify When Quiet"),
        now.notify_silence_seconds,
        edit.clone(),
        |s, secs| s.notify_silence_seconds = secs,
    ));
    let edit_programs = edit.clone();
    terminals.add(&choice_row(
        &gettext("Programs' own notifications"),
        // Translators: OSC 9, 99, and 777 are what terminals call these
        // notifications.
        &gettext("OSC 9, 99, and 777, such as Claude Code's"),
        &[
            // Translators: What becomes of programs' own notifications:
            // they're only kept.
            (ProgramNotifications::Kept, &gettext("Kept in the notification history")),
            // Translators: What becomes of programs' own notifications: they
            // show as Insulr's do.
            (ProgramNotifications::Said, &gettext("Said as Insulr's are, and kept")),
            // Translators: What becomes of programs' own notifications:
            // nothing shows them.
            (ProgramNotifications::Ignored, &gettext("Neither said nor kept")),
        ],
        now.notifications.programs,
        move |programs| edit_programs(&|s| s.notifications.programs = programs),
    ));
    page.add(&terminals);

    // New output: when it marks a terminal's pane out of sight, and whether
    // that pane joins the queue. The queue and its marks follow each change.
    let edit_queue = {
        let (app, id, edit) = (Rc::downgrade(app), profile.id.clone(), edit.clone());
        move |f: &dyn Fn(&mut settings::Settings)| {
            edit(f);
            // The color of new output's marks.
            if let Some(app) = app.upgrade() {
                app.restyle_profile(&id);
            }
            crate::queue::changed();
        }
    };
    // Seconds, in halves, from `least`.
    let seconds = |title: &str, subtitle: &str, value: f64, least: f64, set: fn(&mut settings::Settings, f64)| {
        let row = adw::SpinRow::builder()
            .title(title)
            .subtitle(subtitle)
            .digits(1)
            .adjustment(&gtk::Adjustment::new(value.clamp(least, 600.0), least, 600.0, 0.5, 5.0, 0.0))
            .build();
        let edit = edit.clone();
        row.connect_value_notify(move |row| {
            let value = row.value();
            edit(&|s| set(s, value));
        });
        row
    };
    let settle = seconds(
        // Translators: Before a number of seconds.
        &gettext("Settles after"),
        &gettext("Seconds without new output"),
        now.terminal_settle_seconds,
        0.5,
        |s, v| s.terminal_settle_seconds = v,
    );
    let grace = seconds(
        // Translators: The pane's hiding, for a number of seconds set in the
        // row.
        &gettext("Ignore output after hiding"),
        &gettext("Seconds after a pane goes out of sight, when programs often redraw"),
        now.terminal_grace_seconds,
        0.0,
        |s, v| s.terminal_grace_seconds = v,
    );
    let queued = switch_row(&gettext("Joins the queue"), "", now.queue.new_output, edit_queue.clone(), |s, on| {
        s.queue.new_output = on
    });
    // What's left to set, as marks are chosen.
    let shown = {
        let (settle, grace, queued) = (settle.downgrade(), grace.downgrade(), queued.downgrade());
        Rc::new(move |mark: OutputMark| {
            let (Some(settle), Some(grace), Some(queued)) = (settle.upgrade(), grace.upgrade(), queued.upgrade())
            else {
                return;
            };
            settle.set_visible(mark == OutputMark::Settled);
            grace.set_visible(mark != OutputMark::Off);
            queued.set_sensitive(mark != OutputMark::Off);
        })
    };
    let (edit_mark, shown_mark) = (edit_queue.clone(), shown.clone());
    let mark = choice_row(
        &gettext("Mark new output"),
        "",
        &[
            (OutputMark::Immediate, &gettext("As soon as a terminal out of sight shows something")),
            (OutputMark::Settled, &gettext("Once its output stops for a while, as when an AI agent waits for input")),
            (OutputMark::Off, &gettext("Never: only agents, bells, and triggers mark panes")),
        ],
        now.terminal_mark,
        move |mark: OutputMark| {
            edit_mark(&|s| s.terminal_mark = mark);
            shown_mark(mark);
        },
    );
    shown(now.terminal_mark);
    let new_output = adw::PreferencesGroup::builder().title(gettext("New output")).build();
    for row in [mark.upcast_ref::<gtk::Widget>(), settle.upcast_ref(), grace.upcast_ref(), queued.upcast_ref()] {
        new_output.add(row);
    }
    page.add(&new_output);

    let queue = adw::PreferencesGroup::builder()
        .title(gettext("Queue"))
        .description(gettext("The panes that need attention, in every window of the profile."))
        .build();
    let edit_count = edit_queue;
    queue.add(&choice_row(
        &gettext("Beside the bell in the header bar"),
        "",
        &[
            (QueueCount::Marks, &gettext("A mark for each state, with how many panes are in it")),
            (QueueCount::Count, &gettext("How many panes are in the queue")),
            (QueueCount::Hidden, &gettext("No bell: the queue's shortcut still lists them")),
        ],
        now.queue.count,
        move |count: QueueCount| edit_count(&|s| s.queue.count = count),
    ));
    page.add(&queue);

    let in_use = adw::PreferencesGroup::builder().title(gettext("While Insulr is in use")).build();
    let toast_for = count_row(
        // Translators: A number of seconds follows, set in the row.
        &gettext("Toasts stay for"),
        &pgettext("a setting", "Seconds"),
        now.notifications.toast_seconds,
        (1, 120),
        edit.clone(),
        |s, secs| s.notifications.toast_seconds = secs,
    );
    toast_for.set_sensitive(now.notifications.in_use == InUse::Toast);
    let (edit_in_use, toast_shown) = (edit.clone(), toast_for.downgrade());
    in_use.add(&choice_row(
        &gettext("Notifications"),
        "",
        &[
            (InUse::History, &gettext("Nothing: the history keeps them, and marks on the panes show them")),
            (InUse::Toast, &gettext("A toast in the window, with Go To and Preview")),
            (InUse::Desktop, &gettext("A desktop notification, as while another app is in use")),
        ],
        now.notifications.in_use,
        move |in_use: InUse| {
            edit_in_use(&|s| s.notifications.in_use = in_use);
            if let Some(row) = toast_shown.upgrade() {
                row.set_sensitive(in_use == InUse::Toast);
            }
        },
    ));
    in_use.add(&toast_for);
    page.add(&in_use);

    // Each shows in every window, and what's kept is written down again.
    let edit_history = move |f: &dyn Fn(&mut settings::Settings)| {
        edit(f);
        crate::history::keeping_changed();
    };
    let history = adw::PreferencesGroup::builder().title(gettext("History")).build();
    history.add(&switch_row(
        &gettext("Latest unread under workspace names"),
        // Translators: Under "Latest unread under workspace names", which goes
        // before it.
        &gettext("In amber, where no agent's message is"),
        now.notifications.under_workspace,
        edit_history.clone(),
        |s, on| s.notifications.under_workspace = on,
    ));
    history.add(&switch_row(
        &gettext("Keep after closing"),
        // Translators: What happens while this setting is off: the history is
        // gone once Insulr closes.
        &gettext("Off, it's in memory only"),
        now.notifications.keep,
        edit_history.clone(),
        |s, on| s.notifications.keep = on,
    ));
    history.add(&count_row(
        // Translators: Before a number of days.
        &gettext("Keep for"),
        &gettext("Days, and at most 200 notifications"),
        now.notifications.days,
        (1, 365),
        edit_history,
        |s, days| s.notifications.days = days,
    ));
    page.add(&history);
    page
}

/// A button that picks the color a profile's settings keep in `color`,
/// and beside it while one is chosen, one that sets it back to `default`,
/// which isn't one chosen. Each change is saved with `edit`.
fn color_picker(
    profile: &Profile,
    title: &str,
    color: ColorOf,
    default: gtk::gdk::RGBA,
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + Clone + 'static,
) -> gtk::Box {
    let chosen = color(&mut profile.settings.borrow().clone()).clone();
    let button = gtk::ColorDialogButton::builder()
        .dialog(&gtk::ColorDialog::builder().title(title).with_alpha(false).build())
        .rgba(&profiles::color(&chosen).unwrap_or(default))
        .valign(gtk::Align::Center)
        .build();
    a11y::name(&button, title);
    let reset = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(gettext("Reset to default"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .visible(!chosen.is_empty())
        .build();
    let picker = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    picker.append(&reset);
    picker.append(&button);
    // Set back to the default here, which isn't a color chosen.
    let resetting = Rc::new(Cell::new(false));
    let (edit_color, reset_shown, quiet) = (edit.clone(), reset.downgrade(), resetting.clone());
    button.connect_rgba_notify(move |button| {
        if quiet.get() {
            return;
        }
        let picked = profiles::hex(button.rgba());
        edit_color(&|s| *color(s) = picked.clone());
        if let Some(reset) = reset_shown.upgrade() {
            reset.set_visible(true);
        }
    });
    let button_weak = button.downgrade();
    reset.connect_clicked(move |reset| {
        edit(&|s| color(s).clear());
        reset.set_visible(false);
        if let Some(button) = button_weak.upgrade() {
            resetting.set(true);
            button.set_rgba(&default);
            resetting.set(false);
        }
    });
    picker
}

/// Where a profile's settings keep a color.
type ColorOf = fn(&mut settings::Settings) -> &mut String;
/// What a switch sets in a profile's settings.
type SetSwitch = fn(&mut settings::Settings, bool);

fn rgba(hex: &str) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::parse(hex).unwrap_or(gtk::gdk::RGBA::BLACK)
}

/// The links to the configuration files every profile shares.
fn files_group(prefs: &Prefs) -> adw::PreferencesGroup {
    let files = adw::PreferencesGroup::builder().title(gettext("Configuration files")).build();
    let config_dir = paths::config_dir();
    let opener = |title: &str, subtitle: &str, path: PathBuf| {
        let row = adw::ActionRow::builder().title(title).subtitle(subtitle).build();
        let open = gtk::Button::builder().label(pgettext("an action", "Open")).valign(gtk::Align::Center).build();
        open.connect_clicked(glib::clone!(
            #[strong]
            prefs,
            move |button| {
                let window = button.root().and_downcast::<gtk::Window>();
                gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
                    window.as_ref(),
                    None::<&gio::Cancellable>,
                    glib::clone!(
                        #[strong]
                        path,
                        #[strong]
                        prefs,
                        move |result| {
                            if let Err(e) = result {
                                prefs.add_toast(
                                    plain_toast(&gettext!(
                                        "Couldn't open {path}: {error}",
                                        path = path.display(),
                                        error = e
                                    ))
                                    .build(),
                                );
                            }
                        }
                    ),
                );
            }
        ));
        row.add_suffix(&open);
        row.set_activatable_widget(Some(&open));
        files.add(&row);
    };
    opener(
        &gettext("Daemon settings"),
        // Translators: config.toml is a file. Restart insulrd is an item of
        // the main menu.
        &gettext("config.toml. Restart insulrd from the main menu to apply edits"),
        insulr_core::Config::path(),
    );
    opener(&gettext("Settings directory"), "~/.config/insulr", config_dir);
    files
}

/// Where Preferences shows a page over the one it shows, as editing a
/// color scheme does, its toasts, and what its alerts open over.
#[derive(Clone)]
pub struct Prefs {
    dialog: glib::WeakRef<adw::Dialog>,
    nav: glib::WeakRef<adw::NavigationView>,
    toasts: glib::WeakRef<adw::ToastOverlay>,
}

impl Prefs {
    fn parent(&self) -> Option<adw::Dialog> {
        self.dialog.upgrade()
    }

    fn push_subpage(&self, page: &adw::NavigationPage) {
        if let Some(nav) = self.nav.upgrade() {
            nav.push(page);
        }
    }

    fn pop_subpage(&self) {
        if let Some(nav) = self.nav.upgrade() {
            nav.pop();
        }
    }

    fn add_toast(&self, toast: adw::Toast) {
        if let Some(toasts) = self.toasts.upgrade() {
            toasts.add_toast(toast);
        }
    }
}

/// The page of Insulr's own in Preferences that's the same for every window
/// and profile.
const SHARED_PAGE: &str = "shared";

/// A part's page in Preferences once it's made, with a profile's tabs.
type Made = (Section, adw::NavigationPage, Option<adw::ViewStack>);
/// Saves what's changed on a profile's pages, as Preferences close.
type Save = Rc<dyn Fn()>;

/// What Preferences' sidebar lists: Insulr's own pages, then each profile.
#[derive(Clone, PartialEq)]
enum Section {
    App(&'static str),
    Profile(String),
}

/// Preferences. Its sidebar lists Insulr's own pages, the same whichever
/// profile is shown (what every window and profile shares, and the
/// shortcuts), then each profile, whose settings show with tabs of their
/// own, its windows' layout among them. It opens on `page`, one of Insulr's pages or one of
/// the shown profile's tabs, else on the shown profile.
pub fn preferences(app: &Rc<App>, page: Option<&str>) {
    preferences_of(app, None, page);
}

/// Preferences, opened as `preferences` opens them, with a tab `page` of
/// the profile `profile` in place of the shown profile's.
/// On the Preferences dialog, which the window doesn't blur behind, as
/// what it changes shows there.
pub const PREFERENCES: &str = "insulr-preferences";

pub fn preferences_of(app: &Rc<App>, profile: Option<&str>, page: Option<&str>) {
    preferences_at(app, profile, page, None);
}

/// Opens Preferences searching for `query`, as typing it in their search
/// does.
pub fn preferences_finding(app: &Rc<App>, query: &str) {
    preferences_at(app, None, None, Some(query));
}

fn preferences_at(app: &Rc<App>, profile: Option<&str>, page: Option<&str>, query: Option<&str>) {
    // Its least size, for its narrow layout's breakpoint.
    let dialog = adw::Dialog::builder()
        .css_classes([PREFERENCES])
        .content_width(1080)
        .content_height(740)
        .width_request(360)
        .height_request(300)
        .build();
    asking::titled(&dialog, said!("Preferences"));
    let nav = adw::NavigationView::new();
    let toasts = longer::toasts();
    let prefs = Prefs { dialog: dialog.downgrade(), nav: nav.downgrade(), toasts: toasts.downgrade() };

    // Insulr's own pages, made now.
    let shared = adw::PreferencesPage::builder().name(SHARED_PAGE).title(pgettext("a heading", "General")).build();
    shared.add(&quitting_group(app));
    shared.add(&palette_group(app));
    shared.add(&usage_group(app));
    shared.add(&desktop_group(&prefs));
    shared.add(&files_group(&prefs));
    let (shortcuts, search) = shortcuts_page(&Rc::downgrade(app));
    let (prefix, prefix_search) = prefix_page(&Rc::downgrade(app));
    // Escape clears the search, and then closes Preferences as it would
    // anywhere else.
    for search in [&search, &prefix_search] {
        search.connect_stop_search(glib::clone!(
            #[weak]
            dialog,
            move |search| {
                if search.text().is_empty() {
                    dialog.close();
                } else {
                    search.set_text("");
                }
            }
        ));
    }

    let status = app.status.borrow().clone();
    let shown = app.profile_id();
    let mut sections: Vec<(Section, String, String, gio::Icon)> = vec![
        (
            Section::App(SHARED_PAGE),
            pgettext("a heading", "General"),
            // Translators: Under General, whose preferences are the same in
            // every window and profile.
            gettext("Every window's and profile's"),
            gio::ThemedIcon::new("preferences-system-symbolic").upcast(),
        ),
        (
            Section::App(SHORTCUTS_PAGE),
            gettext("Shortcuts"),
            String::new(),
            gio::ThemedIcon::new("preferences-desktop-keyboard-shortcuts-symbolic").upcast(),
        ),
        (
            Section::App(PREFIX_PAGE),
            gettext("Prefix"),
            // Translators: tmux is a program.
            gettext("A key before another, as in tmux"),
            gio::ThemedIcon::new("input-keyboard-symbolic").upcast(),
        ),
    ];
    for p in &status.profiles {
        let profile = app.profile(&p.id);
        let icon = crate::profiles::icon(&profile.icon())
            .unwrap_or_else(|| gio::ThemedIcon::new(crate::profiles::DEFAULT_ICON).upcast());
        let note = if p.id == shown { gettext("Shown in this window") } else { String::new() };
        sections.push((Section::Profile(p.id.clone()), p.name.clone(), note, icon));
    }

    // Tab goes on to the part picked, which the arrows pick.
    let list =
        gtk::ListBox::builder().css_classes(["navigation-sidebar"]).tab_behavior(gtk::ListTabBehavior::Item).build();
    let mut rows = Vec::new();
    for (section, title, note, icon) in &sections {
        let line = gtk::Box::builder().spacing(12).margin_top(4).margin_bottom(4).build();
        line.append(&gtk::Image::builder().gicon(icon).pixel_size(16).build());
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
        text.append(&gtk::Label::builder().label(title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
        if !note.is_empty() {
            text.append(&gtk::Label::builder().label(note).xalign(0.0).css_classes(["caption", "dim-label"]).build());
        }
        line.append(&text);
        let kind = if matches!(section, Section::App(_)) { "app" } else { "profile" };
        let row = gtk::ListBoxRow::builder().child(&line).name(kind).build();
        a11y::name_row(&row);
        if let Section::Profile(id) = section {
            let app = Rc::downgrade(app);
            crate::window::reorderable_row(
                &row,
                "profiles",
                id,
                |_| true,
                move |dragged, here, after| {
                    if let Some(app) = app.upgrade() {
                        app.reorder_profile(dragged, here, after);
                    }
                },
            );
        }
        list.append(&row);
        rows.push((row.downgrade(), section.clone()));
    }
    let rows: Rows = Rc::new(rows);
    // Insulr's pages, then the profiles in their order, which dragging one
    // here or `insulr preferences` changes.
    let place = {
        let (app, rows) = (Rc::downgrade(app), rows.clone());
        move |row: &gtk::ListBoxRow| -> (bool, usize) {
            let at = rows.iter().position(|(r, _)| r.upgrade().as_ref() == Some(row));
            match at.map(|at| (at, &rows[at].1)) {
                Some((_, Section::Profile(id))) => {
                    let app = app.upgrade();
                    let at = app.and_then(|app| app.status.borrow().profiles.iter().position(|p| p.id == *id));
                    (true, at.unwrap_or(usize::MAX))
                }
                Some((at, Section::App(_))) => (false, at),
                None => (true, usize::MAX),
            }
        }
    };
    list.set_sort_func(move |a, b| place(a).cmp(&place(b)).into());
    let sorted = list.downgrade();
    app.follow_status(move |_| sorted.upgrade().inspect(|list| list.invalidate_sort()).is_some());
    // A heading over each part: Insulr's own, then the profiles.
    list.set_header_func(|row, before| {
        let heading = match (row.widget_name().as_str(), before.map(|b| b.widget_name())) {
            ("app", None) => Some("Insulr".to_string()),
            ("profile", Some(name)) if name == "app" => Some(gettext("Profiles")),
            _ => None,
        };
        row.set_header(
            heading
                .map(|h| {
                    gtk::Label::builder()
                        .label(h)
                        .xalign(0.0)
                        .margin_start(12)
                        .margin_top(12)
                        .margin_bottom(6)
                        .css_classes(["heading", "dim-label"])
                        .build()
                })
                .as_ref(),
        );
    });
    let parts = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).build();
    let sidebar_view = adw::ToolbarView::builder().content(&parts).build();
    sidebar_view.add_top_bar(&adw::HeaderBar::new());
    // Searches Insulr's pages and a profile's: the one whose part of the
    // sidebar is picked, or the one shown.
    let find = gtk::SearchEntry::builder()
        .placeholder_text(gettext("Search preferences"))
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .build();
    a11y::name_entry(&find);
    sidebar_view.add_top_bar(&find);
    let content = adw::NavigationPage::builder().title(gettext("Preferences")).child(&nav).build();
    let split = adw::NavigationSplitView::builder()
        .sidebar(&adw::NavigationPage::builder().title(gettext("Preferences")).child(&sidebar_view).build())
        .content(&content)
        .min_sidebar_width(200.0)
        .max_sidebar_width(260.0)
        .build();
    toasts.set_child(Some(&split));
    dialog.set_child(Some(&toasts));
    // Narrow, the sidebar and the page show one at a time.
    if let Ok(condition) = adw::BreakpointCondition::parse("max-width: 640sp") {
        let narrow = adw::Breakpoint::new(condition);
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        dialog.add_breakpoint(narrow);
    }

    // Each part's page, made the first time it's shown, and a profile's tabs.
    let made: Rc<RefCell<Vec<Made>>> = Rc::default();
    let saves: Rc<RefCell<Vec<Save>>> = Rc::default();
    let titled = |title: &str, page: &adw::PreferencesPage| {
        let view = adw::ToolbarView::builder().content(page).build();
        view.add_top_bar(&adw::HeaderBar::new());
        adw::NavigationPage::builder().title(title).child(&view).build()
    };
    let app_pages = [
        (SHARED_PAGE, titled(&pgettext("a heading", "General"), &shared)),
        (SHORTCUTS_PAGE, titled(&gettext("Shortcuts"), &shortcuts)),
        (PREFIX_PAGE, titled(&gettext("Prefix"), &prefix)),
    ];
    for (name, page) in app_pages {
        made.borrow_mut().push((Section::App(name), page, None));
    }
    let titles: Rc<Vec<(Section, String)>> =
        Rc::new(sections.iter().map(|(s, t, ..)| (s.clone(), t.clone())).collect());
    let make = {
        let (app, prefs, made, saves, titles) =
            (Rc::downgrade(app), prefs.clone(), made.clone(), saves.clone(), titles.clone());
        Rc::new(move |section: &Section| -> Option<(adw::NavigationPage, Option<adw::ViewStack>)> {
            let found =
                made.borrow().iter().find(|(s, ..)| s == section).map(|(_, page, stack)| (page.clone(), stack.clone()));
            match (found, section) {
                (Some(found), _) => Some(found),
                (None, Section::App(_)) => None,
                (None, Section::Profile(id)) => {
                    let app = app.upgrade()?;
                    let title = titles.iter().find(|(s, _)| s == section).map(|(_, t)| t.clone()).unwrap_or_default();
                    let (pages, save) = profile_pages(&app, &app.profile(id), &prefs);
                    saves.borrow_mut().push(save);
                    let stack = adw::ViewStack::new();
                    for page in &pages {
                        let icon = page.icon_name().unwrap_or_default();
                        let name = PreferencesPageExt::name(page).unwrap_or_default();
                        stack.add_titled_with_icon(page, Some(&name), &page.title(), &icon);
                    }
                    // Its tabs along the bottom, under its name. They scroll
                    // where large text leaves them no room, rather than hold
                    // the page to their width.
                    let switcher = adw::ViewSwitcherBar::builder().stack(&stack).reveal(true).build();
                    // Translators: What a screen reader calls the tabs of
                    // Preferences.
                    a11y::name_tab_lists(&switcher, &pgettext("Preferences", "Pages"));
                    longer::whole_under_pointer(&switcher);
                    let switcher = gtk::ScrolledWindow::builder()
                        .child(&switcher)
                        .vscrollbar_policy(gtk::PolicyType::Never)
                        .propagate_natural_height(true)
                        .build();
                    let view = adw::ToolbarView::builder().content(&stack).build();
                    view.add_top_bar(&adw::HeaderBar::new());
                    view.add_bottom_bar(&switcher);
                    let page = adw::NavigationPage::builder().title(&title).child(&view).build();
                    made.borrow_mut().push((section.clone(), page.clone(), Some(stack.clone())));
                    Some((page, Some(stack)))
                }
            }
        })
    };
    // The part shown, and whether search results are shown in its place.
    let current: Rc<RefCell<Option<Section>>> = Rc::default();
    let searching = Rc::new(Cell::new(false));
    // Typing on the Shortcuts or Prefix page searches it.
    let type_to_search = {
        let search = search.clone();
        Rc::new(move |section: &Section| {
            if *section == Section::App(SHORTCUTS_PAGE) {
                search.grab_focus();
            } else if *section == Section::App(PREFIX_PAGE) {
                prefix_search.grab_focus();
            }
        })
    };
    let show = {
        let (make, current, searching, titles) = (make.clone(), current.clone(), searching.clone(), titles.clone());
        let (nav, content, split, list) = (nav.downgrade(), content.downgrade(), split.downgrade(), list.downgrade());
        let parts = parts.downgrade();
        let type_to_search = type_to_search.clone();
        Rc::new(move |section: &Section, tab: Option<&str>| {
            let (Some(nav), Some(content), Some(split)) = (nav.upgrade(), content.upgrade(), split.upgrade()) else {
                return;
            };
            let Some((page, stack)) = make(section) else { return };
            let title = titles.iter().find(|(s, _)| s == section).map(|(_, t)| t.clone()).unwrap_or_default();
            if let (Some(stack), Some(tab)) = (&stack, tab) {
                stack.set_visible_child_name(tab);
            }
            nav.replace(&[page]);
            content.set_title(&title);
            split.set_show_content(true);
            *current.borrow_mut() = Some(section.clone());
            searching.set(false);
            if let Some(parts) = parts.upgrade() {
                parts.set_can_focus(true);
            }
            // Not while the arrows go through the sidebar.
            if !list.upgrade().is_some_and(|list| list.focus_child().is_some()) {
                type_to_search(section);
            }
        })
    };
    // What's typed in the sidebar's search: the rows that have it, in
    // place of the part picked, until it's cleared.
    let results = {
        let (make, current, searching, titles) = (make.clone(), current.clone(), searching.clone(), titles.clone());
        let (nav, content, split) = (nav.downgrade(), content.downgrade(), split.downgrade());
        let (shared, search, show, rows) = (shared.downgrade(), search.downgrade(), show.clone(), rows.clone());
        let parts = parts.downgrade();
        let opened = profile.map(String::from).unwrap_or_else(|| shown.clone());
        move |query: &str| {
            let (Some(nav), Some(content), Some(split), Some(shared)) =
                (nav.upgrade(), content.upgrade(), split.upgrade(), shared.upgrade())
            else {
                return;
            };
            let general = search::Place {
                section: Section::App(SHARED_PAGE),
                tab: None,
                called: pgettext("a heading", "General"),
            };
            let mut found = search::find(query, &shared, &general);
            let profile = match current.borrow().as_ref() {
                Some(Section::Profile(id)) => Section::Profile(id.clone()),
                _ => Section::Profile(opened.clone()),
            };
            let name = titles.iter().find(|(s, _)| *s == profile).map(|(_, t)| t.clone()).unwrap_or_default();
            if let Some((_, Some(stack))) = make(&profile) {
                let pages = stack.pages();
                for page in (0..pages.n_items()).filter_map(|i| pages.item(i).and_downcast::<adw::ViewStackPage>()) {
                    let Some(prefs) = page.child().downcast::<adw::PreferencesPage>().ok() else { continue };
                    let tab = search::Place {
                        section: profile.clone(),
                        tab: page.name().map(String::from),
                        called: format!("{name} › {}", page.title().unwrap_or_default()),
                    };
                    found.extend(search::find(query, &prefs, &tab));
                }
            }
            search::rank(&mut found);
            let shortcuts = SHORTCUTS
                .iter()
                .filter(|s| {
                    let keys = shortcuts::searched(s);
                    matches_search(query, &format!("{} {} {}", s.title.get(), s.section.get(), keys.join(" ")), &keys)
                })
                .count();
            let go: Rc<dyn Fn(&search::Found)> = {
                let (show, rows) = (show.clone(), rows.clone());
                Rc::new(move |found: &search::Found| {
                    pick(&rows, &found.section);
                    show(&found.section, found.tab.as_deref());
                    if let Some(row) = found.row.upgrade() {
                        search::reveal(&row);
                    }
                })
            };
            let to_shortcuts: Rc<dyn Fn()> = {
                let (show, rows, search, query) = (show.clone(), rows.clone(), search.clone(), query.to_string());
                Rc::new(move || {
                    let section = Section::App(SHORTCUTS_PAGE);
                    pick(&rows, &section);
                    show(&section, None);
                    if let Some(search) = search.upgrade() {
                        search.set_text(&query);
                    }
                })
            };
            nav.replace(&[search::results(found, shortcuts, go, to_shortcuts)]);
            content.set_title(&pgettext("an action", "Search"));
            split.set_show_content(true);
            searching.set(true);
            // Tab goes on to the results. In the sidebar, the focus would
            // show the part it's on in their place.
            if let Some(parts) = parts.upgrade() {
                parts.set_can_focus(false);
            }
        }
    };
    find.connect_search_changed(glib::clone!(
        #[strong]
        show,
        #[strong]
        current,
        #[strong]
        searching,
        move |find| {
            let query = find.text();
            if !query.trim().is_empty() {
                results(query.trim());
            } else if searching.get() {
                let back = current.borrow().clone();
                if let Some(section) = back {
                    show(&section, None);
                }
            }
        }
    ));
    // Escape clears the search, and then closes Preferences.
    find.connect_stop_search(glib::clone!(
        #[weak]
        dialog,
        move |find| {
            if find.text().is_empty() {
                dialog.close();
            } else {
                find.set_text("");
            }
        }
    ));
    // Enter goes to the first row found.
    find.connect_activate(glib::clone!(
        #[weak]
        nav,
        move |_| {
            if let Some(row) = nav.visible_page().and_then(|page| search::first(page.upcast_ref())) {
                ActionRowExt::activate(&row);
            }
        }
    ));
    // Down goes to it, to go through the rest from there.
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        nav,
        #[strong]
        searching,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if !searching.get() || !matches!(key, gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down) {
                return glib::Propagation::Proceed;
            }
            if let Some(row) = nav.visible_page().and_then(|page| search::first(page.upcast_ref())) {
                row.grab_focus();
            }
            glib::Propagation::Stop
        }
    ));
    find.add_controller(keys);
    let focus_find = gtk::ShortcutController::new();
    focus_find.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>f"),
        Some(gtk::CallbackAction::new(glib::clone!(
            #[weak]
            find,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _| {
                find.grab_focus();
                glib::Propagation::Stop
            }
        ))),
    ));
    dialog.add_controller(focus_find);
    let on_row = (show.clone(), rows.clone());
    list.connect_row_activated(move |_, row| {
        if let Some(section) = section_of(&on_row.1, row) {
            (on_row.0)(section, None);
            type_to_search(section);
        }
    });
    let on_select = (show.clone(), rows.clone());
    list.connect_row_selected(move |_, row| {
        if let Some(section) = row.and_then(|row| section_of(&on_select.1, row)) {
            (on_select.0)(section, None);
        }
    });

    // Opens on `page`: Insulr's, or one of the profile's tabs.
    let opened = profile.map(String::from).unwrap_or_else(|| shown.clone());
    let (start, tab) = match page {
        Some(name) if [SHARED_PAGE, SHORTCUTS_PAGE, PREFIX_PAGE].contains(&name) => (
            Section::App(match name {
                SHARED_PAGE => SHARED_PAGE,
                PREFIX_PAGE => PREFIX_PAGE,
                _ => SHORTCUTS_PAGE,
            }),
            None,
        ),
        tab => (Section::Profile(opened.clone()), tab),
    };
    if pick(&rows, &start)
        && let Some(tab) = tab
    {
        show(&start, Some(tab));
    }
    dialog.connect_closed(move |_| {
        for save in saves.borrow().iter() {
            save();
        }
    });
    app.show_form(&dialog);
    if let Some(query) = query {
        find.set_text(query);
        find.grab_focus();
        find.set_position(-1);
    }
}

/// Preferences' sidebar rows, each with the part it shows.
type Rows = Rc<Vec<(glib::WeakRef<gtk::ListBoxRow>, Section)>>;

/// The part Preferences' sidebar row `row` shows.
fn section_of<'a>(rows: &'a Rows, row: &gtk::ListBoxRow) -> Option<&'a Section> {
    rows.iter().find(|(r, _)| r.upgrade().as_ref() == Some(row)).map(|(_, section)| section)
}

/// Picks `section`'s row in Preferences' sidebar, if it has one.
fn pick(rows: &Rows, section: &Section) -> bool {
    let row = rows.iter().find(|(_, s)| s == section).and_then(|(row, _)| row.upgrade());
    let list = row.as_ref().and_then(|row| row.parent()).and_downcast::<gtk::ListBox>();
    if let (Some(row), Some(list)) = (&row, list) {
        list.select_row(Some(row));
        return true;
    }
    false
}

/// What runs in place of each program the preferences pick that isn't
/// there, a sentence each.
#[derive(Default)]
pub struct Fallbacks {
    pub terminal: Option<String>,
    pub browser: Option<String>,
    pub editor: Option<String>,
    pub viewer: Option<String>,
}

impl Fallbacks {
    pub fn all(self) -> impl Iterator<Item = String> {
        [self.terminal, self.browser, self.editor, self.viewer].into_iter().flatten()
    }
}

pub fn fallbacks(settings: &settings::Settings) -> Fallbacks {
    // Each is a part of a sentence below.
    let missing = |program: &str, command: Option<&str>| match command {
        // Translators: {program} is such as Kitty.
        None => gettext!("{program} isn't installed", program),
        // Translators: Other is what a setting can be, for a program of your
        // own.
        Some(command) if command.trim().is_empty() => gettext("Other has no command"),
        // Translators: Other is what a setting can be, for a program of your
        // own.
        Some(_) => gettext("Other's command isn't found"),
    };
    let terminal = (settings.terminal != Terminal::Builtin && app::terminal_for(settings).is_none()).then(|| {
        let command = (settings.terminal == Terminal::Custom).then_some(settings.custom_terminal.as_str());
        gettext!(
            // Translators: {problem} is such as "Kitty isn't installed" or
            // "Other has no command".
            "{problem}, so terminal panes use the built-in terminal",
            problem = missing(&settings.terminal.label(), command),
        )
    });
    let browser = (settings.browser != Browser::Builtin && app::browser_for(settings).is_none()).then(|| {
        let command = (settings.browser == Browser::Custom).then_some(settings.custom_browser.as_str());
        gettext!(
            "{problem}, so browser panes use the built-in browser",
            problem = missing(&settings.browser.label(), command),
        )
    });
    let viewer =
        (settings.viewer == Viewer::Custom && app::installed_words(&settings.custom_viewer).is_none()).then(|| {
            gettext!(
                "{problem}, so the built-in viewer shows every file",
                problem = missing("", Some(&settings.custom_viewer)),
            )
        });
    let editor = settings.editor.and_then(|picked| {
        let chosen = editor::chosen(settings);
        if chosen.as_ref().is_some_and(|c| c.editor == picked) {
            return None;
        }
        let command = (picked == Editor::Custom).then_some(settings.custom_editor.as_str());
        let problem = missing(&picked.label(), command);
        Some(match chosen {
            Some(c) => gettext!("{problem}, so editor panes run {editor}", problem, editor = c.editor.label()),
            None => gettext!("{problem}, so editor panes have nothing to run", problem),
        })
    });
    Fallbacks { terminal, browser, editor, viewer }
}

thread_local! {
    static NOTED: RefCell<std::collections::HashSet<String>> = RefCell::default();
}

/// Toasts what the settings files got wrong, and each program `settings`
/// pick that isn't there, once each while Insulr runs.
pub fn note_settings(app: &App, settings: &settings::Settings) {
    for problem in settings::take_problems() {
        app.toast(&problem);
    }
    for note in fallbacks(settings).all() {
        if NOTED.with(|n| n.borrow_mut().insert(note.clone())) {
            app.toast(&gettext!("{problem}. Choose another in Preferences.", problem = note));
        }
    }
}

/// Preferences' list of shortcuts, each with its keys; choosing one asks
/// for new keys.
pub fn shortcuts_page(app: &Weak<App>) -> (adw::PreferencesPage, gtk::SearchEntry) {
    let page = adw::PreferencesPage::builder()
        .name(SHORTCUTS_PAGE)
        .title(gettext("Shortcuts"))
        .icon_name("preferences-desktop-keyboard-shortcuts-symbolic")
        .build();
    // Filters the list below as you type, on the page or in it.
    let search = gtk::SearchEntry::builder()
        // Translators: A key is found by the start of its name in your
        // language, so "strg+tab" finds Strg+Tabulator in German, and by its
        // English name.
        .placeholder_text(gettext("Search by name or keys, such as ctrl+tab"))
        .search_delay(0)
        .hexpand(true)
        .build();
    a11y::name_entry(&search);
    search.set_key_capture_widget(Some(&page));
    let nothing = gtk::Label::builder()
        .label(gettext("No shortcuts found"))
        .margin_top(12)
        .visible(false)
        .css_classes(["dim-label"])
        .build();
    a11y::say_changes(&nothing);
    // The sets of keys come first, and stay out of the way of a search.
    let refreshing: Rc<OnceCell<Weak<dyn Fn()>>> = Rc::default();
    let refresh_later = refreshing.clone();
    let (presets, pick_preset) = key_presets_group(
        app,
        &gettext("A set of keys for the shortcuts used most, in place of Page Up, Page Down, and the function keys."),
        Rc::new(move || {
            if let Some(refresh) = refresh_later.get().and_then(Weak::upgrade) {
                refresh();
            }
        }),
    );
    page.add(&presets);
    search.connect_search_changed(glib::clone!(
        #[weak]
        presets,
        move |search| presets.set_visible(search.text().is_empty())
    ));
    let search_group =
        adw::PreferencesGroup::builder().description(gettext("Choose a shortcut to change its keys.")).build();
    search_group.add(&search);
    search_group.add(&nothing);
    page.add(&search_group);
    let desktop = desktop_key_group();
    page.add(&desktop);
    struct Row {
        shortcut: &'static Shortcut,
        group: adw::PreferencesGroup,
        row: adw::ActionRow,
        keys: shortcuts::Keycaps,
        reset: gtk::Button,
        /// Each kind of pane's name and whether it gets the keys.
        kinds: Vec<(&'static str, gtk::CheckButton)>,
    }
    let rows: Rc<RefCell<Vec<Row>>> = Rc::default();
    // What Escape does in a peek or a preview, after their Close shortcut,
    // and the group they're in.
    let escape: Rc<RefCell<Option<(adw::PreferencesGroup, adw::ActionRow)>>> = Rc::default();
    let syncing = Rc::new(Cell::new(false));
    let filter: Rc<dyn Fn()> = {
        let (rows, escape, search, desktop) = (rows.clone(), escape.clone(), search.downgrade(), desktop.downgrade());
        Rc::new(move || {
            let query = search.upgrade().map(|s| s.text().to_string()).unwrap_or_default();
            let mut shown: Vec<adw::PreferencesGroup> = Vec::new();
            if let Some(desktop) = desktop.upgrade() {
                let keys = crate::hotkey::keys().into_iter().collect::<Vec<_>>();
                let text = format!("{} {} {}", desktop.title(), DESKTOP_KEY.get(), keys.join(" "));
                let visible = crate::hotkey::available() && matches_search(&query, &text, &keys);
                desktop.set_visible(visible);
                if visible {
                    shown.push(desktop);
                }
            }
            for r in rows.borrow().iter() {
                let keys = shortcuts::searched(r.shortcut);
                let off = match keys.is_empty() {
                    true => format!("off {}", pgettext("a shortcut", "Off")),
                    false => String::new(),
                };
                let text = format!(
                    "{} {} {} {} {off}",
                    r.shortcut.title.get(),
                    r.shortcut.section.get(),
                    keys.join(" "),
                    r.row.subtitle().unwrap_or_default()
                );
                let visible = matches_search(&query, &text, &keys);
                r.row.set_visible(visible);
                if visible && !shown.contains(&r.group) {
                    shown.push(r.group.clone());
                }
            }
            if let Some((group, row)) = escape.borrow().as_ref() {
                let text = [row.title(), group.title(), row.subtitle().unwrap_or_default()].join(" ");
                let text = format!("{text} {}", PeekEscape::labels().join(" "));
                let visible = matches_search(&query, &text, &[]);
                row.set_visible(visible);
                if visible && !shown.contains(group) {
                    shown.push(group.clone());
                }
            }
            for r in rows.borrow().iter() {
                r.group.set_visible(shown.contains(&r.group));
            }
            nothing.set_visible(shown.is_empty());
        })
    };
    let refilter = filter.clone();
    search.connect_search_changed(move |_| refilter());
    // Changing one can take keys from another, so they all redraw. The page
    // alone keeps this, as it keeps the rows: a row's own handler that did
    // would keep them all once Preferences closes.
    let refresh: Rc<dyn Fn()> = {
        let (rows, escape, syncing, filter) = (rows.clone(), escape.clone(), syncing.clone(), filter.clone());
        Rc::new(move || {
            pick_preset();
            syncing.set(true);
            if let Some((_, row)) = escape.borrow().as_ref() {
                row.set_subtitle(&match shortcuts::label(PEEK_CLOSE) {
                    // Translators: Under the setting for whether Escape closes
                    // a peek or preview, which {keys} close whatever it says.
                    // "{keys}: closes either way" is fine.
                    Some(keys) => gettext!("{keys} closes either way", keys),
                    // Translators: Under the setting for whether Escape closes
                    // a peek or preview, which this button closes whatever it
                    // says.
                    None => gettext("The close button closes either way"),
                });
            }
            for r in rows.borrow().iter() {
                r.keys.set_accelerator(&shortcuts::shown(r.shortcut).unwrap_or_default());
                r.reset.set_visible(shortcuts::is_changed(r.shortcut));
                let left = shortcuts::left_to(r.shortcut);
                for (kind, check) in &r.kinds {
                    check.set_active(left.iter().any(|k| k == kind));
                }
                let names: Vec<String> = PANE_KINDS
                    .iter()
                    .filter(|(kind, ..)| left.iter().any(|k| k == kind))
                    .map(|(_, _, name)| name.get())
                    .collect();
                let mut subtitle = Vec::new();
                if r.shortcut.digits {
                    // Translators: Under a shortcut set for the key 1: with
                    // the modifiers held for that, such as Alt, the keys 2 to
                    // 9 do it too.
                    subtitle.push(gettext("With the same modifiers, 2 to 9 too"));
                }
                if !names.is_empty() {
                    // Translators: The shortcut does nothing in these, whose
                    // programs get its keys. {names} is such as "terminals and
                    // built-in browsers". If they would need another form
                    // here, use a colon: "Left to: {names}".
                    subtitle.push(gettext!("Left to {names}", names = and_list(&names)));
                }
                r.row.set_subtitle(&i18n::notes(&subtitle));
            }
            syncing.set(false);
            filter();
        })
    };
    let mut groups: Vec<(crate::i18n::Text, adw::PreferencesGroup)> = Vec::new();
    for shortcut in SHORTCUTS {
        if !groups.iter().any(|(name, _)| *name == shortcut.section) {
            let group = adw::PreferencesGroup::builder().title(shortcut.section.get()).build();
            page.add(&group);
            groups.push((shortcut.section, group));
        }
        let group = &groups.iter().find(|(name, _)| *name == shortcut.section).expect("just added").1;
        let keys = shortcuts::Keycaps::new("");
        keys.set_disabled_text(&pgettext("a shortcut", "Off"));
        keys.set_valign(gtk::Align::Center);
        let reset = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text(gettext("Back to the default"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let row = adw::ActionRow::builder().title(shortcut.title.get()).activatable(true).build();
        row.add_suffix(&keys);
        row.add_suffix(&reset);
        // Which kinds of pane get its keys instead.
        let mut kinds = Vec::new();
        if shortcut.leavable() {
            let body = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .margin_top(6)
                .margin_bottom(6)
                .margin_start(6)
                .margin_end(6)
                .build();
            body.append(
                &gtk::Label::builder()
                    .label(gettext("Leave these keys to"))
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .build(),
            );
            for (kind, title, _) in PANE_KINDS {
                let check = gtk::CheckButton::with_label(&title.get());
                let (app_weak, done, syncing) = (app.clone(), Rc::downgrade(&refresh), syncing.clone());
                let rows = Rc::downgrade(&rows);
                check.connect_toggled(move |_| {
                    let Some(app) = app_weak.upgrade().filter(|_| !syncing.get()) else { return };
                    let (Some(rows), Some(done)) = (rows.upgrade(), done.upgrade()) else { return };
                    let chosen: Vec<String> = rows
                        .borrow()
                        .iter()
                        .find(|r| r.shortcut.id == shortcut.id)
                        .map(|r| r.kinds.iter().filter(|(_, c)| c.is_active()).map(|(k, _)| k.to_string()).collect())
                        .unwrap_or_default();
                    app.set_shortcut_left(shortcut.id, Some(chosen));
                    done();
                });
                body.append(&check);
                kinds.push((kind, check));
            }
            body.append(
                &gtk::Label::builder()
                    .label(gettext("Those panes get the keys instead of Insulr."))
                    .wrap(true)
                    .max_width_chars(28)
                    .xalign(0.0)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            let menu = gtk::MenuButton::builder()
                .icon_name("view-more-symbolic")
                .tooltip_text(gettext("Kinds of pane that get these keys instead"))
                .valign(gtk::Align::Center)
                .popover(&gtk::Popover::builder().child(&body).build())
                .css_classes(["flat"])
                .build();
            row.add_suffix(&menu);
        }
        let (app_weak, done) = (app.clone(), Rc::downgrade(&refresh));
        row.connect_activated(move |row| {
            if let (Some(app), Some(done)) = (app_weak.upgrade(), done.upgrade()) {
                ask_shortcut(&app, shortcut, row.upcast_ref(), done);
            }
        });
        let (app_weak, done) = (app.clone(), Rc::downgrade(&refresh));
        reset.connect_clicked(move |_| {
            if let (Some(app), Some(done)) = (app_weak.upgrade(), done.upgrade()) {
                app.set_shortcut(shortcut.id, None);
                app.set_shortcut_left(shortcut.id, None);
                done();
            }
        });
        group.add(&row);
        rows.borrow_mut().push(Row { shortcut, group: group.clone(), row, keys, reset, kinds });
        // What Escape does in a peek or a preview, beside their other
        // keys: a key that isn't a shortcut, which can't be plain Escape.
        if shortcut.id == PEEK_CLOSE {
            let app_weak = app.clone();
            let row = choice_row(
                // Translators: Escape is a key: the setting is what it does.
                &gettext("In a peek or preview: Escape"),
                "",
                &[
                    (PeekEscape::Closes, &gettext("Back to where it was opened")),
                    // Translators: Escape is a key, and interrupts the program.
                    (PeekEscape::Pane, &gettext("For a program that Escape interrupts, such as Claude Code")),
                ],
                app.upgrade().map(|app| app.peek_escape()).unwrap_or_default(),
                move |chosen: PeekEscape| {
                    if let Some(app) = app_weak.upgrade() {
                        app.set_peek_escape(chosen);
                    }
                },
            );
            row.set_use_markup(false);
            group.add(&row);
            *escape.borrow_mut() = Some((group.clone(), row));
        }
    }
    refresh();
    let _ = refreshing.set(Rc::downgrade(&refresh));
    // The prefix chosen on the Prefix page shows in the sets of keys.
    page.connect_map(move |_| refresh());
    (page, search)
}

/// The sets of keys, a row each, with the set the shortcuts have now
/// picked, or none while they have keys of their own. `changed` runs once
/// a set is picked; the function returned picks the set again, after a
/// shortcut's keys change.
fn key_presets_group(
    app: &Weak<App>,
    description: &str,
    changed: Rc<dyn Fn()>,
) -> (adw::PreferencesGroup, Rc<dyn Fn()>) {
    let group = adw::PreferencesGroup::builder().title(pgettext("a heading", "Keys")).build();
    if !description.is_empty() {
        group.set_description(Some(description));
    }
    let syncing = Rc::new(Cell::new(false));
    let mut checks: Vec<(KeyPreset, gtk::CheckButton)> = Vec::new();
    for preset in KeyPreset::ALL {
        let check = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
        if let Some((_, first)) = checks.first() {
            check.set_group(Some(first));
        }
        let row =
            adw::ActionRow::builder().title(preset.label()).subtitle(preset.about()).activatable_widget(&check).build();
        row.add_prefix(&check);
        group.add(&row);
        let (app, changed, syncing, preset) = (app.clone(), changed.clone(), syncing.clone(), *preset);
        check.connect_active_notify(move |check| {
            if syncing.get() || !check.is_active() {
                return;
            }
            if let Some(app) = app.upgrade() {
                app.set_key_preset(preset);
            }
            changed();
        });
        checks.push((preset, check));
    }
    let pick: Rc<dyn Fn()> = Rc::new(move || {
        syncing.set(true);
        let now = crate::window::presets::current();
        for (preset, check) in &checks {
            check.set_active(now == Some(*preset));
        }
        syncing.set(false);
    });
    pick();
    (group, pick)
}

const DESKTOP_KEY: Text = gettext_noop("Show or hide Insulr");

/// The desktop's key that shows the window used last from anywhere, or
/// hides it, where the desktop has the portal for one. The desktop asks
/// for its keys, and keeps them.
fn desktop_key_group() -> adw::PreferencesGroup {
    let row = adw::SwitchRow::builder().title(DESKTOP_KEY.get()).active(crate::window::hotkey::on()).build();
    let change =
        adw::ButtonRow::builder().title(gettext("Change Keys")).end_icon_name("adw-external-link-symbolic").build();
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Anywhere on the desktop"))
        // Translators: The workspace is the desktop's, and not one of Insulr's.
        .description(gettext("The window used last comes to the workspace you're on, or hides while it has the focus"))
        .visible(crate::hotkey::available())
        .build();
    group.add(&row);
    group.add(&change);
    let syncing = Rc::new(Cell::new(false));
    let refresh = {
        let (row, change, syncing) = (row.downgrade(), change.downgrade(), syncing.clone());
        move || {
            let (Some(row), Some(change)) = (row.upgrade(), change.upgrade()) else { return false };
            syncing.set(true);
            let on = crate::window::hotkey::on();
            let missing = crate::hotkey::missing_entry();
            row.set_active(on);
            row.set_sensitive(on || missing.is_none());
            row.set_subtitle(&match (crate::hotkey::keys(), missing) {
                (_, Some(entry)) => {
                    // Translators: {entry} is a file, such as
                    // dev.insulr.Insulr.desktop.
                    gettext!("Needs {entry} installed: the desktop gives keys only to apps it has an entry for", entry)
                }
                (Some(keys), _) if on => keys,
                _ if on => gettext("The desktop has no keys for it"),
                _ => gettext("The desktop asks which keys"),
            });
            change.set_visible(on && crate::hotkey::configurable());
            syncing.set(false);
            true
        }
    };
    refresh();
    crate::hotkey::watch(refresh);
    row.connect_active_notify(move |row| {
        if syncing.get() {
            return;
        }
        if let Err(e) = crate::window::hotkey::set_on(row.is_active()) {
            eprintln!("insulr: {}", e.english);
        }
    });
    change.connect_activated(|change| crate::hotkey::configure(change.root().and_downcast_ref::<gtk::Window>()));
    group
}

/// Whether every word of `query` is in `text`, case aside. A word with a
/// +, such as ctrl+tab, is keys: each of them starts the name of one in one
/// of `keys`, such as "Shift+Ctrl+Tab", in any order. A letter is that key
/// alone, and not each whose name starts with it.
fn matches_search(query: &str, text: &str, keys: &[String]) -> bool {
    let text = text.to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| {
        if word.len() > 1 && word.contains('+') {
            let wanted: Vec<&str> = word.split('+').filter(|k| !k.is_empty()).collect();
            let names = |name: &str, typed: &str| match typed.chars().count() {
                1 => name == typed,
                _ => name.starts_with(typed),
            };
            keys.iter().any(|k| {
                let k = k.to_lowercase();
                let have: Vec<&str> = k.split('+').collect();
                wanted.iter().all(|w| have.iter().any(|name| names(name, w)))
            })
        } else {
            text.contains(word)
        }
    })
}

/// The Shortcuts page's name, to open Preferences on it.
pub const SHORTCUTS_PAGE: &str = "shortcuts";
/// The Prefix page's name.
pub const PREFIX_PAGE: &str = "prefix";

/// The Prefix page: the prefix's keys, and the key after them that does
/// what each shortcut does. Shortcuts with no key after the prefix show
/// only as they're searched for.
pub fn prefix_page(app: &Weak<App>) -> (adw::PreferencesPage, gtk::SearchEntry) {
    let page = adw::PreferencesPage::builder()
        .name(PREFIX_PAGE)
        .title(gettext("Prefix"))
        .icon_name("input-keyboard-symbolic")
        .build();
    let prefix = shortcuts::find(PREFIX).expect("the prefix is a shortcut");
    let top = adw::PreferencesGroup::builder()
        .description(gettext(
            // Translators: tmux is a program.
            "A prefix is a key you press before another, in place of a shortcut's own keys, as tmux has: press \
             the prefix, let go, then one of the keys below. Pressed twice, the prefix goes to the pane. Wait a \
             moment after pressing it and a card shows the keys.",
        ))
        .build();
    let keys = shortcuts::Keycaps::new("");
    keys.set_disabled_text(&pgettext("a shortcut", "Off"));
    keys.set_valign(gtk::Align::Center);
    let prefix_row = adw::ActionRow::builder().title(gettext("Prefix")).activatable(true).build();
    prefix_row.add_suffix(&keys);
    top.add(&prefix_row);
    page.add(&top);
    let search = gtk::SearchEntry::builder()
        .placeholder_text(gettext("Search by name or key, or none for those without one"))
        .search_delay(0)
        .hexpand(true)
        .build();
    a11y::name_entry(&search);
    search.set_key_capture_widget(Some(&page));
    let search_group = adw::PreferencesGroup::builder()
        .title(gettext("After the prefix"))
        .description(gettext("Choose a shortcut to change its key. Search for one to give it a key it hasn't got."))
        .build();
    search_group.add(&search);
    page.add(&search_group);
    struct Row {
        shortcut: &'static Shortcut,
        group: adw::PreferencesGroup,
        row: adw::ActionRow,
        keys: gtk::Box,
        reset: gtk::Button,
    }
    let rows: Rc<RefCell<Vec<Row>>> = Rc::default();
    let filter: Rc<dyn Fn()> = {
        let (rows, search) = (rows.clone(), search.downgrade());
        Rc::new(move || {
            let query = search.upgrade().map(|s| s.text().to_string()).unwrap_or_default();
            let mut shown: Vec<adw::PreferencesGroup> = Vec::new();
            for r in rows.borrow().iter() {
                let caps = shortcuts::after_prefix_shown(r.shortcut);
                let keys = caps.join(" ");
                // Translators: What's typed to find the shortcuts without a
                // key after the prefix. "Search by name or key, or none for
                // those without one" says so.
                let none = if keys.is_empty() { pgettext("a search", "none") } else { String::new() };
                let text = format!("{} {} {keys} {none}", r.shortcut.title.get(), r.shortcut.section.get());
                // Typed keys are themselves: v isn't every title with a v.
                let typed = query.trim();
                let visible = match (typed.is_empty(), typed.chars().count() == 1) {
                    (true, _) => !keys.is_empty(),
                    (false, true) => caps.iter().any(|k| k == typed),
                    (false, false) => matches_search(typed, &text, &[]),
                };
                r.row.set_visible(visible);
                if visible && !shown.contains(&r.group) {
                    shown.push(r.group.clone());
                }
            }
            for r in rows.borrow().iter() {
                r.group.set_visible(shown.contains(&r.group));
            }
        })
    };
    let refilter = filter.clone();
    search.connect_search_changed(move |_| refilter());
    // Kept by the page alone (see `shortcuts_page`).
    let refresh: Rc<dyn Fn()> = {
        let (rows, filter, keys, prefix_row) = (rows.clone(), filter.clone(), keys.clone(), prefix_row.downgrade());
        Rc::new(move || {
            keys.set_accelerator(&shortcuts::shown(prefix).unwrap_or_default());
            if let Some(row) = prefix_row.upgrade() {
                row.set_subtitle(&if shortcuts::accels(prefix).is_empty() {
                    // Translators: Ctrl+B and Ctrl+A are keys.
                    gettext("Choose its keys, such as Ctrl+B or Ctrl+A, to use it")
                } else {
                    String::new()
                });
            }
            for r in rows.borrow().iter() {
                shortcuts::fill_caps(&r.keys, &shortcuts::after_prefix_shown(r.shortcut));
                r.reset.set_visible(shortcuts::after_prefix_changed(r.shortcut));
            }
            filter();
        })
    };
    let (app_weak, done) = (app.clone(), Rc::downgrade(&refresh));
    prefix_row.connect_activated(move |row| {
        if let (Some(app), Some(done)) = (app_weak.upgrade(), done.upgrade()) {
            ask_shortcut(&app, prefix, row.upcast_ref(), done);
        }
    });
    let mut groups: Vec<(crate::i18n::Text, adw::PreferencesGroup)> = Vec::new();
    for shortcut in SHORTCUTS.iter().filter(|s| shortcuts::takes_prefix(s)) {
        if !groups.iter().any(|(name, _)| *name == shortcut.section) {
            let group = adw::PreferencesGroup::builder().title(shortcut.section.get()).build();
            page.add(&group);
            groups.push((shortcut.section, group));
        }
        let group = &groups.iter().find(|(name, _)| *name == shortcut.section).expect("just added").1;
        let keys = shortcuts::after_prefix_caps(&[]);
        let reset = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text(gettext("Back to the default"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let row = adw::ActionRow::builder().title(shortcut.title.get()).activatable(true).build();
        row.add_suffix(&keys);
        row.add_suffix(&reset);
        let (app_weak, done) = (app.clone(), Rc::downgrade(&refresh));
        row.connect_activated(move |row| {
            if let (Some(app), Some(done)) = (app_weak.upgrade(), done.upgrade()) {
                ask_prefix_key(&app, shortcut, row.upcast_ref(), done);
            }
        });
        let (app_weak, done) = (app.clone(), Rc::downgrade(&refresh));
        reset.connect_clicked(move |_| {
            if let (Some(app), Some(done)) = (app_weak.upgrade(), done.upgrade()) {
                app.set_prefix_keys(shortcut.id, None);
                done();
            }
        });
        group.add(&row);
        rows.borrow_mut().push(Row { shortcut, group: group.clone(), row, keys, reset });
    }
    refresh();
    // A set of keys picked on the other page, or the prefix chosen there,
    // shows as this one does.
    page.connect_map(move |_| refresh());
    (page, search)
}

/// Asks for the key that does what `shortcut` does after the prefix. A key
/// another shortcut has goes to this one only once Replace confirms it;
/// Backspace leaves it none, and Escape as it is.
fn ask_prefix_key(app: &Rc<App>, shortcut: &'static Shortcut, parent: &gtk::Widget, done: Rc<dyn Fn()>) {
    let what = match shortcut.digits {
        true => gettext("Press the key for 1, after the prefix; 2 to 9 then go with it."),
        false => gettext("Press the key for it, after the prefix."),
    };
    let dialog = adw::AlertDialog::new(
        Some(&shortcut.title.get()),
        // Translators: Backspace and Escape are keys.
        Some(&i18n::sentences(&[what, gettext("Backspace leaves it none, and Escape leaves it as it is.")])),
    );
    let key = gtk::Label::builder().halign(gtk::Align::Center).css_classes(["keycap"]).visible(false).build();
    let note = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).visible(false).build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&key);
    body.append(&note);
    dialog.set_extra_child(Some(&body));
    dialog.add_responses(&[("cancel", &gettext("Cancel")), ("replace", &pgettext("an action", "Replace"))]);
    dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
    dialog.set_response_enabled("replace", false);
    dialog.set_close_response("cancel");

    // Gives `shortcut` this key, taking it from any other that has it.
    let apply: Rc<dyn Fn(Option<String>)> = {
        let app = Rc::downgrade(app);
        Rc::new(move |chosen: Option<String>| {
            let Some(app) = app.upgrade() else { return };
            let Some(chosen) = chosen else {
                app.set_prefix_keys(shortcut.id, Some(Vec::new()));
                done();
                return;
            };
            let taken = shortcuts::expand(&chosen, shortcut.digits);
            for keys in &taken {
                for _ in 0..SHORTCUTS.len() {
                    let Some(owner) = shortcuts::after_prefix_owner(keys, shortcut.id) else { break };
                    // One digit can't go without the others.
                    let left = match owner.digits {
                        true => Vec::new(),
                        false => shortcuts::after_prefix(owner)
                            .into_iter()
                            .filter(|k| !shortcuts::same_after(k, keys))
                            .collect(),
                    };
                    app.set_prefix_keys(owner.id, Some(left));
                }
            }
            app.set_prefix_keys(shortcut.id, Some(vec![chosen]));
            done();
        })
    };
    let pending: Rc<RefCell<Option<String>>> = Rc::default();
    let capture = gtk::EventControllerKey::new();
    capture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (apply_key, pending_key, dialog_weak) = (apply.clone(), pending.clone(), dialog.downgrade());
    capture.connect_key_pressed(move |capture, pressed, _, state| {
        let Some(dialog) = dialog_weak.upgrade() else { return glib::Propagation::Proceed };
        let plain = (state & gtk::accelerator_get_default_mod_mask()).is_empty();
        match pressed {
            gtk::gdk::Key::Escape if plain => return glib::Propagation::Proceed,
            gtk::gdk::Key::BackSpace if plain => {
                apply_key(None);
                dialog.close();
                return glib::Propagation::Stop;
            }
            gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter if plain && pending_key.borrow().is_some() => {
                if let Some(chosen) = pending_key.take() {
                    apply_key(Some(chosen));
                }
                dialog.close();
                return glib::Propagation::Stop;
            }
            _ => {}
        }
        let Some(event) = capture.current_event().and_then(|e| e.downcast::<gtk::gdk::KeyEvent>().ok()) else {
            return glib::Propagation::Stop;
        };
        let Some(chosen) = shortcuts::after_prefix_of(&event) else { return glib::Propagation::Stop };
        // The digit's modifiers, with 1 for the first of them.
        let chosen = match shortcut.digits {
            false => chosen,
            true if shortcuts::digit_of(&event).is_some() => {
                let mods = chosen.rsplit_once('>').map(|(mods, _)| format!("{mods}>")).unwrap_or_default();
                format!("{mods}1")
            }
            true => {
                note.set_label(&gettext("Press a digit."));
                note.set_visible(true);
                return glib::Propagation::Stop;
            }
        };
        key.set_label(&shortcuts::after_prefix_label(&chosen));
        key.set_visible(true);
        let mut owners: Vec<&Shortcut> = Vec::new();
        for keys in shortcuts::expand(&chosen, shortcut.digits) {
            if let Some(owner) = shortcuts::after_prefix_owner(&keys, shortcut.id)
                && !owners.iter().any(|o| o.id == owner.id)
            {
                owners.push(owner);
            }
        }
        if owners.is_empty() {
            apply_key(Some(chosen));
            dialog.close();
            return glib::Propagation::Stop;
        }
        let names: Vec<String> = owners.iter().map(|o| i18n::quoted(&o.title.get())).collect();
        note.set_label(&gettext!(
            // Translators: {shortcuts} is what the key does, such as “Next
            // tab”, or several of them. Replace is a button.
            "{key} is already for {shortcuts} after the prefix. Replace takes it from there.",
            key = shortcuts::after_prefix_label(&chosen),
            shortcuts = and_list(&names),
        ));
        note.set_visible(true);
        *pending_key.borrow_mut() = Some(chosen);
        dialog.set_response_enabled("replace", true);
        glib::Propagation::Stop
    });
    dialog.add_controller(capture);
    dialog.connect_response(Some("replace"), move |_, _| {
        if let Some(chosen) = pending.take() {
            apply(Some(chosen));
        }
    });
    dialog.present(Some(parent));
}

/// Kinds of pane (`panes::Kind::name`) shortcuts can be left to, and what
/// lists call them, first by themselves and then in a sentence.
const PANE_KINDS: [(&str, Text, Text); 3] = [
    ("terminal", gettext_noop("Terminals"), pgettext_noop("Left to {names}", "terminals")),
    ("browser", gettext_noop("Built-in browsers"), pgettext_noop("Left to {names}", "built-in browsers")),
    ("app", gettext_noop("Application panes"), pgettext_noop("Left to {names}", "application panes")),
];

/// "a", "a and b", "a, b, and c".
pub fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        // Translators: A list of two things: {items} is the first, and {last}
        // the second.
        [first, last] => gettext!("{items} and {last}", items = first, last),
        // Translators: The end of a list of three things or more, whose other
        // items are {items}, with commas between them. Leave out the comma
        // before "and" where your language has none there.
        [rest @ .., last] => gettext!("{items}, and {last}", items = i18n::list(rest), last),
    }
}

/// The accelerators chosen for a shortcut, and another that the key pressed
/// for them is (see `shortcuts::other_accel_of`).
type ChosenKeys = (Vec<String>, Option<String>);

/// Asks for new keys for `shortcut`. Keys another shortcut has go to this
/// one only once Replace confirms it; Backspace turns it off, and Escape
/// leaves it as it was.
pub fn ask_shortcut(app: &Rc<App>, shortcut: &'static Shortcut, parent: &gtk::Widget, done: Rc<dyn Fn()>) {
    let what = if shortcut.digits {
        // Translators: Alt+1 are keys.
        gettext("Press the keys for 1, such as Alt+1; the same modifiers then go with 2 to 9.")
    } else {
        gettext("Press the keys for it.")
    };
    let dialog = adw::AlertDialog::new(
        Some(&shortcut.title.get()),
        // Translators: Backspace and Escape are keys.
        Some(&i18n::sentences(&[what, gettext("Backspace turns it off, and Escape leaves it as it is.")])),
    );
    let keys = shortcuts::Keycaps::new(&shortcuts::shown(shortcut).unwrap_or_default());
    keys.set_disabled_text(&pgettext("a shortcut", "Off"));
    keys.set_halign(gtk::Align::Center);
    let note = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).visible(false).build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&keys);
    body.append(&note);
    dialog.set_extra_child(Some(&body));
    dialog.add_responses(&[("cancel", &gettext("Cancel")), ("replace", &pgettext("an action", "Replace"))]);
    dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
    dialog.set_response_enabled("replace", false);
    dialog.set_close_response("cancel");

    // Gives `shortcut` these keys, taking them from any other that has them.
    let apply: Rc<dyn Fn(ChosenKeys)> = {
        let app = Rc::downgrade(app);
        Rc::new(move |(accels, other): ChosenKeys| {
            let Some(app) = app.upgrade() else { return };
            for accel in accels.iter().chain(&other) {
                for _ in 0..SHORTCUTS.len() {
                    let Some(owner) = shortcuts::owner(accel, shortcut.id) else { break };
                    // One digit can't go without the others.
                    let left = if owner.digits {
                        Vec::new()
                    } else {
                        shortcuts::accels(owner).into_iter().filter(|a| !shortcuts::same(a, accel)).collect()
                    };
                    app.set_shortcut(owner.id, Some(left));
                }
            }
            app.set_shortcut(shortcut.id, Some(accels));
            done();
        })
    };
    let pending: Rc<RefCell<Option<ChosenKeys>>> = Rc::default();
    let capture = gtk::EventControllerKey::new();
    capture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (apply_key, pending_key, dialog_weak) = (apply.clone(), pending.clone(), dialog.downgrade());
    capture.connect_key_pressed(move |capture, key, _, state| {
        let Some(dialog) = dialog_weak.upgrade() else { return glib::Propagation::Proceed };
        let plain = (state & gtk::accelerator_get_default_mod_mask()).is_empty();
        match key {
            gtk::gdk::Key::Escape if plain => return glib::Propagation::Proceed,
            gtk::gdk::Key::BackSpace if plain => {
                apply_key((Vec::new(), None));
                dialog.close();
                return glib::Propagation::Stop;
            }
            gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter if plain && pending_key.borrow().is_some() => {
                if let Some(chosen) = pending_key.take() {
                    apply_key(chosen);
                }
                dialog.close();
                return glib::Propagation::Stop;
            }
            _ => {}
        }
        let Some(event) = capture.current_event().and_then(|e| e.downcast::<gtk::gdk::KeyEvent>().ok()) else {
            return glib::Propagation::Stop;
        };
        // Wait for the key that goes with the modifiers.
        if shortcuts::is_modifier(&event) {
            return glib::Propagation::Stop;
        }
        let digit = shortcut.digits.then(|| shortcuts::digit_accel_of(&event)).flatten();
        let Some(accel) = digit.or_else(|| shortcuts::accel_of(&event)) else {
            note.set_label(&gettext("Use Ctrl, Alt, or Super with that key, so typing still works."));
            note.set_visible(true);
            dialog.set_response_enabled("replace", false);
            pending_key.take();
            return glib::Propagation::Stop;
        };
        let accels = shortcuts::expand(&accel, shortcut.digits);
        let other = shortcuts::other_accel_of(&event, shortcut.digits);
        keys.set_accelerator(&accels[0]);
        let mut owners: Vec<&Shortcut> = Vec::new();
        for owner in accels.iter().chain(&other).filter_map(|a| shortcuts::owner(a, shortcut.id)) {
            if !owners.iter().any(|o| o.id == owner.id) {
                owners.push(owner);
            }
        }
        if owners.is_empty() {
            apply_key((accels, None));
            dialog.close();
            return glib::Propagation::Stop;
        }
        let names: Vec<String> = owners.iter().map(|o| i18n::quoted(&o.title.get())).collect();
        let off = owners.iter().any(|o| o.digits);
        let (keys, does) = (shortcuts::accel_label(&accels[0]).unwrap_or_default(), and_list(&names));
        let taken = match shortcut.digits {
            // Translators: {shortcuts} is what the keys do, such as “Next
            // tab”.
            true => gettext!("{keys} and the others are already for {shortcuts}.", keys, shortcuts = does),
            false => gettext!("{keys} is already for {shortcuts}.", keys, shortcuts = does),
        };
        let replace = match (off, shortcut.digits) {
            // Translators: Replace is a button, and there is what those keys
            // do now.
            (true, _) => gettext("Replace turns those keys off there."),
            // Translators: Replace is a button, and them are keys that do
            // something else.
            (false, true) => gettext("Replace takes them from there."),
            // Translators: Replace is a button, and it a key that does
            // something else.
            (false, false) => gettext("Replace takes it from there."),
        };
        note.set_label(&i18n::sentences(&[taken, replace]));
        note.set_visible(true);
        *pending_key.borrow_mut() = Some((accels, other));
        dialog.set_response_enabled("replace", true);
        glib::Propagation::Stop
    });
    dialog.add_controller(capture);
    dialog.connect_response(Some("replace"), move |_, _| {
        if let Some(chosen) = pending.take() {
            apply(chosen);
        }
    });
    dialog.present(Some(parent));
}

/// A grid of swatches for a color, an accent color or any other, and one
/// of icons from `icons`, starting on `color` and `icon`. `none` is the
/// tooltip of the swatch for no color and the icon it shows until it's
/// picked, and `title` the color chooser's. With `pictures`, `picture` is
/// a row for a picture from a file instead, kept as its path, chosen from
/// where `pictures` says to start. `color` and `icon` keep what's picked,
/// and `picked` is called as a color is. `css` gives the custom swatch its
/// color; whoever shows the grids removes it from the display once they
/// go.
struct LookPicker {
    colors: gtk::FlowBox,
    icons: gtk::FlowBox,
    picture: Option<gtk::ListBox>,
    color: Rc<RefCell<String>>,
    picked: Picked,
    icon: Rc<RefCell<String>>,
    css: gtk::CssProvider,
}

/// What's called as a color is picked, once the grid's shown has set it.
pub type Picked = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// A grid of swatches called `name` that flows into as many columns as fit.
fn swatch_grid(name: &str) -> gtk::FlowBox {
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .min_children_per_line(5)
        .max_children_per_line(10)
        .column_spacing(6)
        .row_spacing(6)
        .homogeneous(true)
        .build();
    a11y::name(&grid, name);
    grid
}

/// A grid of swatches for a color, starting on `color`: the accent
/// colors, any other from the color chooser, whose title is `title`, then
/// `choices`, each a value, its tooltip and the icon its swatch shows until
/// it's picked, such as `""` for none. With those last, the accent colors
/// line up from one grid to the next. `chosen` keeps what's picked,
/// and `picked` is called as it changes. `css` gives the custom swatch,
/// which has the class `key`, its color, and the desktop's accent its own;
/// whoever shows the grid removes it from the display once it goes.
pub struct ColorGrid {
    pub grid: gtk::FlowBox,
    pub chosen: Rc<RefCell<String>>,
    pub picked: Picked,
    pub css: gtk::CssProvider,
}

impl ColorGrid {
    /// For a dialog over `window`.
    pub fn new(
        window: &gtk::Window,
        key: &'static str,
        color: &str,
        choices: &[(&'static str, Text, Option<&'static str>)],
        title: &str,
    ) -> Self {
        let chosen_color = Rc::new(RefCell::new(color.to_string()));
        let on_pick: Picked = Rc::default();
        let tell = {
            let on_pick = on_pick.clone();
            move || {
                let call = on_pick.borrow().clone();
                if let Some(call) = call {
                    call();
                }
            }
        };
        let colors = swatch_grid(title);
        // Any other color, from the color chooser: a rainbow until one is
        // picked, then that color, which this dialog's own CSS gives it.
        let custom_css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &WidgetExt::display(window),
            &custom_css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let desktop = if choices.iter().any(|(name, ..)| *name == profiles::DESKTOP_ACCENT) {
            let accent = profiles::hex(adw::StyleManager::default().accent_color_rgba());
            format!("button.profile-swatch.{} {{ background: {accent}; }}\n", profiles::DESKTOP_ACCENT)
        } else {
            String::new()
        };
        custom_css.load_from_string(&desktop);
        let custom_mark = gtk::Image::from_icon_name("color-select-symbolic");
        let custom = gtk::Button::builder()
            .child(&custom_mark)
            .tooltip_text(gettext("Another color"))
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["profile-swatch", "custom", key])
            .build();
        a11y::name(&custom, &gettext("Another color"));
        let show_custom = {
            let (custom, custom_mark, custom_css) = (custom.downgrade(), custom_mark.downgrade(), custom_css.clone());
            move |picked: Option<&str>| {
                let (Some(custom), Some(mark)) = (custom.upgrade(), custom_mark.upgrade()) else { return };
                mark.set_icon_name(Some(if picked.is_some() {
                    "object-select-symbolic"
                } else {
                    "color-select-symbolic"
                }));
                if let Some(picked) = picked {
                    custom.add_css_class("chosen");
                    custom_css.load_from_string(&format!(
                        "{desktop}button.profile-swatch.custom.{key}.chosen {{ background: {picked}; }}"
                    ));
                } else {
                    custom.remove_css_class("chosen");
                }
            }
        };
        if color.starts_with('#') && profiles::color(color).is_some() {
            show_custom(Some(color));
        }
        let swatches: Rc<RefCell<Vec<gtk::ToggleButton>>> = Rc::default();
        let mut group: Option<gtk::ToggleButton> = None;
        let choices =
            profiles::COLORS.iter().map(|(name, label, _)| (*name, *label, None)).chain(choices.iter().copied());
        for (name, label, mark) in choices {
            let check = "object-select-symbolic";
            let image = gtk::Image::from_icon_name(if name != color { mark.unwrap_or(check) } else { check });
            let button = gtk::ToggleButton::builder()
                .child(&image)
                .tooltip_text(label.get())
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .css_classes(["profile-swatch", if name.is_empty() { "none" } else { name }])
                .active(name == color)
                .build();
            if mark.is_some() {
                button.add_css_class("marked");
            }
            a11y::name(&button, &label.get());
            match &group {
                Some(first) => button.set_group(Some(first)),
                None => group = Some(button.clone()),
            }
            let (chosen, show_custom, tell) = (chosen_color.clone(), show_custom.clone(), tell.clone());
            button.connect_toggled(move |button| {
                if let Some(mark) = mark {
                    image.set_icon_name(Some(if button.is_active() { check } else { mark }));
                }
                if button.is_active() {
                    *chosen.borrow_mut() = name.to_string();
                    show_custom(None);
                    tell();
                }
            });
            a11y::put_in(&colors, &button, -1);
            swatches.borrow_mut().push(button);
        }
        a11y::put_in(&colors, &custom, profiles::COLORS.len() as i32);
        let (chosen, window, title) = (chosen_color.clone(), window.clone(), title.to_string());
        custom.connect_clicked(move |_| {
            let initial = profiles::color(&chosen.borrow()).unwrap_or(gtk::gdk::RGBA::BLUE);
            let (chosen, swatches, show_custom, tell) =
                (chosen.clone(), swatches.clone(), show_custom.clone(), tell.clone());
            gtk::ColorDialog::builder().title(&title).with_alpha(false).build().choose_rgba(
                Some(&window),
                Some(&initial),
                None::<&gio::Cancellable>,
                move |result| {
                    let Ok(rgba) = result else { return };
                    let picked = profiles::hex(rgba);
                    for swatch in swatches.borrow().iter() {
                        swatch.set_active(false);
                    }
                    show_custom(Some(&picked));
                    *chosen.borrow_mut() = picked;
                    tell();
                },
            );
        });
        ColorGrid { grid: colors, chosen: chosen_color, picked: on_pick, css: custom_css }
    }
}

impl LookPicker {
    fn new(
        app: &Rc<App>,
        color: &str,
        icon: &str,
        icons: &[(&'static str, Text)],
        none: (Text, Option<&'static str>),
        title: &str,
        pictures: Option<Rc<dyn Fn() -> PathBuf>>,
    ) -> LookPicker {
        let ColorGrid { grid: colors, chosen: chosen_color, picked, css: custom_css } =
            ColorGrid::new(app.window.upcast_ref(), "color", color, &[("", none.0, none.1)], title);

        let chosen_icon = Rc::new(RefCell::new(icon.to_string()));
        let icon_grid = swatch_grid(&gettext("Icon"));
        // A picture from a file instead, in a row of its own under the
        // icons: the picture and its file's name once one is picked. Narrow
        // enough for the profile dialog.
        let picture_mark = gtk::Image::builder().pixel_size(24).build();
        let picture_row = adw::ActionRow::builder().title(gettext("Picture from a file")).use_markup(false).build();
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text(gettext("No picture: the first icon above again"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let choose = gtk::Button::builder()
            .icon_name("document-open-symbolic")
            .tooltip_text(gettext("Choose a picture"))
            .valign(gtk::Align::Center)
            .build();
        picture_row.add_prefix(&picture_mark);
        picture_row.add_suffix(&clear);
        picture_row.add_suffix(&choose);
        picture_row.set_activatable_widget(Some(&choose));
        let show_picture = {
            let (row, mark, clear) = (picture_row.downgrade(), picture_mark.downgrade(), clear.downgrade());
            move |picked: Option<&str>| {
                let (Some(row), Some(mark), Some(clear)) = (row.upgrade(), mark.upgrade(), clear.upgrade()) else {
                    return;
                };
                let shown = picked.and_then(|path| Some((path, profiles::icon(path)?)));
                clear.set_visible(shown.is_some());
                if shown.is_some() {
                    mark.remove_css_class("dim-label");
                } else {
                    mark.add_css_class("dim-label");
                }
                match shown {
                    Some((path, icon)) => {
                        let path = std::path::Path::new(path);
                        mark.set_from_gicon(&icon);
                        row.set_subtitle(&path.file_name().unwrap_or_default().to_string_lossy());
                        row.set_tooltip_text(Some(&finder::tilde(path, false)));
                    }
                    None => {
                        mark.set_icon_name(Some("image-x-generic-symbolic"));
                        row.set_subtitle(&gettext("Instead of an icon above, such as a logo"));
                        row.set_tooltip_text(None);
                    }
                }
            }
        };
        show_picture(std::path::Path::new(icon).is_absolute().then_some(icon));
        let theme = gtk::IconTheme::for_display(&WidgetExt::display(&app.window));
        let toggles: Rc<RefCell<Vec<gtk::ToggleButton>>> = Rc::default();
        let mut group: Option<gtk::ToggleButton> = None;
        for &(name, label) in icons.iter().filter(|(name, _)| theme.has_icon(name)) {
            let button = gtk::ToggleButton::builder()
                .icon_name(name)
                .tooltip_text(label.get())
                .css_classes(["flat"])
                .active(name == icon)
                .build();
            a11y::name(&button, &label.get());
            match &group {
                Some(first) => button.set_group(Some(first)),
                None => group = Some(button.clone()),
            }
            let (chosen, show_picture) = (chosen_icon.clone(), show_picture.clone());
            button.connect_toggled(move |button| {
                if button.is_active() {
                    *chosen.borrow_mut() = name.to_string();
                    show_picture(None);
                }
            });
            a11y::put_in(&icon_grid, &button, -1);
            toggles.borrow_mut().push(button);
        }
        let first = toggles.borrow().first().cloned();
        clear.connect_clicked(move |_| {
            if let Some(first) = &first {
                first.set_active(true);
            }
        });
        let picture = pictures.map(|start| {
            let (chosen, window) = (chosen_icon.clone(), app.window.clone());
            choose.connect_clicked(move |_| {
                let images = gtk::FileFilter::new();
                images.set_name(Some(&gettext("Images")));
                images.add_mime_type("image/*");
                let filters = gio::ListStore::new::<gtk::FileFilter>();
                filters.append(&images);
                let chooser = gtk::FileDialog::builder()
                    .title(gettext("Icon Picture"))
                    .filters(&filters)
                    .initial_folder(&gio::File::for_path(start()))
                    .modal(true)
                    .build();
                let (chosen, toggles, show_picture) = (chosen.clone(), toggles.clone(), show_picture.clone());
                chooser.open(Some(&window), None::<&gio::Cancellable>, move |result| {
                    let Some(path) = result.ok().and_then(|f| f.path()) else { return };
                    let path = path.to_string_lossy().into_owned();
                    for toggle in toggles.borrow().iter() {
                        toggle.set_active(false);
                    }
                    show_picture(Some(&path));
                    *chosen.borrow_mut() = path;
                });
            });
            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .margin_top(12)
                .css_classes(["boxed-list"])
                .build();
            list.append(&picture_row);
            list
        });
        LookPicker {
            colors,
            icons: icon_grid,
            picture,
            color: chosen_color,
            picked,
            icon: chosen_icon,
            css: custom_css,
        }
    }
}

pub fn new_profile(app: &Rc<App>) {
    profile_dialog(app, None);
}

/// The shown profile's name, color and icon.
pub fn edit_profile(app: &Rc<App>) {
    profile_dialog(app, Some(app.profile_id()));
}

/// A new profile's name, color, accent and icon, or with `editing` an
/// existing one's. A new one starts on a color no other profile has, and
/// an accent of the same.
fn profile_dialog(app: &Rc<App>, editing: Option<String>) {
    let status = app.status.borrow().clone();
    let (name, color, accent, icon) = match &editing {
        Some(id) => {
            let settings = app.profile(id).settings.borrow().clone();
            (status.profile_name(id).to_string(), settings.color, settings.accent, settings.icon)
        }
        None => {
            let used: Vec<String> = status.profiles.iter().map(|p| settings::Settings::load(&p.id).color).collect();
            let free = profiles::COLORS.iter().map(|(name, _, _)| *name).find(|c| !used.iter().any(|u| u == c));
            (String::new(), free.unwrap_or_default().to_string(), String::new(), String::new())
        }
    };
    let icon = if icon.is_empty() { profiles::DEFAULT_ICON.to_string() } else { icon };

    // Enter chooses the default response, the action.
    let entry = adw::EntryRow::builder().title(gettext("Name")).text(&name).activates_default(true).build();
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    list.append(&entry);
    // A new profile's preferences start as the defaults, or as another's.
    let sources: Vec<String> = status.profiles.iter().map(|p| p.id.clone()).collect();
    let copy_from = editing.is_none().then(|| {
        let labels = std::iter::once(pgettext("which preferences", "Defaults"))
            .chain(status.profiles.iter().map(|p| p.name.clone()));
        let row = adw::ComboRow::builder()
            .title(gettext("Preferences"))
            // Translators: What preferences a new profile starts with.
            .subtitle(gettext("The defaults, or a copy of another profile's"))
            .model(&labels.collect::<gtk::StringList>())
            .build();
        longer::whole_choices(&row);
        list.append(&row);
        row
    });
    let heading =
        |text: &str| gtk::Label::builder().label(text).xalign(0.0).margin_top(6).css_classes(["heading"]).build();
    let look = LookPicker::new(
        app,
        &color,
        &icon,
        profiles::ICONS,
        (gettext_noop("None: the desktop's own colors"), Some("computer-symbolic")),
        &gettext("Profile Color"),
        Some(Rc::new(glib::home_dir)),
    );
    let LookPicker { colors, icons, picture, color: chosen_color, picked, icon: chosen_icon, css: custom_css } = look;
    let accents = ColorGrid::new(
        app.window.upcast_ref(),
        "accent",
        &accent,
        &[
            (
                "",
                gettext_noop("The profile's color, or the desktop's accent without one"),
                Some("insert-link-symbolic"),
            ),
            (profiles::DESKTOP_ACCENT, gettext_noop("The desktop's accent"), Some("computer-symbolic")),
        ],
        &gettext("Accent Color"),
    );
    let ColorGrid { grid: accents, chosen: chosen_accent, picked: accent_picked, css: accent_css } = accents;
    // The window shows what's picked, and its terminals too, until the
    // dialog closes: the profile edited, or a new one's in the profile
    // shown.
    let previewed = editing.clone().unwrap_or_else(|| app.profile_id());
    let preview: Rc<dyn Fn()> = {
        let (app, id) = (Rc::downgrade(app), previewed.clone());
        let (color, accent) = (chosen_color.clone(), chosen_accent.clone());
        Rc::new(move || {
            let look = (color.borrow().clone(), accent.borrow().clone());
            if let Some(app) = app.upgrade() {
                app.preview_profile_look(&id, Some(look));
            }
        })
    };
    *picked.borrow_mut() = Some(preview.clone());
    *accent_picked.borrow_mut() = Some(preview.clone());
    preview();

    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    body.append(&list);
    body.append(&heading(&gettext("Color")));
    body.append(&colors);
    body.append(&heading(&gettext("Accent")));
    body.append(&accents);
    body.append(&heading(&gettext("Icon")));
    body.append(&icons);
    if let Some(picture) = &picture {
        picture.set_margin_top(6);
        body.append(picture);
    }

    let (heading, text, action) = match &editing {
        // Translators: {name} is a profile, a program, or a pane type.
        Some(_) => (said!("Edit {name}", name), Said::default(), said!("Save")),
        None => (
            said!("New profile"),
            said!(
                // Translators: Host is the name of the entry for this
                // computer, which stays as it is. A workplace is a job or an
                // employer. "It's shown" is said of the profile.
                "A profile has its own workspaces, Host view, and preferences, such as one for each workplace. Its \
                 color tints the window while it's shown."
            ),
            said!("Create"),
        ),
    };
    let dialog = asking::alert(heading, text, &[("cancel", said!("Cancel")), ("ok", action)]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    dialog.set_extra_child(Some(&body));
    dialog.set_response_enabled("ok", !name.trim().is_empty());
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |entry| dialog.set_response_enabled("ok", !entry.text().trim().is_empty())
    ));
    let shown = Rc::downgrade(app);
    dialog.connect_closed(move |dialog| {
        for css in [&custom_css, &accent_css] {
            gtk::style_context_remove_provider_for_display(&WidgetExt::display(dialog), css);
        }
        if let Some(app) = shown.upgrade() {
            app.preview_profile_look(&previewed, None);
        }
    });
    app.show_form(&dialog);
    entry.grab_focus();

    let app = app.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "ok" {
            return;
        }
        let new_name = entry.text().trim().to_string();
        let (color, accent, icon) =
            (chosen_color.borrow().clone(), chosen_accent.borrow().clone(), chosen_icon.borrow().clone());
        // Only a chosen icon is kept, so the default can change.
        let icon = if icon == profiles::DEFAULT_ICON { String::new() } else { icon };
        let look = move |settings: &mut settings::Settings| {
            settings.color = color;
            settings.accent = accent;
            settings.icon = icon;
            settings.save()
        };
        match &editing {
            Some(id) => {
                if new_name != name {
                    app.request(Request::RenameProfile { id: id.clone(), name: new_name });
                }
                let result = look(&mut app.profile(id).settings.borrow_mut());
                if let Err(e) = result {
                    app.toast(&e);
                }
                // Its windows and terminals in what's saved, whether the
                // dialog's closing ended the preview before this or not.
                app.preview_profile_look(id, None);
            }
            None => {
                let app = app.clone();
                let source = copy_from
                    .as_ref()
                    .and_then(|row| (row.selected() as usize).checked_sub(1))
                    .and_then(|i| sources.get(i).cloned());
                glib::spawn_future_local(async move {
                    match daemon::call(Request::CreateProfile { name: new_name }).await {
                        Ok(Reply::Profile { id }) => {
                            // Before the window loads its settings.
                            let mut settings = match &source {
                                Some(from) => app.profile(from).settings.borrow().copied_to(&id),
                                None => settings::Settings { profile: id.clone(), ..settings::Settings::default() },
                            };
                            if let Err(e) = look(&mut settings) {
                                app.toast(&e);
                            }
                            app.show_profile_when_created(id);
                        }
                        Ok(_) => {}
                        Err(e) => app.toast(&e),
                    }
                });
            }
        }
    });
}

/// Deletes the shown profile, once its workspaces have gone elsewhere.
pub fn delete_profile(app: &Rc<App>) {
    let id = app.profile_id();
    if id == DEFAULT_PROFILE {
        return;
    }
    let status = app.status.borrow().clone();
    let name = status.profile_name(&id).to_string();
    let left: Vec<&str> = status.workspaces.iter().filter(|p| p.profile == id).map(|p| p.name.as_str()).collect();
    if !left.is_empty() {
        app.toast(&gettext!("{name} still has workspaces: {workspaces}. Move them to another profile from their menus, or delete them, first.", name, workspaces = i18n::list(&left)));
        return;
    }
    let data = paths::profile_data_dir(&id);
    let data = data.strip_prefix(glib::home_dir()).map_or(data.display().to_string(), |d| format!("~/{}", d.display()));
    let dialog = asking::alert(
        said!("Delete {name}?", name),
        said!(
            // Translators: Host is the name of the entry for this computer,
            // which stays as it is. Its is the profile's.
            "Its preferences are deleted, and its Host view closes, which ends what runs there. Its browser data \
             stays in {directory}, where a profile given the same name later finds it again.",
            directory = data
        ),
        &[("cancel", said!("Cancel")), ("delete", said!("Delete"))],
    );
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    let (parent, app) = (app.window_in_use(), app.clone());
    let about = format!("deleting profile {id}");
    let agreed = closing::still_open(&closing::in_host_of(&id));
    let asks = dialog.downgrade();
    asking::choose(&dialog, &parent, &about, "delete", Vec::new(), move |response| {
        if response == "delete" {
            let host = id.clone();
            closing::after(
                move || closing::in_host_of(&host),
                agreed,
                move || {
                    app.request(Request::RemoveProfile { id, close: true });
                },
            );
        } else if let Some(dialog) = asks.upgrade() {
            closing::refused(&dialog, &agreed);
        }
    });
}

/// Whether the profile's panes are kept when Insulr closes.
fn keep_panes_row(profile: &Profile, edit: impl Fn(&dyn Fn(&mut settings::Settings)) + 'static) -> adw::SwitchRow {
    switch_row(
        &gettext("Keep panes when Insulr closes"),
        &gettext("Terminals keep running after Insulr closes and reopen where they were. Applies to new terminals"),
        profile.settings.borrow().keep_panes,
        edit,
        |s, on| s.keep_panes = on,
    )
}

/// The row that picks the profile's style: the desktop's, light or dark.
fn style_row(app: &Rc<App>, profile: &Rc<Profile>) -> adw::ActionRow {
    let theme = adw::ToggleGroup::builder().valign(gtk::Align::Center).build();
    for t in Theme::ALL {
        theme.add(adw::Toggle::builder().name(t.name()).label(t.label()).build());
    }
    theme.set_active_name(Some(profile.settings.borrow().theme.name()));
    let (app, profile) = (Rc::downgrade(app), profile.clone());
    theme.connect_active_name_notify(move |group| {
        if let Some(app) = app.upgrade() {
            app.set_theme(&profile, Theme::from_name(&group.active_name().unwrap_or_default()));
        }
    });
    let style = adw::ActionRow::builder().title(pgettext("a setting", "Style")).build();
    style.add_suffix(&unsqueezed(theme));
    style
}

/// The row that picks whether the profile animates, which says what System
/// has now.
pub fn animations_row(app: &Weak<App>, profile: &Profile, edit: Rc<Edit>) -> adw::ActionRow {
    let (app, id) = (app.clone(), profile.id.clone());
    let row = choice_row(
        &gettext("Animations"),
        "",
        &[(Animations::System, &gettext("Follows the desktop's setting"))],
        profile.settings.borrow().animations,
        move |chosen: Animations| {
            edit(&|s| s.animations = chosen);
            // They're the whole app's, as the interface font is.
            if app.upgrade().is_some_and(|app| app.profile_id() == id) {
                chosen.apply();
            }
        },
    );
    let display = row.display();
    let weak = row.downgrade();
    let say = move |on: bool| {
        let Some(row) = weak.upgrade() else { return };
        row.set_subtitle(&if on {
            gettext("System has them on now, as the desktop does. Application panes always follow the desktop")
        } else {
            gettext("System has them off now, as the desktop does. Application panes always follow the desktop")
        });
    };
    say(settings::desktop_animates(&display));
    let changed = settings::connect_desktop_animates(&display, say);
    let changed = Cell::new(Some(changed));
    row.connect_destroy(move |_| {
        if let Some(handler) = changed.take() {
            display.disconnect(handler);
        }
    });
    row
}

/// The row that picks the profile's terminal, and its toggles: those not
/// installed can't be picked, and Other is there only `with_other`, which
/// needs the command rows beside it.
fn terminal_row(profile: &Profile, with_other: bool) -> (adw::ActionRow, adw::ToggleGroup) {
    let choice = adw::ToggleGroup::builder().valign(gtk::Align::Center).build();
    for t in Terminal::ALL.into_iter().filter(|t| with_other || *t != Terminal::Custom) {
        let installed = matches!(t, Terminal::Builtin | Terminal::Custom) || app::terminal_program(t).is_some();
        let toggle = adw::Toggle::builder().name(t.name()).label(t.label()).enabled(installed);
        choice.add(if installed { toggle } else { toggle.tooltip(gettext("Not installed")) }.build());
    }
    choice.set_active_name(Some(profile.settings.borrow().terminal.name()));
    // What VTE can't draw is what most often sends someone to another.
    let note = match terminal::draws_sixel() {
        true => gettext(
            // Translators: SIXEL and kitty graphics are ways programs show
            // images.
            "The built-in terminal shows SIXEL images from programs, but not kitty graphics, as Ghostty and \
             Kitty do",
        ),
        false => gettext("The built-in terminal shows no images from programs, as Ghostty and Kitty do"),
    };
    let row = adw::ActionRow::builder().title(gettext("Terminal")).subtitle(note).build();
    row.add_suffix(&unsqueezed(choice.clone()));
    (row, choice)
}

/// The row that picks the profile's browser, and its toggles, as
/// `terminal_row` has them.
fn browser_row(profile: &Profile, with_other: bool) -> (adw::ActionRow, adw::ToggleGroup) {
    let choice = adw::ToggleGroup::builder().valign(gtk::Align::Center).build();
    for b in Browser::ALL.into_iter().filter(|b| with_other || *b != Browser::Custom) {
        let installed = matches!(b, Browser::Builtin | Browser::Custom) || app::program(b).is_some();
        let toggle = adw::Toggle::builder().name(b.name()).label(b.label()).enabled(installed);
        choice.add(if installed { toggle } else { toggle.tooltip(gettext("Not installed")) }.build());
    }
    choice.set_active_name(Some(profile.settings.borrow().browser.name()));
    let row = adw::ActionRow::builder().title(gettext("Browser")).build();
    row.add_suffix(&unsqueezed(choice.clone()));
    (row, choice)
}

/// A toggle group at its natural width, so a row's subtitle wraps instead of
/// the toggles' labels being cut short.
fn unsqueezed(group: adw::ToggleGroup) -> adw::ToggleGroup {
    let (_, natural, _, _) = group.measure(gtk::Orientation::Horizontal, -1);
    group.set_width_request(natural);
    group
}

/// A row choosing which profile or data directory programs use, saved with
/// `set`. `own` is the tooltip of the programs' default one.
fn profile_choice(
    title: &str,
    subtitle: &str,
    own: &str,
    current: AppProfile,
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + 'static,
    set: fn(&mut settings::Settings, AppProfile),
) -> adw::ActionRow {
    let choice = adw::ToggleGroup::builder().valign(gtk::Align::Center).build();
    for (p, tip) in [
        (AppProfile::Default, own),
        (AppProfile::Profile, &gettext("One for this Insulr profile, shared by its workspaces")),
        (AppProfile::Workspace, &gettext("One for each workspace, shared by its panes")),
    ] {
        choice.add(adw::Toggle::builder().name(p.name()).label(p.label()).tooltip(tip).build());
    }
    choice.set_active_name(Some(current.name()));
    choice.connect_active_name_notify(move |group| {
        let mode = AppProfile::from_name(&group.active_name().unwrap_or_default());
        edit(&|s| set(s, mode));
    });
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).build();
    row.add_suffix(&unsqueezed(choice));
    row
}

/// A row for an Other choice's command, or what goes with it, saved with
/// `set` as it's typed. A `command` says when its program isn't found.
fn command_row(
    title: &str,
    text: &str,
    command: bool,
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + 'static,
    set: fn(&mut settings::Settings, String),
) -> adw::EntryRow {
    let row = adw::EntryRow::builder().title(title).text(text).build();
    let missing = gtk::Label::builder().label(gettext("Not found")).css_classes(["caption", "dim-label"]).build();
    row.add_suffix(&missing);
    let show = move |text: &str| {
        missing.set_visible(command && !text.trim().is_empty() && app::installed_words(text).is_none());
    };
    show(text);
    row.connect_changed(move |row| {
        let text = row.text().trim().to_string();
        show(&text);
        edit(&|s| set(s, text.clone()));
    });
    row
}

/// What a pane title fills in, and what each is.
const TITLE_VARIABLES: [(&str, Text); 9] = [
    ("${title}", gettext_noop("Title the program sets")),
    ("${directory}", gettext_noop("Working directory")),
    ("${directory_name}", gettext_noop("Last part of the working directory")),
    ("${branch}", gettext_noop("Git branch of the working directory")),
    // Translators: What ${host} stands for in a title.
    ("${host}", gettext_noop("Host name")),
    ("${program}", gettext_noop("Running program")),
    ("${workspace}", gettext_noop("Workspace name")),
    ("${agent_state}", gettext_noop("Agent's state")),
    ("${agent_said}", gettext_noop("Agent's message")),
];

/// A button whose menu lists what a pane title fills in; choosing one puts
/// it in `entry` at the cursor.
fn title_variables(entry: &adw::EntryRow) -> gtk::MenuButton {
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    body.append(&list);
    body.append(
        &gtk::Label::builder()
            // Translators: ${title} stays as it is.
            .label(gettext("An empty title uses ${title}."))
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let popover = gtk::Popover::builder().child(&body).build();
    for (variable, what) in TITLE_VARIABLES {
        let row = adw::ActionRow::builder().title(variable).subtitle(what.get()).activatable(true).build();
        row.connect_activated(glib::clone!(
            #[weak]
            entry,
            #[weak]
            popover,
            move |_| {
                let mut at = entry.position();
                entry.insert_text(variable, &mut at);
                popover.popdown();
                entry.grab_focus_without_selecting();
                entry.set_position(at);
            }
        ));
        list.append(&row);
    }
    gtk::MenuButton::builder()
        .child(&adw::ButtonContent::builder().icon_name("insert-text-symbolic").label(gettext("Variables")).build())
        .tooltip_text(gettext("Insert a variable, such as the program running or its directory"))
        .valign(gtk::Align::Center)
        .popover(&popover)
        .css_classes(["flat"])
        .build()
}

/// A preferences row with a font button and a reset button. `field` picks
/// the setting; an empty value means the default.
fn font_row(
    app: &Rc<App>,
    profile: &Rc<Profile>,
    title: &str,
    default_note: &str,
    field: fn(&mut settings::Settings) -> &mut String,
    monospace: bool,
) -> adw::ActionRow {
    let current = field(&mut profile.settings.borrow_mut()).clone();
    let default = move |app: &App| match monospace {
        true => settings::default_terminal_font(),
        false => desktop_font(app),
    };
    let shown = if current.is_empty() { default(app) } else { current.clone() };
    let font_dialog = gtk::FontDialog::builder().modal(true).build();
    if monospace {
        // The dialog lists faces as well as families, and filters both.
        let filter = gtk::CustomFilter::new(|item| {
            if let Some(face) = item.downcast_ref::<gtk::pango::FontFace>() {
                face.family().is_monospace()
            } else {
                item.downcast_ref::<gtk::pango::FontFamily>().is_some_and(|f| f.is_monospace())
            }
        });
        font_dialog.set_filter(Some(&filter));
    }
    let button = gtk::FontDialogButton::builder().dialog(&font_dialog).valign(gtk::Align::Center).build();
    if !shown.is_empty() {
        show_font(&button, &shown);
    }
    let reset = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(gettext("Back to the default"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .sensitive(!current.is_empty())
        .build();
    let row = adw::ActionRow::builder().title(title).subtitle(default_note).activatable_widget(&button).build();
    row.add_suffix(&button);
    row.add_suffix(&reset);
    let apply = {
        let (app, profile) = (Rc::downgrade(app), profile.clone());
        move |value: String| {
            let Some(app) = app.upgrade() else { return };
            let result = {
                let mut settings = profile.settings.borrow_mut();
                *field(&mut settings) = value;
                settings.save()
            };
            // The interface font is the whole app's. Setting it tells every
            // widget at once, so the settings are only read meanwhile.
            if profile.id == app.profile_id() {
                profile.settings.borrow().apply_interface_font();
            }
            profile.terminals.apply_all();
            if let Err(e) = result {
                app.toast(&e);
            }
        }
    };
    let syncing = Rc::new(std::cell::Cell::new(false));
    let on_pick = apply.clone();
    let reset_weak = reset.downgrade();
    let picking = syncing.clone();
    button.connect_font_desc_notify(move |button| {
        if picking.get() {
            return;
        }
        if let Some(desc) = button.font_desc() {
            on_pick(desc.to_string());
            if let Some(reset) = reset_weak.upgrade() {
                reset.set_sensitive(true);
            }
        }
    });
    let (button_weak, app_weak) = (button.downgrade(), Rc::downgrade(app));
    reset.connect_clicked(move |reset| {
        apply(String::new());
        reset.set_sensitive(false);
        let font = app_weak.upgrade().map(|app| default(&app)).filter(|font| !font.is_empty());
        if let (Some(button), Some(font)) = (button_weak.upgrade(), font) {
            syncing.set(true);
            show_font(&button, &font);
            syncing.set(false);
        }
    });
    row
}

/// Shows `font` on `button`. The button knows families by the first of
/// their names, and says None for any other. So for one of its other names,
/// an alias or a font that isn't installed it's shown the family that text
/// in `font` is drawn with.
fn show_font(button: &gtk::FontDialogButton, font: &str) {
    let mut desc = gtk::pango::FontDescription::from_string(font);
    let context = button.pango_context();
    let listed =
        desc.family().is_some_and(|name| context.list_families().iter().any(|f| f.name().eq_ignore_ascii_case(&name)));
    if !listed && let Some(drawn) = context.load_font(&desc).and_then(|font| font.describe().family()) {
        desc.set_family(&drawn);
    }
    button.set_font_desc(&desc);
}

/// The desktop's interface font, which GTK has while the window's profile
/// doesn't change it, or nothing while it does.
fn desktop_font(app: &App) -> String {
    let changed = !app.profile(&app.profile_id()).settings.borrow().interface_font.is_empty();
    let font = gtk::Settings::default().and_then(|settings| settings.gtk_font_name()).filter(|_| !changed);
    font.map(String::from).unwrap_or_default()
}

/// Saves an edit to a profile's settings (see `preferences`).
type Edit = dyn Fn(&dyn Fn(&mut settings::Settings));

/// The most lines of scrollback Preferences offer.
const MAX_SCROLLBACK: u32 = 1_000_000;

/// What a scheme's preview shows, in 32 columns and 5 rows: a prompt, `ls`,
/// a build's result, and the palette, normal then bright. The cursor is
/// hidden.
const PREVIEW: &str = "\x1b[?25l\x1b[32muser@host\x1b[0m:\x1b[34m~/src\x1b[0m \x1b[35m(main)\x1b[0m$ ls\r\n\
    \x1b[1;34mdocs\x1b[0m  \x1b[32mbuild.sh\x1b[0m  \x1b[36mlatest\x1b[0m  notes.md\r\n\
    \x1b[31m1 error\x1b[0m, \x1b[33m2 warnings\x1b[0m \x1b[90m(0.4s)\x1b[0m\r\n\
    \x1b[40m    \x1b[41m    \x1b[42m    \x1b[43m    \x1b[44m    \x1b[45m    \x1b[46m    \x1b[47m    \x1b[0m\r\n\
    \x1b[100m    \x1b[101m    \x1b[102m    \x1b[103m    \x1b[104m    \x1b[105m    \x1b[106m    \x1b[107m    \x1b[0m";

/// Asks for room for a preview's 32 columns and 5 rows.
fn fit_preview(term: &vte::Terminal) {
    term.set_size(32, 5);
    term.set_size_request(-1, -1);
    let (_, width, _, _) = term.measure(gtk::Orientation::Horizontal, -1);
    let (_, height, _, _) = term.measure(gtk::Orientation::Vertical, -1);
    term.set_size_request(width, height);
}

/// Two small terminals showing a scheme's colors in the dark and light
/// styles, side by side where there's room for both.
pub(crate) struct Preview {
    dark: glib::WeakRef<vte::Terminal>,
    light: glib::WeakRef<vte::Terminal>,
}

impl Preview {
    /// A preview in the terminals' font, and the row that holds it.
    pub(crate) fn new(font: &str) -> (Preview, adw::PreferencesRow) {
        let body = adw::WrapBox::builder()
            .child_spacing(18)
            .line_spacing(12)
            .align(0.5)
            .halign(gtk::Align::Center)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let mut terms = Vec::new();
        for caption in [gettext("Dark style"), gettext("Light style")] {
            let term = vte::Terminal::new();
            term.set_font(Some(&gtk::pango::FontDescription::from_string(font)));
            term.set_font_scale(0.8);
            // Its grid follows the size it's given, which would otherwise
            // shrink to a row. The rows that leave wait in the scrollback.
            fit_preview(&term);
            term.connect_char_size_changed(|term, _, _| fit_preview(term));
            term.set_scrollback_lines(16);
            term.set_input_enabled(false);
            term.set_can_target(false);
            term.set_focusable(false);
            term.feed(PREVIEW.as_bytes());
            let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
            column.append(&term);
            column.append(&gtk::Label::builder().label(caption).css_classes(["caption", "dim-label"]).build());
            body.append(&column);
            terms.push(term);
        }
        let row = adw::PreferencesRow::builder()
            .title(pgettext("a heading", "Preview"))
            .activatable(false)
            .focusable(false)
            .child(&body)
            .build();
        (Preview { dark: terms[0].downgrade(), light: terms[1].downgrade() }, row)
    }

    /// Shows `dark` and `light`; false once the preview has gone.
    pub(crate) fn show(&self, dark: &schemes::Variant, light: &schemes::Variant) -> bool {
        let (Some(dark_term), Some(light_term)) = (self.dark.upgrade(), self.light.upgrade()) else { return false };
        terminal::paint(&dark_term, dark);
        terminal::paint(&light_term, light);
        true
    }
}

/// Preferences' rows for a profile's terminal color scheme: which it is,
/// with buttons to copy it and to edit the profile's own, and a preview.
struct Schemes {
    profile: Rc<Profile>,
    edit: Rc<Edit>,
    dialog: Prefs,
    row: glib::WeakRef<adw::ComboRow>,
    edit_button: glib::WeakRef<gtk::Button>,
    /// The page's preview, and the editor's while it's open.
    previews: RefCell<Vec<Preview>>,
    /// The ids of the schemes listed, in their order.
    ids: RefCell<Vec<String>>,
    /// Set while the list is filled, which chooses nothing.
    filling: Cell<bool>,
}

impl Schemes {
    /// The row choosing the scheme, and the preview's.
    fn rows(profile: &Rc<Profile>, edit: Rc<Edit>, dialog: &Prefs) -> (adw::ComboRow, adw::PreferencesRow) {
        let row = adw::ComboRow::builder()
            .title(gettext("Color scheme"))
            // Translators: Style is the name of another setting. Said of the
            // color schemes.
            .subtitle(gettext("Light and dark variants follow Style"))
            .build();
        longer::whole_choices(&row);
        let button = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build()
        };
        let edit_button = button("document-edit-symbolic", &gettext("Edit this scheme"));
        let copy_button = button("edit-copy-symbolic", &gettext("Copy to a new scheme"));
        row.add_suffix(&edit_button);
        row.add_suffix(&copy_button);
        let (preview, preview_row) = Preview::new(&profile.settings.borrow().terminal_font());
        let schemes = Rc::new(Schemes {
            profile: profile.clone(),
            edit,
            dialog: dialog.clone(),
            row: row.downgrade(),
            edit_button: edit_button.downgrade(),
            previews: RefCell::new(vec![preview]),
            ids: RefCell::default(),
            filling: Cell::new(false),
        });
        schemes.fill();
        row.connect_selected_notify(glib::clone!(
            #[strong]
            schemes,
            move |row| {
                if schemes.filling.get() {
                    return;
                }
                let id = schemes.ids.borrow().get(row.selected() as usize).cloned();
                if let Some(id) = id {
                    schemes.choose(&id);
                }
            }
        ));
        edit_button.connect_clicked(glib::clone!(
            #[strong]
            schemes,
            move |_| schemes.open_editor(&schemes.current())
        ));
        copy_button.connect_clicked(move |_| schemes.copy());
        (row, preview_row)
    }

    /// The id of the scheme the profile's terminals have, as `choices` lists
    /// it.
    fn current(&self) -> String {
        let settings = self.profile.settings.borrow();
        schemes::resolve(&settings.terminal_scheme, &settings.custom_schemes)
    }

    /// Lists the schemes again, with the profile's chosen.
    fn fill(&self) {
        let Some(row) = self.row.upgrade() else { return };
        let choices = schemes::choices(&self.profile.settings.borrow().custom_schemes);
        let current = self.current();
        let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
        self.filling.set(true);
        row.set_model(Some(&gtk::StringList::new(&labels)));
        row.set_selected(choices.iter().position(|(id, _)| *id == current).unwrap_or(0) as u32);
        self.filling.set(false);
        *self.ids.borrow_mut() = choices.into_iter().map(|(id, _)| id).collect();
        self.show();
    }

    /// The previews and the edit button follow the scheme chosen.
    fn show(&self) {
        let (dark, light, custom) = {
            let settings = self.profile.settings.borrow();
            let id = schemes::resolve(&settings.terminal_scheme, &settings.custom_schemes);
            (
                schemes::variant(&id, &settings.custom_schemes, true),
                schemes::variant(&id, &settings.custom_schemes, false),
                settings.custom_schemes.iter().any(|c| c.id == id),
            )
        };
        if let Some(button) = self.edit_button.upgrade() {
            button.set_visible(custom);
        }
        self.previews.borrow_mut().retain(|preview| preview.show(&dark, &light));
    }

    /// Gives the profile's terminals the scheme `id`.
    fn choose(&self, id: &str) {
        (self.edit)(&|s| s.terminal_scheme = id.to_string());
        self.profile.terminals.apply_all();
        self.show();
    }

    /// Changes the profile's own scheme `id` with `f`.
    fn change(&self, id: &str, f: impl Fn(&mut schemes::Custom)) {
        (self.edit)(&|s| {
            if let Some(custom) = s.custom_schemes.iter_mut().find(|c| c.id == id) {
                f(custom);
            }
        });
        self.profile.terminals.apply_all();
        self.show();
    }

    /// Makes a scheme of the profile's own from the one chosen, chooses it
    /// and opens it to edit.
    fn copy(self: &Rc<Self>) {
        let copy = {
            let settings = self.profile.settings.borrow();
            schemes::copy(&settings.terminal_scheme, &settings.custom_schemes)
        };
        let id = copy.id.clone();
        (self.edit)(&|s| {
            s.custom_schemes.push(copy.clone());
            s.terminal_scheme = id.clone();
        });
        self.profile.terminals.apply_all();
        self.fill();
        self.open_editor(&id);
    }

    /// Asks before deleting the profile's own scheme `id`; terminals that
    /// had it go back to the default.
    fn delete(self: &Rc<Self>, id: &str) {
        let Some(dialog) = self.dialog.parent() else { return };
        let name = self.profile.settings.borrow().custom_schemes.iter().find(|c| c.id == id).map(|c| c.name.clone());
        let alert = adw::AlertDialog::new(
            Some(&gettext!("Delete {name}?", name = name.unwrap_or_default())),
            Some(&gettext("This profile's terminals go back to the default scheme.")),
        );
        alert.add_responses(&[("cancel", &gettext("Cancel")), ("delete", &gettext("Delete"))]);
        alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        alert.set_close_response("cancel");
        let (schemes, id) = (self.clone(), id.to_string());
        choose(&alert, Some(&dialog), move |response| {
            if response != "delete" {
                return;
            }
            (schemes.edit)(&|s| {
                s.custom_schemes.retain(|c| c.id != id);
                if s.terminal_scheme == id {
                    s.terminal_scheme = String::new();
                }
            });
            schemes.profile.terminals.apply_all();
            schemes.fill();
            schemes.dialog.pop_subpage();
        });
    }

    /// Opens the profile's own scheme `id` to change, on a page of its own:
    /// its name, and its colors in each style, which apply as they change.
    fn open_editor(self: &Rc<Self>, id: &str) {
        let (custom, font) = {
            let settings = self.profile.settings.borrow();
            (settings.custom_schemes.iter().find(|c| c.id == id).cloned(), settings.terminal_font())
        };
        let Some(custom) = custom else { return };
        let page = adw::NavigationPage::builder().title(&custom.name).build();
        let (preview, preview_row) = Preview::new(&font);
        preview.show(&custom.colors(true), &custom.colors(false));
        self.previews.borrow_mut().push(preview);

        let name = adw::EntryRow::builder().title(gettext("Name")).text(&custom.name).show_apply_button(true).build();
        name.connect_apply(glib::clone!(
            #[strong(rename_to = schemes)]
            self,
            #[weak]
            page,
            #[to_owned]
            id,
            move |row| {
                let text = row.text().trim().to_string();
                if text.is_empty() {
                    return;
                }
                schemes.change(&id, |c| c.name = text.clone());
                page.set_title(&text);
                schemes.fill();
            }
        ));
        let top = adw::PreferencesGroup::new();
        top.add(&preview_row);
        top.add(&name);
        let content = adw::PreferencesPage::new();
        content.add(&top);

        for (dark, style) in [(true, gettext("Dark style")), (false, gettext("Light style"))] {
            let colors = custom.colors(dark);
            let button = |slot: schemes::Slot, title: &str| {
                let button = gtk::ColorDialogButton::builder()
                    .dialog(&gtk::ColorDialog::builder().title(title).with_alpha(false).build())
                    .rgba(&gtk::gdk::RGBA::parse(colors.get(slot)).unwrap_or(gtk::gdk::RGBA::BLACK))
                    .tooltip_text(title)
                    .valign(gtk::Align::Center)
                    .build();
                button.connect_rgba_notify(glib::clone!(
                    #[strong(rename_to = schemes)]
                    self,
                    #[to_owned]
                    id,
                    move |button| {
                        let color = schemes::hex(&button.rgba());
                        schemes.change(&id, |c| c.set(dark, slot, color.clone()));
                    }
                ));
                button
            };
            let group = adw::PreferencesGroup::builder().title(style).build();
            for (title, slot) in [
                (pgettext("a color", "Text"), schemes::Slot::Foreground),
                (pgettext("a heading", "Background"), schemes::Slot::Background),
            ] {
                let button = button(slot, &title);
                let row = adw::ActionRow::builder().title(title).activatable_widget(&button).build();
                row.add_suffix(&button);
                group.add(&row);
            }
            for (title, first) in [(gettext("Colors"), 0), (gettext("Bright colors"), 8)] {
                let swatches = gtk::Box::builder().spacing(4).valign(gtk::Align::Center).build();
                for i in first..first + 8 {
                    swatches.append(&button(schemes::Slot::Palette(i), &schemes::PALETTE_NAMES[i].get()));
                }
                let row = adw::ActionRow::builder().title(title).build();
                row.add_suffix(&swatches);
                group.add(&row);
            }
            content.add(&group);
        }

        let delete =
            adw::ButtonRow::builder().title(gettext("Delete Scheme")).css_classes(["destructive-action"]).build();
        delete.connect_activated(glib::clone!(
            #[strong(rename_to = schemes)]
            self,
            #[to_owned]
            id,
            move |_| schemes.delete(&id)
        ));
        let end = adw::PreferencesGroup::new();
        end.add(&delete);
        content.add(&end);
        let view = adw::ToolbarView::builder().content(&content).build();
        view.add_top_bar(&adw::HeaderBar::new());
        page.set_child(Some(&view));
        self.dialog.push_subpage(&page);
    }
}

/// Preferences' list of the programs application panes' launchers have
/// buttons for.
struct Launchers {
    profile: Rc<Profile>,
    edit: Rc<Edit>,
    dialog: Prefs,
    group: glib::WeakRef<adw::PreferencesGroup>,
    reset: glib::WeakRef<gtk::Button>,
    /// A row for each program listed.
    rows: RefCell<Vec<glib::WeakRef<adw::ActionRow>>>,
}

impl Launchers {
    fn group(profile: &Rc<Profile>, edit: Rc<Edit>, dialog: &Prefs) -> adw::PreferencesGroup {
        let button = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build()
        };
        let reset = button("edit-undo-symbolic", &gettext("Back to the default programs"));
        let add = button("list-add-symbolic", &gettext("Add a program"));
        let buttons = gtk::Box::builder().spacing(6).build();
        buttons.append(&reset);
        buttons.append(&add);
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Application launcher"))
            .description(gettext("Programs pinned at the top of an application pane's launcher."))
            .header_suffix(&buttons)
            .build();
        let launchers = Rc::new(Launchers {
            profile: profile.clone(),
            edit,
            dialog: dialog.clone(),
            group: group.downgrade(),
            reset: reset.downgrade(),
            rows: RefCell::default(),
        });
        launchers.fill();
        add.connect_clicked(glib::clone!(
            #[strong]
            launchers,
            move |_| launchers.ask(None)
        ));
        reset.connect_clicked(move |_| launchers.save(None));
        group
    }

    /// Lists the programs again.
    fn fill(self: &Rc<Self>) {
        let Some(group) = self.group.upgrade() else { return };
        for row in self.rows.take().into_iter().filter_map(|row| row.upgrade()) {
            group.remove(&row);
        }
        let (launchers, saved) = {
            let settings = self.profile.settings.borrow();
            (app::launchers(&settings), settings.launchers.is_some())
        };
        if let Some(reset) = self.reset.upgrade() {
            reset.set_visible(saved);
        }
        let mut rows = Vec::new();
        if launchers.is_empty() {
            let row = adw::ActionRow::builder().title(gettext("No programs")).build();
            group.add(&row);
            rows.push(row.downgrade());
        }
        let last = launchers.len().saturating_sub(1);
        for (i, launcher) in launchers.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&launcher.label))
                .subtitle(glib::markup_escape_text(&launcher.command))
                .activatable(true)
                .build();
            if app::installed_words(&launcher.command).is_none() {
                row.add_suffix(
                    &gtk::Label::builder()
                        .label(gettext("Not installed"))
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
            }
            let button = |icon: &str, tip: &str, enabled: bool| {
                gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .sensitive(enabled)
                    .build()
            };
            let up = button("go-up-symbolic", &gettext("Move up"), i > 0);
            let down = button("go-down-symbolic", &gettext("Move down"), i < last);
            let remove = button("user-trash-symbolic", &gettext("Remove"), true);
            // Each acts on the list as the row showed it: a second click
            // before the rows are made again finds another there, or none.
            let (launchers, shown) = (self.clone(), launcher.clone());
            up.connect_clicked(move |_| {
                launchers.update(|l| {
                    if i > 0 && l.get(i) == Some(&shown) {
                        l.swap(i - 1, i);
                    }
                })
            });
            let (launchers, shown) = (self.clone(), launcher.clone());
            down.connect_clicked(move |_| {
                launchers.update(|l| {
                    if i + 1 < l.len() && l.get(i) == Some(&shown) {
                        l.swap(i, i + 1);
                    }
                })
            });
            let (launchers, shown) = (self.clone(), launcher.clone());
            remove.connect_clicked(move |_| {
                launchers.update(|l| {
                    if l.get(i) == Some(&shown) {
                        l.remove(i);
                    }
                })
            });
            let launchers = self.clone();
            row.connect_activated(move |_| launchers.ask(Some(i)));
            for button in [&up, &down, &remove] {
                row.add_suffix(button);
            }
            group.add(&row);
            rows.push(row.downgrade());
        }
        *self.rows.borrow_mut() = rows;
    }

    /// Changes the list with `f` and saves it, starting from the defaults
    /// when there's none yet.
    fn update(self: &Rc<Self>, f: impl FnOnce(&mut Vec<Launcher>)) {
        let mut list = app::launchers(&self.profile.settings.borrow());
        f(&mut list);
        self.save(Some(list));
    }

    /// Saves `list`, or `None` for the defaults, and shows it here and on
    /// the launchers open.
    fn save(self: &Rc<Self>, list: Option<Vec<Launcher>>) {
        (self.edit)(&|s| s.launchers = list.clone());
        app::refresh_launchers();
        // Not while a button of the row it replaces is still being clicked.
        let launchers = self.clone();
        glib::idle_add_local_once(move || launchers.fill());
    }

    /// Asks for a program's name and command line: the `index`th's to
    /// change, or a new one's.
    fn ask(self: &Rc<Self>, index: Option<usize>) {
        let Some(parent) = self.dialog.parent() else { return };
        let current = index.and_then(|i| app::launchers(&self.profile.settings.borrow()).get(i).cloned());
        let name = adw::EntryRow::builder().title(gettext("Name")).activates_default(true).build();
        let line = adw::EntryRow::builder().title(gettext("Command line")).activates_default(true).build();
        if let Some(current) = &current {
            name.set_text(&current.label);
            line.set_text(&current.command);
        }
        let fields =
            gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        fields.append(&name);
        fields.append(&line);
        let (heading, action) = match &current {
            Some(current) => (gettext!("Edit {name}", name = current.label), gettext("Save")),
            None => (gettext("New program"), gettext("Add")),
        };
        let dialog = adw::AlertDialog::new(
            Some(&heading),
            Some(&gettext("The command line runs as if typed in the launcher. An empty name uses the program's.")),
        );
        dialog.set_extra_child(Some(&fields));
        dialog.add_responses(&[("cancel", &gettext("Cancel")), ("ok", &action)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        dialog.set_response_enabled("ok", !line.text().trim().is_empty());
        line.connect_changed(glib::clone!(
            #[weak]
            dialog,
            move |line| dialog.set_response_enabled("ok", !line.text().trim().is_empty())
        ));
        let (launchers, entered) = (self.clone(), (name.clone(), line.clone()));
        dialog.connect_response(None, move |_, response| {
            let (name, line) = &entered;
            let command = line.text().trim().to_string();
            if response != "ok" || command.is_empty() {
                return;
            }
            let label = match name.text().trim() {
                "" => app::launcher_label(&command),
                label => label.to_string(),
            };
            let launcher = Launcher { label, command };
            launchers.update(|list| match index {
                Some(i) if i < list.len() => list[i] = launcher,
                _ => list.push(launcher),
            });
        });
        dialog.present(Some(&parent));
        // Editing, it's the command line that wants changing more often.
        (if current.is_some() { &line } else { &name }).grab_focus();
    }
}

/// Preferences' list of the profile's own pane types, each with its key,
/// to add to, change, order and remove.
struct PaneTypes {
    app: std::rc::Weak<App>,
    profile: Rc<Profile>,
    edit: Rc<Edit>,
    dialog: Prefs,
    group: glib::WeakRef<adw::PreferencesGroup>,
    rows: RefCell<Vec<glib::WeakRef<adw::ActionRow>>>,
}

impl PaneTypes {
    fn group(app: &Rc<App>, profile: &Rc<Profile>, edit: Rc<Edit>, dialog: &Prefs) -> adw::PreferencesGroup {
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(gettext("Add a pane type"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Pane types"))
            .description(gettext(
                "Panes that run a command, offered with the built-in kinds in menus and the palette. Their key \
                 picks one in keyboard splits and new tabs.",
            ))
            .header_suffix(&add)
            .build();
        let types = Rc::new(PaneTypes {
            app: Rc::downgrade(app),
            profile: profile.clone(),
            edit,
            dialog: dialog.clone(),
            group: group.downgrade(),
            rows: RefCell::default(),
        });
        types.fill();
        add.connect_clicked(move |_| types.ask(None));
        group
    }

    fn list(&self) -> Vec<PaneType> {
        self.profile.settings.borrow().pane_types.clone()
    }

    /// Lists them again.
    fn fill(self: &Rc<Self>) {
        let Some(group) = self.group.upgrade() else { return };
        for row in self.rows.take().into_iter().filter_map(|row| row.upgrade()) {
            group.remove(&row);
        }
        let list = self.list();
        let mut rows = Vec::new();
        if list.is_empty() {
            let row = adw::ActionRow::builder().title(gettext("No pane types")).build();
            group.add(&row);
            rows.push(row.downgrade());
        }
        let last = list.len().saturating_sub(1);
        for (i, typed) in list.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&typed.name))
                .subtitle(glib::markup_escape_text(&typed.command))
                .activatable(true)
                .build();
            if !typed.terminal {
                row.add_suffix(
                    &gtk::Label::builder()
                        .label(gettext("Application pane"))
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
            }
            if let Some(key) = typed.key() {
                let keycap = shortcuts::Keycaps::new(&key.to_string());
                keycap.set_valign(gtk::Align::Center);
                // A key a kind or an earlier type has picks that instead.
                let earlier = list[..i].iter().find(|t| t.key() == Some(key)).map(|t| t.name.clone());
                let kind = panes::Kind::ALL.into_iter().find(|k| k.key() == key).map(|k| k.called(Called::The));
                if let Some(other) = kind.or(earlier) {
                    keycap.add_css_class("dim-label");
                    keycap.set_tooltip_text(Some(&gettext!(
                        // Translators: {key} is a letter or digit, and {pane}
                        // such as "the terminal", or a pane type's name. If it
                        // would need another form here, use a colon: "{key}:
                        // {pane}".
                        "{key} picks {pane}",
                        key = key.to_ascii_uppercase(),
                        pane = other,
                    )));
                }
                row.add_suffix(&keycap);
            }
            let button = |icon: &str, tip: &str, enabled: bool| {
                gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .sensitive(enabled)
                    .build()
            };
            let up = button("go-up-symbolic", &gettext("Move up"), i > 0);
            let down = button("go-down-symbolic", &gettext("Move down"), i < last);
            let remove = button("user-trash-symbolic", &gettext("Remove"), true);
            // As for the launchers.
            let (types, shown) = (self.clone(), typed.clone());
            up.connect_clicked(move |_| {
                types.update(|l| {
                    if i > 0 && l.get(i) == Some(&shown) {
                        l.swap(i - 1, i);
                    }
                })
            });
            let (types, shown) = (self.clone(), typed.clone());
            down.connect_clicked(move |_| {
                types.update(|l| {
                    if i + 1 < l.len() && l.get(i) == Some(&shown) {
                        l.swap(i, i + 1);
                    }
                })
            });
            let (types, shown) = (self.clone(), typed.clone());
            remove.connect_clicked(move |_| {
                types.update(|l| {
                    if l.get(i) == Some(&shown) {
                        l.remove(i);
                    }
                })
            });
            let types = self.clone();
            row.connect_activated(move |_| types.ask(Some(i)));
            for button in [&up, &down, &remove] {
                row.add_suffix(button);
            }
            group.add(&row);
            rows.push(row.downgrade());
        }
        *self.rows.borrow_mut() = rows;
    }

    /// Changes the list with `f`, saves it, and puts it in the windows'
    /// menus.
    fn update(self: &Rc<Self>, f: impl FnOnce(&mut Vec<PaneType>)) {
        let mut list = self.list();
        f(&mut list);
        (self.edit)(&|s| s.pane_types = list.clone());
        if let Some(app) = self.app.upgrade() {
            app.pane_types_changed();
        }
        // Not while a button of the row it replaces is still being clicked.
        let types = self.clone();
        glib::idle_add_local_once(move || types.fill());
    }

    /// Why `key` can't pick the pane type at `index` (`None` for a new one),
    /// if it can't: it's a built-in kind's, or another type's.
    fn key_taken(&self, key: &str, index: Option<usize>) -> Option<String> {
        let typed = PaneType { key: key.into(), ..PaneType::default() };
        if key.trim().is_empty() {
            return None;
        }
        let Some(key) = typed.key() else { return Some(gettext("A key is one letter or digit.")) };
        // Translators: Why the letter or digit {key} can't be used: it picks
        // {pane}, such as "the terminal" or a pane type's name. If that would
        // need another form here, use a colon: "{key} is taken: {pane}".
        let picks = |pane: String| gettext!("{key} picks {pane}.", key = key.to_ascii_uppercase(), pane);
        if let Some(kind) = panes::Kind::ALL.into_iter().find(|k| k.key() == key) {
            return Some(picks(kind.called(Called::The)));
        }
        let list = self.list();
        let other = list.iter().enumerate().find(|(i, t)| Some(*i) != index && t.key() == Some(key));
        other.map(|(_, t)| picks(t.name.clone()))
    }

    /// Asks for a pane type's name, command, key and where it runs: the
    /// `index`th's to change, or a new one's.
    fn ask(self: &Rc<Self>, index: Option<usize>) {
        let Some(parent) = self.dialog.parent() else { return };
        let current = index.and_then(|i| self.list().get(i).cloned());
        let name = adw::EntryRow::builder().title(gettext("Name")).activates_default(true).build();
        let line = adw::EntryRow::builder().title(gettext("Command line")).activates_default(true).build();
        // Translators: G is a letter's key.
        let key = adw::EntryRow::builder().title(gettext("Key, such as G")).activates_default(true).build();
        let terminal = adw::SwitchRow::builder().title(gettext("Runs in a terminal")).active(true).build();
        let asks = adw::SwitchRow::builder()
            .title(gettext("Ask before closing"))
            .subtitle(gettext("While something runs in it"))
            .active(true)
            .build();
        if let Some(current) = &current {
            name.set_text(&current.name);
            line.set_text(&current.command);
            key.set_text(&current.key);
            terminal.set_active(current.terminal);
            asks.set_active(current.ask_before_closing);
        }
        // An application pane's program is asked to close its windows, and
        // asks for itself.
        terminal.bind_property("active", &asks, "visible").sync_create().build();
        let fields =
            gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        let rows: [&gtk::Widget; 5] =
            [name.upcast_ref(), line.upcast_ref(), key.upcast_ref(), terminal.upcast_ref(), asks.upcast_ref()];
        for row in rows {
            fields.append(row);
        }
        let (heading, action) = match &current {
            Some(current) => (gettext!("Edit {name}", name = current.name), gettext("Save")),
            None => (gettext("New pane type"), gettext("Add")),
        };
        const BODY: Text = gettext_noop(
            "The command runs in the pane's workspace, starting in the directory of the pane it's \
                            split from.",
        );
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&BODY.get()));
        dialog.set_extra_child(Some(&fields));
        dialog.add_responses(&[("cancel", &gettext("Cancel")), ("ok", &action)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        // Saved only with a name, a command and a key no other pane has.
        let check = {
            let (types, dialog) = (self.clone(), dialog.downgrade());
            let (name, line, key) = (name.downgrade(), line.downgrade(), key.downgrade());
            move || {
                let (Some(dialog), Some(name), Some(line), Some(key)) =
                    (dialog.upgrade(), name.upgrade(), line.upgrade(), key.upgrade())
                else {
                    return;
                };
                let taken = types.key_taken(&key.text(), index);
                let filled = !name.text().trim().is_empty() && !line.text().trim().is_empty();
                dialog.set_response_enabled("ok", filled && taken.is_none());
                dialog.set_body(&taken.unwrap_or_else(|| BODY.get()));
            }
        };
        check();
        for entry in [&name, &line, &key] {
            let check = check.clone();
            entry.connect_changed(move |_| check());
        }
        let (types, entered) =
            (self.clone(), (name.clone(), line.clone(), key.clone(), terminal.clone(), asks.clone()));
        dialog.connect_response(None, move |_, response| {
            let (name, line, key, terminal, asks) = &entered;
            if response != "ok" {
                return;
            }
            let typed = PaneType {
                name: name.text().trim().to_string(),
                key: key.text().trim().to_lowercase(),
                command: line.text().trim().to_string(),
                terminal: terminal.is_active(),
                ask_before_closing: asks.is_active(),
            };
            types.update(|list| match index {
                Some(i) if i < list.len() => list[i] = typed,
                _ => list.push(typed),
            });
        });
        dialog.present(Some(&parent));
        name.grab_focus();
    }
}

/// A row that turns a setting on or off, saving each change with `edit`.
fn switch_row(
    title: &str,
    subtitle: &str,
    active: bool,
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + 'static,
    set: fn(&mut settings::Settings, bool),
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).active(active).build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row.connect_active_notify(move |row| {
        let on = row.is_active();
        edit(&|s| set(s, on));
    });
    row
}

/// What the Shell integration row says, as vte.sh is `found` or not.
fn integration_note(found: Option<&Path>) -> String {
    match found {
        Some(path) => {
            gettext!(
                // Translators: bash, zsh, and fish are shells.
                "The built-in terminal's bash and zsh load {path}, fish Insulr's own. Applies to new terminals",
                path = path.display()
            )
        }
        // Translators: vte.sh is a file, and fish a shell.
        None => gettext("vte.sh wasn't found, so only fish has it"),
    }
}

/// A row for a percentage from `least` to 100, in steps of 5.
fn percent_row(title: &str, subtitle: &str, value: u32, least: u32) -> adw::SpinRow {
    adw::SpinRow::builder()
        .title(title)
        .subtitle(subtitle)
        .adjustment(&gtk::Adjustment::new(f64::from(value.clamp(least, 100)), f64::from(least), 100.0, 5.0, 10.0, 0.0))
        .build()
}

/// A row for a number of seconds, saving each change with `edit`.
fn seconds_row(
    title: &str,
    subtitle: &str,
    value: u32,
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + 'static,
    set: fn(&mut settings::Settings, u32),
) -> adw::SpinRow {
    count_row(title, subtitle, value, (1, 86_400), edit, set)
}

/// A row for a whole number from the first of `range` to its second,
/// saving each change with `edit`.
fn count_row(
    title: &str,
    subtitle: &str,
    value: u32,
    (least, most): (u32, u32),
    edit: impl Fn(&dyn Fn(&mut settings::Settings)) + 'static,
    set: fn(&mut settings::Settings, u32),
) -> adw::SpinRow {
    let (least, most) = (f64::from(least), f64::from(most));
    let row = adw::SpinRow::builder()
        .title(title)
        .subtitle(subtitle)
        .adjustment(&gtk::Adjustment::new(f64::from(value).clamp(least, most), least, most, 1.0, 10.0, 0.0))
        .build();
    row.connect_value_notify(move |row| {
        let value = row.value() as u32;
        edit(&|s| set(s, value));
    });
    row
}

/// Which list of patterns a group of Preferences lists.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PatternList {
    Links,
    Triggers,
}

/// A custom link or a trigger, as the list shows and edits it: its
/// pattern, its action (a trigger's), and its command or parameter.
#[derive(Clone)]
struct Pattern {
    pattern: String,
    action: TriggerAction,
    text: String,
}

/// The profile's custom links, or its triggers, in Preferences: each to
/// edit, with a button to add one.
struct Patterns {
    which: PatternList,
    profile: Rc<Profile>,
    edit: Rc<Edit>,
    dialog: Prefs,
    group: glib::WeakRef<adw::PreferencesGroup>,
    rows: RefCell<Vec<glib::WeakRef<adw::ActionRow>>>,
}

impl Patterns {
    fn group(which: PatternList, profile: &Rc<Profile>, edit: Rc<Edit>, dialog: &Prefs) -> adw::PreferencesGroup {
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(if which == PatternList::Links { gettext("Add a link") } else { gettext("Add a trigger") })
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (title, description) = match which {
            PatternList::Links => (
                gettext("Links"),
                gettext(
                    // Translators: $0, $1, and $9 stay as they are.
                    "Ctrl+click on text matching a regular expression opens a URL or runs a command. $0 is the match, \
                 $1 to $9 its groups.",
                ),
            ),
            PatternList::Triggers => (
                gettext("Triggers"),
                gettext(
                    // Translators: $0, $1, and $9 stay as they are.
                    "Act when a line of output matches a regular expression. $0 is the match, $1 to $9 its groups.",
                ),
            ),
        };
        let group = adw::PreferencesGroup::builder().title(title).description(description).header_suffix(&add).build();
        let patterns = Rc::new(Patterns {
            which,
            profile: profile.clone(),
            edit,
            dialog: dialog.clone(),
            group: group.downgrade(),
            rows: RefCell::default(),
        });
        patterns.fill();
        add.connect_clicked(move |_| patterns.ask(None));
        group
    }

    fn list(&self) -> Vec<Pattern> {
        let settings = self.profile.settings.borrow();
        match self.which {
            PatternList::Links => settings
                .custom_links
                .iter()
                .map(|l| Pattern {
                    pattern: l.pattern.clone(),
                    action: TriggerAction::default(),
                    text: l.command.clone(),
                })
                .collect(),
            PatternList::Triggers => settings
                .triggers
                .iter()
                .map(|t| Pattern { pattern: t.pattern.clone(), action: t.action, text: t.parameter.clone() })
                .collect(),
        }
    }

    /// Saves `list` and gives it to the terminals open.
    fn save(self: &Rc<Self>, list: Vec<Pattern>) {
        match self.which {
            PatternList::Links => {
                let links: Vec<CustomLink> =
                    list.iter().map(|p| CustomLink { pattern: p.pattern.clone(), command: p.text.clone() }).collect();
                (self.edit)(&|s| s.custom_links = links.clone());
            }
            PatternList::Triggers => {
                let found: Vec<Trigger> = list
                    .iter()
                    .map(|p| Trigger { pattern: p.pattern.clone(), action: p.action, parameter: p.text.clone() })
                    .collect();
                (self.edit)(&|s| s.triggers = found.clone());
            }
        }
        self.profile.terminals.apply_all();
        let patterns = self.clone();
        glib::idle_add_local_once(move || patterns.fill());
    }

    /// Lists them again.
    fn fill(self: &Rc<Self>) {
        let Some(group) = self.group.upgrade() else { return };
        for row in self.rows.take().into_iter().filter_map(|row| row.upgrade()) {
            group.remove(&row);
        }
        let list = self.list();
        let mut rows = Vec::new();
        if list.is_empty() {
            let none = if self.which == PatternList::Links { gettext("No links") } else { gettext("No triggers") };
            let row = adw::ActionRow::builder().title(none).build();
            group.add(&row);
            rows.push(row.downgrade());
        }
        for (i, item) in list.iter().enumerate() {
            let does = match self.which {
                PatternList::Links => item.text.clone(),
                PatternList::Triggers if item.text.is_empty() => item.action.label().to_string(),
                PatternList::Triggers => i18n::labeled(&item.action.label(), &item.text),
            };
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&item.pattern))
                .subtitle(glib::markup_escape_text(&does))
                .activatable(true)
                .build();
            if let Err(e) = triggers::compile(&item.pattern) {
                row.add_suffix(
                    &gtk::Label::builder()
                        .label(pgettext("a pattern", "Invalid"))
                        .tooltip_text(e)
                        .css_classes(["caption", "error"])
                        .build(),
                );
            }
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(gettext("Remove"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let patterns = self.clone();
            remove.connect_clicked(move |_| {
                let mut list = patterns.list();
                if i < list.len() {
                    list.remove(i);
                }
                patterns.save(list);
            });
            row.add_suffix(&remove);
            let patterns = self.clone();
            row.connect_activated(move |_| patterns.ask(Some(i)));
            group.add(&row);
            rows.push(row.downgrade());
        }
        *self.rows.borrow_mut() = rows;
    }

    /// Asks for a pattern and what it does: the `index`th's to change, or a
    /// new one's.
    fn ask(self: &Rc<Self>, index: Option<usize>) {
        let Some(parent) = self.dialog.parent() else { return };
        let current = index.and_then(|i| self.list().get(i).cloned());
        let links = self.which == PatternList::Links;
        let pattern = adw::EntryRow::builder()
            .title(gettext("Pattern"))
            // Translators: (?i) stays as it is: it is typed at the start of a
            // pattern.
            .tooltip_text(gettext("(?i) at the start ignores case"))
            .activates_default(true)
            .build();
        let text = adw::EntryRow::builder()
            .title(if links { gettext("URL or command line") } else { gettext("Parameter") })
            .activates_default(true)
            .build();
        let action = adw::ComboRow::builder()
            .title(pgettext("a setting", "Action"))
            .model(&gtk::StringList::from_iter(TriggerAction::labels()))
            .build();
        longer::whole_choices(&action);
        if let Some(current) = &current {
            pattern.set_text(&current.pattern);
            text.set_text(&current.text);
            let at = TriggerAction::ALL.iter().position(|a| *a == current.action).unwrap_or(0);
            action.set_selected(at as u32);
        }
        let fields =
            gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        fields.append(&pattern);
        if !links {
            fields.append(&action);
        }
        fields.append(&text);
        let problem = gtk::Label::builder().wrap(true).xalign(0.0).visible(false).css_classes(["error"]).build();
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        body.append(&fields);
        body.append(&problem);
        let (heading, ok) = match (&current, links) {
            (Some(_), true) => (gettext("Edit Link"), gettext("Save")),
            (Some(_), false) => (gettext("Edit Trigger"), gettext("Save")),
            (None, true) => (gettext("New Link"), gettext("Add")),
            (None, false) => (gettext("New Trigger"), gettext("Add")),
        };
        let explained = if links {
            gettext!(
                // Translators: sh is a command, and $0, $9, and "$1" are typed
                // as they are.
                "For example, {pattern} with {url}. Anything that isn't a URL runs with sh, which gets $0 to $9 as its \
                 own parameters: write \"$1\" to keep one a single word.",
                pattern = "JIRA-(\\d+)",
                url = "https://jira.example.com/browse/JIRA-$1"
            )
        } else {
            gettext(
                // Translators: Listening on :(\d+), $1, $0, $9, and \n stay as
                // they are.
                "For example, Listening on :(\\d+) can notify with Up on port $1. The parameter is the notification's \
             text, the pane's name, the text to type (\\n is Enter), or the command, which sh runs with $0 to $9 \
             as its own parameters.",
            )
        };
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&explained));
        dialog.set_extra_child(Some(&body));
        dialog.set_prefer_wide_layout(true);
        dialog.add_responses(&[("cancel", &gettext("Cancel")), ("ok", &ok)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        // Says what's wrong with the pattern, and whether there's enough.
        let check = glib::clone!(
            #[weak]
            dialog,
            #[weak]
            pattern,
            #[weak]
            text,
            #[weak]
            problem,
            #[weak]
            action,
            move || {
                let typed = pattern.text().trim().to_string();
                let wrong = (!typed.is_empty()).then(|| triggers::compile(&typed).err()).flatten();
                problem.set_visible(wrong.is_some());
                problem.set_label(&wrong.map(|e| gettext!("Invalid pattern: {error}", error = e)).unwrap_or_default());
                // What only some actions do without a parameter.
                let chosen = TriggerAction::ALL.get(action.selected() as usize).copied().unwrap_or_default();
                let needs_text = links || matches!(chosen, TriggerAction::Send | TriggerAction::Run);
                let ready =
                    !typed.is_empty() && !problem.is_visible() && (!needs_text || !text.text().trim().is_empty());
                dialog.set_response_enabled("ok", ready);
            }
        );
        check();
        let recheck = check.clone();
        pattern.connect_changed(move |_| recheck());
        let recheck = check.clone();
        text.connect_changed(move |_| recheck());
        action.connect_selected_notify(move |_| check());
        let patterns = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response != "ok" {
                return;
            }
            let item = Pattern {
                pattern: pattern.text().trim().to_string(),
                action: TriggerAction::ALL.get(action.selected() as usize).copied().unwrap_or_default(),
                text: text.text().trim().to_string(),
            };
            let mut list = patterns.list();
            match index {
                Some(i) if i < list.len() => list[i] = item,
                _ => list.push(item),
            }
            patterns.save(list);
        });
        dialog.present(Some(&parent));
    }
}

/// The popover that asks for a tab's name, while it's open.
pub struct TabAsked {
    popover: glib::WeakRef<gtk::Popover>,
    /// Names the tab what was typed, if anything was, and closes it.
    stop: Rc<dyn Fn()>,
}

/// A popover on the tab with its name as it was typed, `${title}` while
/// it's named after its active pane: Enter renames, Escape leaves it. `at`
/// is in `parent`'s coordinates. Only one tab's is asked for at a time: this
/// takes over from another's, which is named what was typed there.
pub fn rename_tab(app: &Rc<App>, page: &adw::TabPage, parent: &gtk::Widget, at: &gtk::gdk::Rectangle) {
    let before = app.tab_asked.take();
    if let Some(before) = before {
        (before.stop)();
    }
    let entry = gtk::Entry::builder()
        .text(app.tab_name(page).unwrap_or_else(|| PANE_TITLE.into()))
        .placeholder_text(PANE_TITLE)
        .width_chars(28)
        .build();
    a11y::name(&entry, &gettext("Tab name"));
    let about = gettext(
        // Translators: The names after a $ stay as they are.
        "${title} is its active pane's title. In a terminal, ${directory}, ${directory_name}, ${branch}, \
         ${host}, ${program}, ${agent_state}, and ${agent_said} are filled in too.",
    );
    a11y::describe(&entry, &about);
    let hint = gtk::Label::builder()
        .label(unbroken(&about))
        .wrap(true)
        .max_width_chars(32)
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    body.append(&gtk::Label::builder().label(gettext("Tab name")).xalign(0.0).css_classes(["heading"]).build());
    body.append(&entry);
    body.append(&hint);
    let popover = gtk::Popover::builder().child(&body).pointing_to(at).position(gtk::PositionType::Bottom).build();
    popover.set_parent(parent);
    let Some(window) = parent.root().and_downcast::<gtk::Window>() else { return };
    // What had the focus, such as a new browser's address bar, to give it
    // back to.
    let before = gtk::prelude::GtkWindowExt::focus(&window).map(|f| f.downgrade());
    let (window, shown) = (window.downgrade(), page.downgrade());
    // The tab's panes end as it closes, however it does, so nothing here
    // keeps it, and this goes with it.
    let gone = page.child().connect_destroy(glib::clone!(
        #[weak]
        popover,
        move |_| popover.popdown()
    ));
    let gone = RefCell::new(Some(gone));
    let of = Rc::downgrade(app);
    popover.connect_closed(move |popover| {
        if let Some(app) = of.upgrade() {
            app.tab_asked.borrow_mut().take_if(|asked| asked.popover.upgrade().as_ref() == Some(popover));
        }
        if let (Some(page), Some(gone)) = (shown.upgrade(), gone.take()) {
            page.child().disconnect(gone);
        }
        let (popover, window, shown, before) = (popover.clone(), window.clone(), shown.clone(), before.clone());
        let of = of.clone();
        glib::idle_add_local_once(move || {
            popover.unparent();
            // Another asks now, and has the focus.
            if of.upgrade().is_some_and(|app| app.tab_asked.borrow().is_some()) {
                return;
            }
            // Back where the focus was in the tab, else to its active pane,
            // unless the focus went to a pane meanwhile, as when another tab
            // was clicked.
            let (Some(window), Some(page)) = (window.upgrade(), shown.upgrade()) else { return };
            let in_pane = gtk::prelude::GtkWindowExt::focus(&window).is_some_and(|f| panes::leaf_of(&f).is_some());
            let child = page.child();
            let tree = panes::pane_tree(&child);
            if !tree.is_mapped() || in_pane {
                return;
            }
            let back = before.and_then(|w| w.upgrade()).filter(|w| w.is_drawable() && w.is_ancestor(&tree));
            if back.is_some_and(|w| w.grab_focus()) {
                return;
            }
            let leaves = panes::leaves(&child);
            if let Some(leaf) = leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()) {
                panes::focus(leaf);
            }
        });
    });
    // The keys for a new tab make one, as they do outside the prompt, and
    // what was typed names this tab, as Enter would.
    let typed = entry.text();
    let stop: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[weak]
        app,
        #[weak]
        page,
        #[weak]
        popover,
        #[weak]
        entry,
        move || {
            if entry.text() != typed {
                app.rename_tab(&page, &entry.text());
            }
            popover.popdown();
        }
    ));
    app.tab_asked.replace(Some(TabAsked { popover: popover.downgrade(), stop: stop.clone() }));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        app,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |keys, key, _, _| {
            let Some(event) = keys.current_event() else { return glib::Propagation::Proceed };
            if !app.new_tab_key(&event, key) {
                return glib::Propagation::Proceed;
            }
            stop();
            glib::Propagation::Stop
        }
    ));
    popover.add_controller(keys);
    entry.connect_activate(glib::clone!(
        #[weak]
        app,
        #[weak]
        page,
        #[weak]
        popover,
        move |entry| {
            app.rename_tab(&page, &entry.text());
            popover.popdown();
        }
    ));
    popover.popup();
    entry.grab_focus();
    entry.select_region(0, -1);
}

/// `text` with nowhere to wrap inside a `${…}`, which would otherwise wrap
/// after its `$`.
fn unbroken(text: &str) -> String {
    text.replace("${", "$\u{2060}{")
}

/// Asks for a name for the pane at `leaf`, under its header's title. An
/// empty one goes back to the title its program gives it. A header that's
/// hidden shows over the pane meanwhile, once it's in place to point at.
pub fn rename_pane(app: &Rc<App>, leaf: &gtk::Widget) {
    if panes::peek_header(leaf) {
        let (app, leaf) = (Rc::downgrade(app), leaf.downgrade());
        glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
            if let (Some(app), Some(leaf)) = (app.upgrade(), leaf.upgrade()) {
                ask_pane_name(&app, &leaf);
            }
        });
        return;
    }
    ask_pane_name(app, leaf);
}

fn ask_pane_name(app: &Rc<App>, leaf: &gtk::Widget) {
    let Some(title) = panes::title_mark(leaf) else { return };
    let entry = gtk::Entry::builder()
        .text(panes::name(leaf).unwrap_or_default())
        .placeholder_text(panes::title(leaf).shown)
        .width_chars(28)
        .build();
    a11y::name(&entry, &gettext("Pane name"));
    let about = gettext(
        // Translators: The names after a $ stay as they are.
        "Empty goes back to its own title. ${title}, and in a terminal ${directory}, ${directory_name}, \
         ${branch}, ${host}, ${program}, ${agent_state}, and ${agent_said}, are filled in.",
    );
    a11y::describe(&entry, &about);
    let hint = gtk::Label::builder()
        .label(unbroken(&about))
        .wrap(true)
        .max_width_chars(32)
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    body.append(&gtk::Label::builder().label(gettext("Pane name")).xalign(0.0).css_classes(["heading"]).build());
    body.append(&entry);
    body.append(&hint);
    // On the pane, as a screen reader finds nothing on a label.
    let Some(at) = title.compute_bounds(leaf) else { return };
    let (width, height) = (at.width().max(1.0), at.height().max(1.0));
    let at = gtk::gdk::Rectangle::new(at.x() as i32, at.y() as i32, width as i32, height as i32);
    let popover = gtk::Popover::builder().child(&body).pointing_to(&at).position(gtk::PositionType::Bottom).build();
    popover.set_parent(leaf);
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    // What runs in the pane ends as that goes, and this goes with it.
    let gone = popover.downgrade();
    leaf.connect_destroy(move |_| {
        if let Some(popover) = gone.upgrade().filter(|popover| popover.parent().is_some()) {
            popover.unparent();
        }
    });
    entry.connect_activate(glib::clone!(
        #[weak]
        app,
        #[weak]
        leaf,
        #[weak]
        popover,
        move |entry| {
            panes::set_name(&leaf, Some(&entry.text()), &app.pane_host());
            popover.popdown();
            panes::focus(&leaf);
        }
    ));
    popover.popup();
    entry.grab_focus();
    entry.select_region(0, -1);
}

/// The folder's own name, as far as a workspace name can be it: ".My
/// Shop_API" -> "My Shop_API".
fn suggest_name(path: &std::path::Path) -> String {
    let base = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String = base.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim_start_matches(['-', '@', '.']).chars().take(64).collect();
    name.trim().to_string()
}

pub fn delete_workspace(app: &Rc<App>, name: &str) {
    let body = said!(
        "Deleting everything also removes its browser profile and stored secret values. Your files and home directory \
         are never touched."
    );
    let answers = [("cancel", said!("Cancel")), ("remove", said!("Remove")), ("purge", said!("Delete Everything"))];
    let dialog = asking::alert(said!("Delete {name}?", name = Workspace::short(name)), body.clone(), &answers);
    let closes = move |dialog: &adw::AlertDialog| {
        asking::say(dialog, said!("What's open in it closes, and what runs there ends.").then(body));
    };
    let open: Vec<String> = control::in_workspace(name).into_iter().map(|pane| pane.what).collect();
    if open.is_empty() {
        // insulrd may have a terminal there that no window here shows.
        let (dialog, name) = (dialog.downgrade(), name.to_string());
        glib::spawn_future_local(async move {
            let Ok(Reply::Terminals { terminals }) = daemon::call(Request::Terminals).await else { return };
            let theirs = |info: &Info| info.workspace.as_deref() == Some(name.as_str()) && info.ended.is_none();
            if let Some(dialog) = dialog.upgrade().filter(|_| terminals.iter().any(theirs)) {
                closes(&dialog);
            }
        });
    } else {
        closes(&dialog);
    }
    dialog.set_response_appearance("purge", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    let (parent, app) = (app.window_in_use(), app.clone());
    let name = name.to_string();
    let about = format!("deleting workspace {name}");
    let agreed = closing::still_open(&closing::in_workspace(&name));
    let asks = dialog.downgrade();
    asking::choose(&dialog, &parent, &about, "remove", open, move |response| {
        let purge = match response.as_str() {
            "remove" => false,
            "purge" => true,
            _ => {
                if let Some(dialog) = asks.upgrade() {
                    closing::refused(&dialog, &agreed);
                }
                return;
            }
        };
        let workspace = name.clone();
        closing::after(
            move || closing::in_workspace(&workspace),
            agreed,
            move || {
                // A workspace made later by its name isn't archived.
                if let Some(profile) = app.view_profile(&name) {
                    let settings = app.profile(&profile).settings.clone();
                    let mut settings = settings.borrow_mut();
                    if settings.archived_workspaces.contains(&name) {
                        settings.archived_workspaces.retain(|n| *n != name);
                        if let Err(e) = settings.save() {
                            app.toast(&e);
                        }
                    }
                }
                app.request(Request::Remove { name, purge, close: true });
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_integration_row_says_when_vte_sh_is_missing() {
        let found = integration_note(Some(Path::new("/etc/profile.d/vte-2.91.sh")));
        assert!(found.contains("bash and zsh load /etc/profile.d/vte-2.91.sh"), "{found}");
        assert_eq!(integration_note(None), "vte.sh wasn't found, so only fish has it");
    }

    #[test]
    fn a_list_has_a_comma_before_its_last_from_three() {
        let list = |items: &[&str]| and_list(&items.iter().map(|item| item.to_string()).collect::<Vec<_>>());
        assert_eq!(list(&[]), "");
        assert_eq!(list(&["a"]), "a");
        assert_eq!(list(&["a", "b"]), "a and b");
        assert_eq!(list(&["a", "b", "c"]), "a, b, and c");
        assert_eq!(list(&["a", "b", "c", "d"]), "a, b, c, and d");
    }

    #[test]
    fn shortcuts_are_found_by_name_or_keys() {
        let keys = ["Shift+Ctrl+Tab".to_string()];
        let text = "Previous pane Panes Shift+Ctrl+Tab";
        assert!(matches_search("", text, &keys));
        assert!(matches_search("prev PANE", text, &keys));
        assert!(matches_search("ctrl+shift+tab", text, &keys));
        assert!(matches_search("ctrl+tab", text, &keys));
        assert!(!matches_search("alt+tab", text, &keys));
        assert!(!matches_search("next", text, &keys));
        // By the start of a key's name, which another language has longer or
        // with a space in it.
        let keys = ["Umschalt+Strg+Tabulator", "Strg+Bild auf", "Shift+Ctrl+Tab"].map(String::from);
        let text = format!("Vorheriger Bereich {}", keys.join(" "));
        for typed in ["strg+tab", "strg+bild auf", "bild auf", "ctrl+tab", "tabulator+strg"] {
            assert!(matches_search(typed, &text, &keys), "{typed}");
        }
        assert!(!matches_search("strg+t", &text, &keys));
        assert!(!matches_search("alt+bild auf", &text, &keys));
        // A lone + is a word, not keys.
        assert!(matches_search("+", "Larger text Ctrl++", &[]));
    }
}
