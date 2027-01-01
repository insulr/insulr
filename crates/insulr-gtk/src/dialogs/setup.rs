//! The setup: a few steps the first time Insulr starts, through what
//! people most often change: the look, the keys for their keyboard, the
//! layout, the programs panes run and agents, and at the end the tour, for
//! those who want it. Each step starts from the preferences as they are,
//! and changes them as Preferences does, at once, so closing it at any step
//! keeps what was picked. A sidebar lists the steps, to go to any of them.
//! Set Up Insulr, in the main menu, shows it again.

use super::*;
use crate::i18n::{gettext, pgettext, said};
use crate::window::presets::KeyPreset;

/// Shows the setup over `app`'s window, for the profile it shows.
pub fn setup(app: &Rc<App>) {
    let profile = app.profile(&app.profile_id());
    let dialog =
        adw::Dialog::builder().content_width(860).content_height(700).width_request(360).height_request(300).build();
    asking::titled(&dialog, said!("Set Up Insulr"));
    let nav = adw::NavigationView::new();
    let toasts = longer::toasts();
    let prefs = Prefs { dialog: dialog.downgrade(), nav: nav.downgrade(), toasts: toasts.downgrade() };
    let edit: Rc<Edit> = {
        let (app, profile) = (Rc::downgrade(app), profile.clone());
        Rc::new(move |f: &dyn Fn(&mut settings::Settings)| {
            let result = {
                let mut settings = profile.settings.borrow_mut();
                f(&mut settings);
                settings.save()
            };
            if let (Err(e), Some(app)) = (result, app.upgrade()) {
                app.toast(&e);
            }
        })
    };
    // Whether the tour starts as the setup closes.
    let tour = Rc::new(Cell::new(false));
    let layouts = Layouts::new(app, &profile);
    let steps: [(String, &str, gtk::Widget); 6] = [
        (
            pgettext("a step of the setup", "Look"),
            "applications-graphics-symbolic",
            look(app, &profile, edit.clone(), &prefs).upcast(),
        ),
        (pgettext("a step of the setup", "Keys"), "input-keyboard-symbolic", keys(app, &layouts).upcast()),
        (pgettext("a step of the setup", "Layout"), "view-grid-symbolic", layout(&layouts).upcast()),
        (
            pgettext("a step of the setup", "Programs"),
            "utilities-terminal-symbolic",
            programs(&profile, edit.clone()).upcast(),
        ),
        (
            pgettext("a step of the setup", "Agents"),
            "chat-message-new-symbolic",
            agents(&profile, edit, &layouts).upcast(),
        ),
        (pgettext("a step of the setup", "Done"), "object-select-symbolic", done(&dialog, &tour).upcast()),
    ];
    let last = steps.len() - 1;

    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).vexpand(true).build();
    let list =
        gtk::ListBox::builder().css_classes(["navigation-sidebar"]).tab_behavior(gtk::ListTabBehavior::Item).build();
    for (i, (name, icon, page)) in steps.iter().enumerate() {
        stack.add_named(page, Some(&i.to_string()));
        let line = gtk::Box::builder().spacing(12).margin_top(4).margin_bottom(4).build();
        line.append(&gtk::Image::builder().icon_name(*icon).pixel_size(16).build());
        line.append(&gtk::Label::builder().label(name).xalign(0.0).build());
        let row = gtk::ListBoxRow::builder().child(&line).build();
        crate::a11y::name_row(&row);
        list.append(&row);
    }
    let sidebar = adw::ToolbarView::builder().content(&list).build();
    // On two lines where a language has no room for it on one.
    let heading = gtk::Label::builder()
        .label(gettext("Set Up Insulr"))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title"])
        .build();
    sidebar.add_top_bar(&adw::HeaderBar::builder().title_widget(&heading).build());

    let back = gtk::Button::builder().label(pgettext("an action", "Back")).build();
    let next = gtk::Button::builder().label(pgettext("an action", "Next")).css_classes(["suggested-action"]).build();
    let buttons =
        gtk::Box::builder().spacing(6).margin_start(12).margin_end(12).margin_top(6).margin_bottom(12).build();
    buttons.append(&back);
    buttons.append(&gtk::Box::builder().hexpand(true).build());
    buttons.append(&next);
    let content = adw::ToolbarView::builder().content(&stack).build();
    content.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
    content.add_bottom_bar(&buttons);

    let content_page = adw::NavigationPage::builder().title(&steps[0].0).child(&content).build();
    let split = adw::NavigationSplitView::builder()
        .sidebar(&adw::NavigationPage::builder().title(gettext("Set Up Insulr")).child(&sidebar).build())
        .content(&content_page)
        .min_sidebar_width(160.0)
        .max_sidebar_width(200.0)
        .show_content(true)
        .build();
    nav.add(&adw::NavigationPage::builder().title(gettext("Set Up Insulr")).child(&split).build());
    toasts.set_child(Some(&nav));
    dialog.set_child(Some(&toasts));
    // Narrow, the steps and the step show one at a time.
    if let Ok(condition) = adw::BreakpointCondition::parse("max-width: 560sp") {
        let narrow = adw::Breakpoint::new(condition);
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        dialog.add_breakpoint(narrow);
    }

    // The step picked in the list shows, with the buttons for it.
    let titles: Vec<String> = steps.iter().map(|(name, ..)| name.clone()).collect();
    let (shown_stack, shown_back, shown_next, shown_page) =
        (stack.downgrade(), back.downgrade(), next.downgrade(), content_page.downgrade());
    list.connect_row_selected(move |_, row| {
        let Some(at) = row.map(|row| row.index() as usize) else { return };
        let (Some(stack), Some(back), Some(next), Some(page)) =
            (shown_stack.upgrade(), shown_back.upgrade(), shown_next.upgrade(), shown_page.upgrade())
        else {
            return;
        };
        stack.set_visible_child_name(&at.to_string());
        page.set_title(&titles[at]);
        back.set_visible(at > 0);
        next.set_label(&if at == last { pgettext("an action", "Done") } else { pgettext("an action", "Next") });
    });
    let shown_split = split.downgrade();
    list.connect_row_activated(move |_, _| {
        if let Some(split) = shown_split.upgrade() {
            split.set_show_content(true);
        }
    });
    list.select_row(list.row_at_index(0).as_ref());
    let go = {
        let (list, dialog) = (list.downgrade(), dialog.downgrade());
        move |by: i32| {
            let Some(list) = list.upgrade() else { return };
            let at = list.selected_row().map_or(0, |row| row.index()) + by;
            match list.row_at_index(at) {
                Some(row) => list.select_row(Some(&row)),
                None if at > 0 => {
                    if let Some(dialog) = dialog.upgrade() {
                        dialog.close();
                    }
                }
                None => {}
            }
        }
    };
    let go_back = go.clone();
    back.connect_clicked(move |_| go_back(-1));
    next.connect_clicked(move |_| go(1));
    let closed = Rc::downgrade(app);
    dialog.connect_closed(move |_| {
        if let Some(app) = closed.upgrade() {
            app.setup_closed(tour.get());
        }
    });
    app.show_form(&dialog);
}

