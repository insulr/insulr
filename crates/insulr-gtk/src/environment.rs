//! A workspace's environment in its settings dialog: each variable's name,
//! where its value comes from (plain text, a secret stored apart and never
//! shown, or a command), and whether new terminals get it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use insulr_core::api::{EnvStatus, Request};
use insulr_core::{EnvSource, EnvVar};

use crate::i18n::{self, gettext, pgettext};

pub struct Editor {
    pub group: adw::PreferencesGroup,
    /// The variables as insulrd has them.
    saved: RefCell<Vec<EnvVar>>,
    /// The secrets it has a value of.
    stored: RefCell<BTreeSet<String>>,
    rows: RefCell<Vec<(adw::ExpanderRow, Rc<VarRow>)>>,
}

/// The kinds of value, in the order the row offers them.
const VALUE: u32 = 0;
const SECRET: u32 = 1;
const COMMAND: u32 = 2;

struct VarRow {
    /// The name its value is stored by, for a secret that has one.
    stored: RefCell<Option<String>>,
    name: adw::EntryRow,
    kind: adw::ComboRow,
    value: adw::EntryRow,
    secret: adw::PasswordEntryRow,
    command: adw::EntryRow,
    default: adw::SwitchRow,
}

impl VarRow {
    fn def(&self) -> EnvVar {
        EnvVar {
            name: self.name.text().trim().to_string(),
            source: match self.kind.selected() {
                VALUE => EnvSource::Value { value: self.value.text().to_string() },
                COMMAND => EnvSource::Command { command: self.command.text().trim().to_string() },
                _ => EnvSource::Secret,
            },
            default: self.default.is_active(),
        }
    }

    fn sync_visibility(&self) {
        let kind = self.kind.selected();
        self.value.set_visible(kind == VALUE);
        self.secret.set_visible(kind == SECRET);
        self.command.set_visible(kind == COMMAND);
    }
}

/// What a variable's row says under its name: where its value comes from,
/// and whether new terminals get it.
fn describe(def: &EnvVar, stored: bool, typed: bool) -> String {
    let source = match &def.source {
        EnvSource::Value { value } if value.is_empty() => pgettext("a variable's value", "empty"),
        EnvSource::Value { value } => format!("= {value}"),
        EnvSource::Secret if typed => gettext("secret, new value saved with the settings"),
        EnvSource::Secret if stored => gettext("secret, stored"),
        EnvSource::Secret => gettext("secret, no value stored yet"),
        EnvSource::Command { command } if command.is_empty() => gettext("no command yet"),
        EnvSource::Command { command } => gettext!("from `{command}`", command),
    };
    let default = if def.default {
        // Translators: What a variable of the workspace is: new terminals get
        // it.
        gettext("set in new terminals")
    } else {
        // Translators: What a variable of the workspace is: new terminals
        // don't get it.
        gettext("off by default")
    };
    i18n::facts(&[source, default])
}

