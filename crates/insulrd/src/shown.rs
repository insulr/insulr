//! What each Insulr's windows show, kept for the Insulrs attached here:
//! a document for each application id, as it was put, with a revision
//! that counts the times it was. Every Insulr with that id takes the
//! document from here, puts it back as its windows change, and follows
//! what the others put, so they all show the same windows, and the next
//! one started puts them back where they were (see
//! `insulr_core::windows`).
//!
//! A document is kept as the JSON it came as, never read as the windows
//! it describes, so what a newer Insulr wrote there reaches the next one
//! whole. Each is a file in this machine's part of the state directory,
//! `windows.<application id>.json`, with its revision, so that revisions
//! keep growing over a restart.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use insulr_core::api::{Refused, code};
use insulr_core::windows::Windows;
use insulr_core::{asked, paths, whole};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use crate::state::Locked;

/// The most bytes a document can have, written down. One with a hundred
/// windows of twenty tabs each is a tenth of this.
pub const LARGEST: usize = 4 << 20;

/// An application id's windows, as they were last put.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    /// How many times they've been put. 0 when they never were.
    pub revision: u64,
    pub windows: Value,
}

impl Document {
    /// What's kept for an application id that never put any.
    fn none() -> Document {
        Document { revision: 0, windows: Value::Object(serde_json::Map::new()) }
    }
}

/// Where the documents are kept between runs.
enum Place {
    /// In this machine's part of the state directory.
    State,
    /// In a directory of a test's.
    #[cfg_attr(not(test), allow(dead_code))]
    Dir(PathBuf),
    /// Nowhere: they last as long as this insulrd.
    #[cfg_attr(not(test), allow(dead_code))]
    Nowhere,
}

pub struct Shown {
    place: Place,
    /// By application id, each read from its file the first time it's
    /// asked for. Those following one hear of each put, and a slow one
    /// only ever has the latest to take.
    kept: Mutex<HashMap<String, watch::Sender<Arc<Document>>>>,
}

impl Default for Shown {
    fn default() -> Self {
        // A test's insulrd keeps nothing of this machine's.
        let place = if cfg!(test) { Place::Nowhere } else { Place::State };
        Shown { place, kept: Mutex::default() }
    }
}

impl Shown {
    /// One that keeps its documents in `dir`.
    #[cfg(test)]
    pub fn in_dir(dir: PathBuf) -> Shown {
        Shown { place: Place::Dir(dir), kept: Mutex::default() }
    }

    fn path(&self, app: &str) -> Option<PathBuf> {
        let name = format!("windows.{app}.json");
        match &self.place {
            Place::State => Some(paths::machine_state_file(&name)),
            Place::Dir(dir) => Some(dir.join(name)),
            Place::Nowhere => None,
        }
    }