/// A step's page, under its question and what it's about.
fn step(question: &str, about: &str) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title(question).hexpand(true).vexpand(true).build();
    let heading = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    let label = |text: &str, class: &str| {
        gtk::Label::builder().label(text).wrap(true).xalign(0.0).max_width_chars(70).css_classes([class]).build()
    };
    heading.append(&label(question, "title-2"));
    heading.append(&label(about, "body"));
    let group = adw::PreferencesGroup::new();
    group.add(&heading);
    page.add(&group);
    page
}

fn look(app: &Rc<App>, profile: &Rc<Profile>, edit: Rc<Edit>, prefs: &Prefs) -> adw::PreferencesPage {
    let page = step(
        &gettext("How should it look?"),
        &gettext(
            "Insulr's style, whether it animates, and its terminals' colors and font. A profile's pages in Preferences \
         have the rest.",
        ),
    );
    let style = adw::PreferencesGroup::new();
    style.add(&style_row(app, profile));
    style.add(&animations_row(&Rc::downgrade(app), profile, edit.clone()));
    page.add(&style);
    let terminals = adw::PreferencesGroup::builder().title(gettext("Terminals")).build();
    let (scheme, preview) = Schemes::rows(profile, edit, prefs);
    terminals.add(&scheme);
    terminals.add(&preview);
    terminals.add(&font_row(
        app,
        profile,
        &gettext("Font"),
        &gettext("Defaults to the desktop's monospace font"),
        |s| &mut s.terminal_font,
        true,
    ));
    page.add(&terminals);
    page
}

/// A shortcut's keys as the keys step shows them: those held, or with a
/// prefix, the prefix and then the key after it.
struct ShownKeys {
    shortcut: &'static Shortcut,
    row: adw::ActionRow,
    held: shortcuts::Keycaps,
    prefix: shortcuts::Keycaps,
    after: gtk::Box,
    sequence: gtk::Box,
}