/// Environment variable names: letters, digits and _, not starting with a digit.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Editor {
    pub fn new(environment: &[EnvStatus]) -> Rc<Editor> {
        let add = gtk::Button::builder()
            .child(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label(gettext("Add")).build())
            .css_classes(["flat"])
            .build();
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Environment"))
            .description(gettext(
                "Variables for this workspace's terminals. A value is plain text kept with these settings, a secret \
                 stored in the desktop keyring or a file only you can read and never shown again, or what a command \
                 run here prints as each terminal starts. Each terminal picks which it gets from its variables \
                 button. Connections pass them on where their source says how; an ssh server only accepts those \
                 its AcceptEnv names.",
            ))
            .header_suffix(&add)
            .build();
        let saved = environment.iter().map(|var| var.def.clone()).collect();
        let stored = environment.iter().filter(|var| var.stored).map(|var| var.def.name.clone()).collect();
        let editor = Rc::new(Editor {
            group,
            saved: RefCell::new(saved),
            stored: RefCell::new(stored),
            rows: RefCell::default(),
        });
        for var in environment {
            editor.add_row(Some(var), false);
        }
        let weak = Rc::downgrade(&editor);
        add.connect_clicked(move |_| {
            if let Some(editor) = weak.upgrade() {
                editor.add_row(None, true);
            }
        });
        editor
    }

    fn add_row(self: &Rc<Self>, var: Option<&EnvStatus>, expanded: bool) {
        let def = var.map(|s| s.def.clone()).unwrap_or(EnvVar {
            source: EnvSource::Value { value: String::new() },
            default: true,
            ..Default::default()
        });
        let stored = var.filter(|s| s.stored).map(|s| s.def.name.clone());
        let has_value = stored.is_some();
        let expander = adw::ExpanderRow::builder()
            // Not translated: a variable's name.
            .title(if def.name.is_empty() { "NEW_VARIABLE".to_string() } else { def.name.clone() })
            .subtitle(glib::markup_escape_text(&describe(&def, has_value, false)))
            .expanded(expanded)
            .build();
        let name = adw::EntryRow::builder().title(gettext("Name")).text(&def.name).build();
        let kind = adw::ComboRow::builder()
            // Translators: Its is a variable's.
            .title(gettext("Its value"))
            .model(&gtk::StringList::new(&[
                &gettext("Plain text"),
                &gettext("A secret, stored apart"),
                &gettext("From a command"),
            ]))
            .selected(match def.source {
                EnvSource::Value { .. } => VALUE,
                EnvSource::Secret => SECRET,
                EnvSource::Command { .. } => COMMAND,
            })
            .build();
        crate::longer::whole_choices(&kind);
        let value = adw::EntryRow::builder()
            .title(gettext("Value"))
            .text(match &def.source {
                EnvSource::Value { value } => value.as_str(),
                _ => "",
            })
            .build();
        let secret = adw::PasswordEntryRow::builder()
            .title(if has_value { gettext("New value (leave empty to keep the stored one)") } else { gettext("Value") })
            .build();
        let command = adw::EntryRow::builder()
            // Translators: gh auth token is a command.
            .title(gettext("Command, e.g. gh auth token"))
            .text(match &def.source {
                EnvSource::Command { command } => command.as_str(),
                _ => "",
            })
            .build();
        let default = adw::SwitchRow::builder()
            .title(gettext("Set in new terminals"))
            .subtitle(gettext("Terminals can still turn it on or off"))
            .active(def.default)
            .build();
        let remove = gtk::Button::builder()
            .label(gettext("Remove"))
            .halign(gtk::Align::End)
            .margin_top(6)
            .margin_bottom(6)
            .margin_end(6)
            .css_classes(["destructive-action"])
            .build();
        expander.add_row(&name);
        expander.add_row(&kind);
        expander.add_row(&value);
        expander.add_row(&secret);
        expander.add_row(&command);
        expander.add_row(&default);
        expander.add_row(&remove);
        // Tab goes to the button, not to the row that's made to hold it.
        if let Some(row) = remove.parent().and_downcast::<gtk::ListBoxRow>() {
            row.set_focusable(false);
            row.set_activatable(false);
        }
        let row = Rc::new(VarRow { stored: RefCell::new(stored), name, kind, value, secret, command, default });
        row.sync_visibility();
        let update = {
            let row = Rc::downgrade(&row);
            let expander = expander.downgrade();
            move || {
                let (Some(row), Some(expander)) = (row.upgrade(), expander.upgrade()) else { return };
                row.sync_visibility();
                let def = row.def();
                let shown = if def.name.is_empty() { "NEW_VARIABLE" } else { def.name.as_str() };
                expander.set_title(&glib::markup_escape_text(shown));
                let typed = !row.secret.text().is_empty();
                expander.set_subtitle(&glib::markup_escape_text(&describe(&def, has_value, typed)));
            }
        };
        for entry in [&row.name, &row.value, &row.command] {
            let u = update.clone();
            entry.connect_changed(move |_| u());
        }
        let u = update.clone();
        row.secret.connect_changed(move |_| u());
        let u = update.clone();
        row.kind.connect_selected_notify(move |_| u());
        row.default.connect_active_notify(move |_| update());
        let weak = Rc::downgrade(self);
        let expander_weak = expander.downgrade();
        remove.connect_clicked(move |_| {
            let (Some(editor), Some(expander)) = (weak.upgrade(), expander_weak.upgrade()) else { return };
            editor.group.remove(&expander);
            editor.rows.borrow_mut().retain(|(e, _)| *e != expander);
        });
        self.group.add(&expander);
        self.rows.borrow_mut().push((expander, row));
    }

    /// The variables as edited, or what's wrong with one of them.
    pub fn defs(&self) -> Result<Vec<EnvVar>, String> {
        let defs: Vec<EnvVar> = self.rows.borrow().iter().map(|(_, r)| r.def()).collect();
        for (i, def) in defs.iter().enumerate() {
            if !valid_name(&def.name) {
                let name = format!("{:?}", def.name);
                return Err(
                    gettext!("{name} isn't a usable environment variable name (letters, digits, and _)", name,),
                );
            }
            if defs[..i].iter().any(|d| d.name == def.name) {
                return Err(gettext!("There are two variables called {name}", name = def.name));
            }
            if let EnvSource::Command { command } = &def.source
                && command.is_empty()
            {
                return Err(gettext!("{name} needs a command", name = def.name));
            }
        }
        Ok(defs)
    }

    /// The requests that store the values typed for secrets.
    pub fn value_requests(&self, workspace: &str) -> Vec<Request> {
        let mut requests = Vec::new();
        for (_, row) in self.rows.borrow().iter() {
            let def = row.def();
            let value = row.secret.text().to_string();
            if def.source == EnvSource::Secret && !value.is_empty() {
                requests.push(Request::SetSecretValue { name: workspace.into(), secret: def.name, value: Some(value) });
            }
        }
        requests
    }

    /// The secrets whose stored values are kept under a new name: the new
    /// one by the old one.
    fn renamed(&self) -> BTreeMap<String, String> {
        let rows = self.rows.borrow();
        let kept = rows
            .iter()
            .map(|(_, row)| (row, row.def()))
            .filter(|(row, def)| def.source == EnvSource::Secret && row.secret.text().is_empty());
        kept.filter_map(|(row, def)| Some((row.stored.borrow().clone()?, def.name)))
            .filter(|(old, new)| old != new)
            .collect()
    }

    /// The requests that save the edits: the variables first, then secrets'
    /// values (those of renamed ones, new ones, and deletions of stored ones
    /// that went away or are secrets no more).
    pub fn requests(&self, workspace: &str) -> Result<Vec<Request>, String> {
        let defs = self.defs()?;
        let mut requests = Vec::new();
        if defs != *self.saved.borrow() {
            requests.push(Request::SetEnvironment { name: workspace.into(), environment: defs.clone() });
        }
        let renamed = self.renamed();
        if !renamed.is_empty() {
            requests.push(Request::MoveSecretValues { name: workspace.into(), renamed: renamed.clone() });
        }
        requests.extend(self.value_requests(workspace));
        for stored in self.stored.borrow().iter() {
            let still_secret = defs.iter().any(|d| d.name == *stored && d.source == EnvSource::Secret);
            if !still_secret && !renamed.contains_key(stored) {
                requests.push(Request::SetSecretValue { name: workspace.into(), secret: stored.clone(), value: None });
            }
        }
        Ok(requests)
    }

    /// Goes by what `request`, one of `requests`, has saved. When one after
    /// it fails, it isn't asked for again: secrets that swapped names would
    /// swap back.
    pub fn done(&self, request: &Request) {
        match request {
            Request::SetEnvironment { environment, .. } => {
                self.saved.replace(environment.clone());
            }
            Request::MoveSecretValues { renamed, .. } => {
                let mut stored = self.stored.borrow_mut();
                stored.retain(|name| !renamed.contains_key(name));
                stored.extend(renamed.values().cloned());
                for (_, row) in self.rows.borrow().iter() {
                    let mut stored = row.stored.borrow_mut();
                    if let Some(new) = stored.as_ref().and_then(|old| renamed.get(old)) {
                        *stored = Some(new.clone());
                    }
                }
            }
            Request::SetSecretValue { secret, value: Some(_), .. } => {
                self.stored.borrow_mut().insert(secret.clone());
                for (_, row) in self.rows.borrow().iter().filter(|(_, row)| row.def().name == *secret) {
                    row.stored.replace(Some(secret.clone()));
                }
            }
            Request::SetSecretValue { secret, value: None, .. } => {
                self.stored.borrow_mut().remove(secret);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names() {
        assert!(valid_name("GH_TOKEN"));
        assert!(valid_name("_x1"));
        assert!(!valid_name("1X"));
        assert!(!valid_name("A-B"));
        assert!(!valid_name(""));
    }

    #[test]
    fn whats_saved_before_an_error_isnt_saved_again() {
        crate::closed::alone("environment::tests::whats_saved_before_an_error_isnt_saved_again", || {
            if !crate::closed::started() {
                return;
            }
            let secret = |name: &str| EnvStatus {
                def: EnvVar { name: name.into(), source: EnvSource::Secret, default: true },
                stored: true,
            };
            let editor = Editor::new(&["A", "B", "GONE"].map(secret));
            let rows: Vec<Rc<VarRow>> = editor.rows.borrow().iter().map(|(_, row)| row.clone()).collect();
            let asked = || -> Vec<String> {
                let said = |request: &Request| match request {
                    Request::SetEnvironment { environment, .. } => {
                        environment.iter().map(|def| def.name.as_str()).collect::<Vec<_>>().join(" ")
                    }
                    Request::MoveSecretValues { renamed, .. } => format!("{renamed:?}"),
                    Request::SetSecretValue { secret, value, .. } => format!("{secret} = {value:?}"),
                    other => format!("{other:?}"),
                };
                editor.requests("app1").unwrap().iter().map(said).collect()
            };
            assert!(asked().is_empty());
            // Two swap names, and one gets another value.
            rows[0].name.set_text("B");
            rows[1].name.set_text("A");
            rows[2].secret.set_text("new");
            assert_eq!(asked(), ["B A GONE", r#"{"A": "B", "B": "A"}"#, r#"GONE = Some("new")"#]);
            // The last fails, and is all that's left, with one that's
            // called something else since.
            editor.requests("app1").unwrap()[..2].iter().for_each(|request| editor.done(request));
            assert_eq!(asked(), [r#"GONE = Some("new")"#]);
            rows[0].name.set_text("C");
            assert_eq!(asked(), ["C A GONE", r#"{"B": "C"}"#, r#"GONE = Some("new")"#]);
            // One whose value was stored, called something else after that.
            editor.requests("app1").unwrap().iter().for_each(|request| editor.done(request));
            rows[2].name.set_text("KEPT");
            assert_eq!(asked(), ["C A KEPT", r#"KEPT = Some("new")"#, "GONE = None"]);
        });
    }
}