    /// The document kept in a file. One that can't be read is nothing
    /// kept: the next put takes its place.
    fn read(&self, app: &str) -> Document {
        let Some(path) = self.path(app) else { return Document::none() };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Document::none(),
            Err(e) => {
                tracing::warn!("windows: {}: {e}", path.display());
                return Document::none();
            }
        };
        match serde_json::from_str::<Document>(&text) {
            Ok(document) if document.windows.is_object() => document,
            Ok(_) => {
                tracing::warn!("windows: {}: not a document", path.display());
                Document::none()
            }
            Err(e) => {
                tracing::warn!("windows: {}: {e}", path.display());
                Document::none()
            }
        }
    }

    /// Whole, and readable by you alone: it says what's open in each pane.
    fn write(&self, app: &str, document: &Document) -> Result<()> {
        let Some(path) = self.path(app) else { return Ok(()) };
        Ok(whole::write_private(&path, &serde_json::to_vec(document)?)?)
    }

    /// What tells those following `app`'s windows of each put, having
    /// read what a file keeps of them the first time.
    fn following(&self, app: &str) -> Result<watch::Sender<Arc<Document>>> {
        // The id names a file.
        if !asked::app_id_is_valid(app) {
            return Err(Refused::new(code::BAD_REQUEST, format!("{app:?} isn't an application id")).into());
        }
        let mut kept = self.kept.locked();
        if let Some(told) = kept.get(app) {
            return Ok(told.clone());
        }
        let (told, _) = watch::channel(Arc::new(self.read(app)));
        kept.insert(app.to_string(), told.clone());
        Ok(told)
    }

    /// The windows of the Insulr with application id `app`: none at
    /// revision 0 when it never put any.
    pub fn get(&self, app: &str) -> Result<Arc<Document>> {
        Ok(self.following(app)?.borrow().clone())
    }

    /// The windows of every Insulr that put some, each with its application
    /// id.
    pub fn every(&self) -> Vec<(String, Arc<Document>)> {
        let mut apps: Vec<String> = self.kept.locked().keys().cloned().collect();
        let dir = self.path("any").and_then(|path| path.parent().map(PathBuf::from));
        for entry in dir.and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let app = name.strip_prefix("windows.").and_then(|name| name.strip_suffix(".json"));
            apps.extend(app.map(String::from));
        }
        apps.sort();
        apps.dedup();
        apps.into_iter().filter_map(|app| self.get(&app).ok().map(|document| (app, document))).collect()
    }

    /// The same, and each put after it.
    pub fn watch(&self, app: &str) -> Result<watch::Receiver<Arc<Document>>> {
        Ok(self.following(app)?.subscribe())
    }

    /// Keeps `windows` in place of those of revision `base`, and says the
    /// new revision. Refused when the ones kept are of another revision:
    /// someone else put theirs since the sender took those.
    pub fn put(&self, app: &str, base: u64, windows: Value) -> Result<u64> {
        if !windows.is_object() {
            return Err(Refused::new(code::BAD_REQUEST, "the windows aren't a JSON object").into());
        }
        let told = self.following(app)?;
        let size = serde_json::to_vec(&windows)?.len();
        if size > LARGEST {
            let message = format!("the windows take {size} bytes written down, and at most {LARGEST} are kept");
            return Err(Refused::new(code::TOO_LARGE, message).into());
        }
        // One put at a time, so that two from the same revision can't
        // both take.
        let _kept = self.kept.locked();
        let revision = told.borrow().revision;
        if base != revision {
            tracing::debug!("windows: {app} put from revision {base}, kept {revision}");
            let message = format!("the windows are at revision {revision}, not {base}: take those first");
            return Err(Refused::new(code::CONFLICT, message).into());
        }
        let document = Document { revision: revision + 1, windows };
        // Unwritten, they're still what every Insulr here shows.
        if let Err(e) = self.write(app, &document) {
            tracing::warn!("windows: keeping those of {app}: {e:#}");
        }
        told.send_replace(Arc::new(document));
        Ok(revision + 1)
    }

    /// Takes view `view` out of the windows of `app`, as the Insulr would if
    /// it were open. Those in a format newer than this insulrd's are left to
    /// it.
    pub fn forget_view(&self, app: &str, view: &str) -> Result<()> {
        loop {
            let document = self.get(app)?;
            let Ok(windows) = Windows::of(document.windows.clone()) else { return Ok(()) };
            let left = windows.pruned(&|name| name != view, &|_| true);
            if left == windows {
                return Ok(());
            }
            match self.put(app, document.revision, left.value()) {
                // An Insulr has started and put its own since.
                Err(e) if e.downcast_ref::<Refused>().is_some_and(|refused| refused.code == code::CONFLICT) => {}
                put => return put.map(|_| ()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const APP: &str = "dev.insulr.Insulr.Devel";

    fn refusal(e: anyhow::Error) -> String {
        e.downcast::<Refused>().unwrap().code
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("insulrd-shown-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_put_takes_only_from_the_revision_kept() {
        let shown = Shown::default();
        assert_eq!(*shown.get(APP).unwrap(), Document { revision: 0, windows: json!({}) });
        assert_eq!(shown.put(APP, 0, json!({"windows": [1]})).unwrap(), 1);
        assert_eq!(*shown.get(APP).unwrap(), Document { revision: 1, windows: json!({"windows": [1]}) });
        // Another Insulr that still has revision 0 is told to take 1.
        assert_eq!(refusal(shown.put(APP, 0, json!({"windows": [2]})).unwrap_err()), code::CONFLICT);
        assert_eq!(refusal(shown.put(APP, 2, json!({"windows": [2]})).unwrap_err()), code::CONFLICT);
        assert_eq!(shown.get(APP).unwrap().revision, 1);
        assert_eq!(shown.put(APP, 1, json!({"windows": [2], "later": {"kept": true}})).unwrap(), 2);
        // As it came, with what this insulrd knows nothing of.
        assert_eq!(shown.get(APP).unwrap().windows, json!({"windows": [2], "later": {"kept": true}}));
        // Each application id has its own.
        assert_eq!(shown.get("dev.insulr.Insulr").unwrap().revision, 0);
        assert_eq!(shown.put("dev.insulr.Insulr", 0, json!({})).unwrap(), 1);
        assert_eq!(shown.get(APP).unwrap().revision, 2);
    }

    #[test]
    fn what_cant_be_kept_is_refused() {
        let shown = Shown::default();
        for app in ["", "insulr", "../../etc/passwd", "dev.insulr/x", "dev..Insulr", "dev.insulr.Insulr\n", "dev.1x"] {
            assert_eq!(refusal(shown.get(app).unwrap_err()), code::BAD_REQUEST, "{app:?}");
            assert_eq!(refusal(shown.put(app, 0, json!({})).unwrap_err()), code::BAD_REQUEST, "{app:?}");
            assert_eq!(refusal(shown.watch(app).unwrap_err()), code::BAD_REQUEST, "{app:?}");
        }
        for windows in [json!(null), json!([]), json!("windows"), json!(3)] {
            assert_eq!(refusal(shown.put(APP, 0, windows).unwrap_err()), code::BAD_REQUEST);
        }
        let large = json!({"windows": "x".repeat(LARGEST)});
        assert_eq!(refusal(shown.put(APP, 0, large).unwrap_err()), code::TOO_LARGE);
        assert_eq!(shown.get(APP).unwrap().revision, 0);
    }

    #[test]
    fn a_view_that_has_gone_is_forgotten() {
        let shown = Shown::default();
        let tab = |file: &str| json!({"shape": {"viewer": file}});
        let view = |name: &str| json!({"name": name, "selected": 0, "tabs": [tab("/a.md")], "later": name});
        let window = |id: &str, views: Vec<Value>| json!({"id": id, "profile": "default", "views": views, "later": 1});
        let windows = json!({
            "version": 1,
            "later": true,
            "windows": [window("one", vec![view("app1"), view("app2")]), window("two", vec![view("app1")])],
        });
        shown.put(APP, 0, windows).unwrap();
        shown.forget_view(APP, "app3").unwrap();
        assert_eq!(shown.get(APP).unwrap().revision, 1);
        shown.forget_view(APP, "app1").unwrap();
        let left = shown.get(APP).unwrap();
        assert_eq!((left.revision, &left.windows["later"]), (2, &json!(true)));
        assert_eq!(left.windows["windows"].as_array().unwrap().len(), 1);
        assert_eq!(left.windows["windows"][0]["views"], json!([view("app2")]));
        assert_eq!(left.windows["windows"][0]["later"], 1);
        // A newer Insulr's are for it to read.
        shown
            .put("dev.insulr.Insulr", 0, json!({"version": 99, "windows": [window("one", vec![view("app1")])]}))
            .unwrap();
        shown.forget_view("dev.insulr.Insulr", "app1").unwrap();
        assert_eq!(shown.get("dev.insulr.Insulr").unwrap().revision, 1);
    }

    #[tokio::test]
    async fn those_following_hear_of_each_put() {
        let shown = Shown::default();
        shown.put(APP, 0, json!({"n": 1})).unwrap();
        let mut watching = shown.watch(APP).unwrap();
        assert_eq!(watching.borrow_and_update().revision, 1);
        assert!(!watching.has_changed().unwrap());
        shown.put(APP, 1, json!({"n": 2})).unwrap();
        watching.changed().await.unwrap();
        assert_eq!(**watching.borrow_and_update(), Document { revision: 2, windows: json!({"n": 2}) });
        // One slow to take them has only the latest to take.
        shown.put(APP, 2, json!({"n": 3})).unwrap();
        shown.put(APP, 3, json!({"n": 4})).unwrap();
        watching.changed().await.unwrap();
        assert_eq!(watching.borrow_and_update().revision, 4);
        assert!(!watching.has_changed().unwrap());
        // A put that's refused tells nobody.
        shown.put(APP, 1, json!({"n": 5})).unwrap_err();
        assert!(!watching.has_changed().unwrap());
    }

    #[test]
    fn they_are_there_after_a_restart() {
        let dir = dir("restart");
        let shown = Shown::in_dir(dir.clone());
        shown.put(APP, 0, json!({"windows": ["a"]})).unwrap();
        shown.put(APP, 1, json!({"windows": ["b"], "later": 1})).unwrap();
        assert!(!dir.join(format!("windows.{APP}.json.new")).exists());
        drop(shown);
        // The next insulrd has them, and counts on from there.
        let shown = Shown::in_dir(dir.clone());
        assert_eq!(*shown.get(APP).unwrap(), Document { revision: 2, windows: json!({"windows": ["b"], "later": 1}) });
        assert_eq!(refusal(shown.put(APP, 0, json!({})).unwrap_err()), code::CONFLICT);
        assert_eq!(shown.put(APP, 2, json!({"windows": ["c"]})).unwrap(), 3);
        assert_eq!(shown.get("dev.insulr.Insulr").unwrap().revision, 0);
        // A file that can't be read is nothing kept, and the next put
        // takes its place.
        let path = dir.join(format!("windows.{APP}.json"));
        for text in ["not json", r#"{"revision":4}"#, r#"{"revision":4,"windows":[]}"#] {
            std::fs::write(&path, text).unwrap();
            let shown = Shown::in_dir(dir.clone());
            assert_eq!(*shown.get(APP).unwrap(), Document { revision: 0, windows: json!({}) }, "{text}");
        }
        let shown = Shown::in_dir(dir.clone());
        assert_eq!(shown.put(APP, 0, json!({"windows": ["d"]})).unwrap(), 1);
        assert_eq!(Shown::in_dir(dir.clone()).get(APP).unwrap().windows, json!({"windows": ["d"]}));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