impl ShownKeys {
    fn new(shortcut: &'static Shortcut, title: &str) -> ShownKeys {
        // The keys in its subtitle can be Alt+&.
        let row = adw::ActionRow::builder().title(title).use_markup(false).build();
        let held = shortcuts::Keycaps::new("");
        held.set_valign(gtk::Align::Center);
        let prefix = shortcuts::Keycaps::new("");
        let after = shortcuts::after_prefix_caps(&[]);
        let sequence = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
        sequence.append(&prefix);
        // Translators: Between the prefix and the key pressed after it.
        let then = pgettext("between keys", "then");
        sequence.append(&gtk::Label::builder().label(then).css_classes(["dim-label"]).build());
        sequence.append(&after);
        row.add_suffix(&held);
        row.add_suffix(&sequence);
        ShownKeys { shortcut, row, held, prefix, after, sequence }
    }

    /// Shows the keys as they are now.
    fn fill(&self) {
        let prefix = shortcuts::find(PREFIX).and_then(shortcuts::shown);
        let after = shortcuts::after_prefix_shown(self.shortcut);
        let held = shortcuts::shown(self.shortcut).unwrap_or_default();
        let sequence = prefix.filter(|_| !after.is_empty());
        self.sequence.set_visible(sequence.is_some());
        self.held.set_visible(sequence.is_none());
        self.held.set_accelerator(&held);
        self.row.set_subtitle("");
        if let Some(prefix) = sequence {
            self.prefix.set_accelerator(&prefix);
            shortcuts::fill_caps(&self.after, &after[..1]);
            if let Some(label) = shortcuts::label(self.shortcut.id) {
                // Translators: {keys} are more keys that do the same.
                self.row.set_subtitle(&gettext!("Or {keys}", keys = label));
            }
        }
    }
}

fn keys(app: &Rc<App>, layouts: &Layouts) -> adw::PreferencesPage {
    let page = step(
        &gettext("How do you get around?"),
        &gettext(
            "Pick the keys that suit your keyboard. To move along a tab that scrolls sideways, scroll with Shift \
         held, or sideways on a touchpad or a tilting wheel.",
        ),
    );
    let shown = adw::PreferencesGroup::builder().title(gettext("With these keys")).build();
    let rows: Vec<ShownKeys> = KeyPreset::SHOWN
        .iter()
        .filter_map(|(id, title)| {
            let keys = ShownKeys::new(shortcuts::find(id)?, &title.get());
            shown.add(&keys.row);
            Some(keys)
        })
        .collect();
    let fill: Rc<dyn Fn()> = Rc::new(move || rows.iter().for_each(ShownKeys::fill));
    let (presets, _) = key_presets_group(&Rc::downgrade(app), "", fill.clone());
    fill();
    page.add(&presets);
    page.add(&shown);
    let mouse = adw::PreferencesGroup::builder().title(pgettext("a heading", "Mouse")).build();
    mouse.add(&layouts.switch(
        &gettext("Side buttons go back and forward"),
        // Translators: Under "Side buttons go back and forward", which goes
        // before it. Back and Forward are commands.
        &gettext("Through the panes used, as Back and Forward do. Browsers and applications keep them for their pages"),
        |l| &mut l.side_buttons,
    ));
    page.add(&mouse);
    page
}

fn layout(layouts: &Layouts) -> adw::PreferencesPage {
    let page = step(
        &gettext("How should tabs be laid out?"),
        &gettext(
            "How a new tab arranges its panes, and where tabs are listed. Each tab can be arranged its own way later.",
        ),
    );
    let new_tabs = adw::PreferencesGroup::builder().title(gettext("New tabs")).build();
    new_tabs.add(&layouts.arrangement());
    page.add(&new_tabs);
    let tabs = adw::PreferencesGroup::builder().title(gettext("Tabs")).build();
    for row in layouts.tabs() {
        tabs.add(&row);
    }
    page.add(&tabs);
    page
}

