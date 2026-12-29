//! What `insulr env` and `insulr connection` leave behind when a change
//! can't be made, or another is made meanwhile.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use insulr_core::api::{EnvStatus, Reply, Request, Status, WorkspaceStatus};
use insulr_core::config::{EnvSource, EnvVar};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("insulr-workspaces-{name}-{}", std::process::id()));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join("insulr")).unwrap();
    dir
}

fn insulr(dir: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_insulr"));
    command.args(args).env_clear().env("PATH", "/usr/bin:/bin").env("HOME", dir).env("XDG_RUNTIME_DIR", dir);
    // No containers are listed.
    command.env("DOCKER_HOST", "unix:///nonexistent").env("CONTAINER_HOST", "unix:///nonexistent");
    command.output().unwrap()
}

#[test]
fn a_secrets_value_is_deleted_only_once_the_variable_is_saved() {
    let dir = scratch("secret");
    let listener = UnixListener::bind(dir.join("insulr/daemon.sock")).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let saves = Arc::new(Mutex::new(false));
    let (heard, saving) = (asked.clone(), saves.clone());
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let mut connection = connection.unwrap();
            for line in BufReader::new(connection.try_clone().unwrap()).lines().map_while(Result::ok) {
                let reply = match serde_json::from_str(&line).unwrap() {
                    Request::SetEnvironment { .. } => {
                        heard.lock().unwrap().push("saved");
                        match *saving.lock().unwrap() {
                            true => Reply::Ok,
                            false => Reply::Error { message: "the disk is full".into(), code: "internal".into() },
                        }
                    }
                    Request::SetSecretValue { value: None, .. } => {
                        heard.lock().unwrap().push("deleted");
                        Reply::Error { message: "the keyring is locked".into(), code: "internal".into() }
                    }
                    _ => {
                        let def = EnvVar { name: "TOKEN".into(), source: EnvSource::Secret, default: true };
                        let workspace = WorkspaceStatus {
                            name: "app".into(),
                            profile: "default".into(),
                            directory: None,
                            environment: vec![EnvStatus { def, stored: true }],
                            connection: None,
                        };
                        Reply::Status(Box::new(Status { workspaces: vec![workspace], ..Status::default() }))
                    }
                };
                writeln!(connection, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
            }
        }
    });
    for change in [&["delete", "TOKEN"][..], &["create", "TOKEN", "--value", "plain"]] {
        let args = [&["env"], change, &["--workspace", "app"]].concat();
        let ran = insulr(&dir, &args);
        assert!(!ran.status.success());
        assert!(String::from_utf8_lossy(&ran.stderr).contains("the disk is full"), "{ran:?}");
        assert_eq!(std::mem::take(&mut *asked.lock().unwrap()), ["saved"], "{change:?}");

        *saves.lock().unwrap() = true;
        let ran = insulr(&dir, &args);
        assert!(!ran.status.success());
        assert!(String::from_utf8_lossy(&ran.stderr).contains("the keyring is locked"), "{ran:?}");
        assert_eq!(std::mem::take(&mut *asked.lock().unwrap()), ["saved", "deleted"], "{change:?}");
        *saves.lock().unwrap() = false;
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_connection_saved_while_another_is_looked_for_is_kept() {
    let dir = scratch("connections");
    let file = dir.join(".config/insulr/profiles/default/connections.toml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    // Listing its connections has one saved, as another insulr could.
    let meanwhile = r#"[[connection]]\nname = \"other\"\ncommand = \"ssh other\"\n"#;
    let list = format!("printf '{meanwhile}' >> {}; echo box", file.display());
    let source = format!("[[source]]\ntitle = \"Boxes\"\nlist = \"{list}\"\ncommand = \"ssh {{}}\"\nname = \"{{}}\"\n");
    std::fs::write(&file, source).unwrap();
    let ran = insulr(&dir, &["connection", "save", "box", "--detail", "mine"]);
    assert!(ran.status.success(), "{ran:?}");
    let saved: toml::Table = std::fs::read_to_string(&file).unwrap().parse().unwrap();
    let names: Vec<_> = saved["connection"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["other", "box"]);
    std::fs::remove_dir_all(&dir).unwrap();
}