fn programs(profile: &Rc<Profile>, edit: Rc<Edit>) -> adw::PreferencesPage {
    let page = step(
        &gettext("What should panes run?"),
        &gettext(
            "The terminal, browser, and editor a profile's panes open. Those that aren't installed can't be picked, \
         and Preferences takes a command for others.",
        ),
    );
    let group = adw::PreferencesGroup::new();
    // Other, with its command, only where it's what the profile has.
    let (terminal, browser) = {
        let settings = profile.settings.borrow();
        (settings.terminal, settings.browser)
    };
    let (terminal, terminal_choice) = terminal_row(profile, terminal == Terminal::Custom);
    let edit_terminal = edit.clone();
    terminal_choice.connect_active_name_notify(move |group| {
        let terminal = Terminal::from_name(&group.active_name().unwrap_or_default());
        edit_terminal(&|s| s.terminal = terminal);
    });
    group.add(&terminal);
    let (browser, browser_choice) = browser_row(profile, browser == Browser::Custom);
    let edit_browser = edit.clone();
    browser_choice.connect_active_name_notify(move |group| {
        let browser = Browser::from_name(&group.active_name().unwrap_or_default());
        edit_browser(&|s| s.browser = browser);
    });
    group.add(&browser);
    // Only those installed, with the one that runs now picked, and Other
    // where it's what the profile has.
    let current = {
        let settings = profile.settings.borrow();
        settings.editor.or_else(|| editor::chosen(&settings).map(|c| c.editor))
    };
    let editors: Vec<Editor> = Editor::ALL
        .into_iter()
        .filter(|e| match e {
            Editor::Custom => current == Some(Editor::Custom),
            e => editor::program(*e).is_some(),
        })
        .collect();
    if !editors.is_empty() {
        let row = adw::ComboRow::builder()
            .title(gettext("Editor"))
            .model(&editors.iter().map(|e| e.label()).collect::<gtk::StringList>())
            .selected(editors.iter().position(|e| Some(*e) == current).unwrap_or(0) as u32)
            .build();
        let edit_editor = edit.clone();
        row.connect_selected_notify(move |row| {
            if let Some(picked) = editors.get(row.selected() as usize).copied() {
                edit_editor(&|s| s.editor = Some(picked));
            }
        });
        group.add(&row);
    }
    page.add(&group);
    let session = adw::PreferencesGroup::new();
    session.add(&keep_panes_row(profile, move |f| edit(f)));
    page.add(&session);
    page
}

fn agents(profile: &Rc<Profile>, edit: Rc<Edit>, layouts: &Layouts) -> adw::PreferencesPage {
    let page = step(
        &gettext("Do you run coding agents?"),
        &gettext(
            "Agents in terminals can say what they're doing: working, done, or waiting for you. Insulr marks their \
         panes, and lists those waiting for you in the queue.",
        ),
    );
    let now = profile.settings.borrow().clone();
    let group = adw::PreferencesGroup::new();
    let edit_agents = {
        let edit = edit.clone();
        move |f: &dyn Fn(&mut settings::Settings)| {
            edit(f);
            crate::window::mark_agents_again();
            crate::queue::changed();
        }
    };
    group.add(&switch_row(
        &gettext("Read agent status"),
        &gettext("Some agents say it by themselves, and others from their hooks"),
        now.agents.enabled,
        edit_agents,
        |s, on| s.agents.enabled = on,
    ));
    group.add(&layouts.switch(
        &gettext("Queue in the sidebar"),
        &gettext("The panes that need you and the agents at work"),
        |l| &mut l.sidebar_queue,
    ));
    group.add(&choice_row(
        &gettext("While Insulr is in use"),
        &gettext("How a notification is said, such as an agent waiting for you"),
        &[
            (InUse::History, &gettext("Nothing: the history keeps them, and marks on the panes show them")),
            // Translators: Go To and Preview are the toast's buttons.
            (InUse::Toast, &gettext("A toast in the window, with Go To and Preview")),
            (InUse::Desktop, &gettext("A desktop notification, as while another app is in use")),
        ],
        now.notifications.in_use,
        move |in_use: InUse| edit(&|s| s.notifications.in_use = in_use),
    ));
    page.add(&group);
    page
}

/// The last step: where the settings are from now on, and the tour, which
/// starts as the setup closes once it's asked for.
fn done(dialog: &adw::Dialog, tour: &Rc<Cell<bool>>) -> adw::PreferencesPage {
    let page = step(
        &gettext("You're set up"),
        &gettext(
            // Translators: Preferences and Set Up Insulr are items of the main
            // menu.
            "Preferences, in the main menu, has these settings and the rest, and Set Up Insulr there shows these \
         steps again.",
        ),
    );
    let group = adw::PreferencesGroup::new();
    let start = gtk::Button::builder().label(gettext("Take the Tour")).valign(gtk::Align::Center).build();
    let row = adw::ActionRow::builder()
        // Translators: The name of what shows how Insulr is used.
        .title(gettext("The tour"))
        .subtitle(gettext(
            // Translators: Tour is an item of the main menu.
            "A card in a corner of the window that goes through workspaces, panes, tabs, and the rest a step at a \
             time, with the keys to try. Tour, in the main menu, shows it later",
        ))
        .activatable_widget(&start)
        .build();
    row.add_suffix(&start);
    let (tour, dialog) = (tour.clone(), dialog.downgrade());
    start.connect_clicked(move |_| {
        tour.set(true);
        if let Some(dialog) = dialog.upgrade() {
            dialog.close();
        }
    });
    group.add(&row);
    page.add(&group);
    page
}
