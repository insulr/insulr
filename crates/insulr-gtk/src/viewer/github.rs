//! Rendering through GitHub's Markdown API (`POST /markdown`), which gives
//! exactly the HTML GitHub shows. It sends the file to GitHub, so a pane only
//! uses it when asked to (see `viewer::Pane::github`).

use std::cell::RefCell;
use std::path::Path;
use std::time::Duration;

use gtk::glib::translate::IntoGlib;
use gtk::{gio, glib};
use webkit::soup;
use webkit::soup::prelude::*;

use crate::i18n::{self, gettext, ngettext};

const API: &str = "https://api.github.com/markdown";
/// How long `gh auth token` gets to answer.
const CLI_WAIT: Duration = Duration::from_secs(3);

thread_local! {
    static SESSION: soup::Session = {
        let session = soup::Session::new();
        session.set_user_agent("Insulr");
        session.set_timeout(30);
        session
    };
    /// The token, once looked for; `Some(None)` when there is none.
    static TOKEN: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

/// GitHub's HTML for `text`, with `#123` and `@user` linked as in
/// `repository` (`owner/repo`). Errors are sentences.
pub async fn render(text: &str, repository: Option<&str>) -> Result<String, String> {
    let mut body = serde_json::json!({ "text": text, "mode": "gfm" });
    if let Some(repository) = repository {
        body["context"] = repository.into();
    }
    let unreached = |e: &str| gettext!("Couldn't reach GitHub: {error}.", error = e.trim_end_matches('.'));
    let message = soup::Message::new("POST", API).map_err(|e| unreached(&e.to_string()))?;
    if let Some(headers) = message.request_headers() {
        headers.append("Accept", "application/vnd.github+json");
        headers.append("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = token().await {
            headers.append("Authorization", &format!("Bearer {token}"));
        }
    }
    message.set_request_body_from_bytes(Some("application/json"), Some(&glib::Bytes::from_owned(body.to_string())));
    let session = SESSION.with(|s| s.clone());
    let bytes =
        session.send_and_read_future(&message, glib::Priority::DEFAULT).await.map_err(|e| unreached(e.message()))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if message.status() == soup::Status::Ok {
        return Ok(text);
    }
    Err(refusal(&message, &text))
}

/// Why GitHub didn't render, from its answer.
fn refusal(message: &soup::Message, body: &str) -> String {
    let header = |name: &str| message.response_headers().and_then(|h| h.one(name)).map(|v| v.to_string());
    if header("x-ratelimit-remaining").as_deref() == Some("0") {
        let limit: Option<usize> = header("x-ratelimit-limit").and_then(|n| n.parse().ok());
        let reset = header("x-ratelimit-reset")
            .and_then(|r| r.parse().ok())
            .and_then(|r| glib::DateTime::from_unix_local(r).ok())
            .and_then(|t| t.format("%H:%M").ok());
        let used = match (limit, reset) {
            (Some(limit), Some(time)) => ngettext!(
                // Translators: {time} is such as 14:30.
                "GitHub's limit of {n} render an hour is used up until {time}.",
                "GitHub's limit of {n} renders an hour is used up until {time}.",
                limit,
                time,
            ),
            (Some(limit), None) => ngettext!(
                "GitHub's limit of {n} render an hour is used up.",
                "GitHub's limit of {n} renders an hour is used up.",
                limit,
            ),
            // Translators: {time} is such as 14:30.
            (None, Some(time)) => gettext!("GitHub's limit of renders an hour is used up until {time}.", time),
            (None, None) => gettext("GitHub's limit of renders an hour is used up."),
        };
        return match limit {
            // Translators: It is the limit. `gh auth login` is a command.
            Some(60) => i18n::sentences(&[used, gettext("Signing in with `gh auth login` raises it to 5,000.")]),
            _ => used,
        };
    }
    let reason = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(String::from))
        .or_else(|| message.reason_phrase().map(|r| r.to_string()))
        .unwrap_or_default();
    gettext!(
        // Translators: {status} is a number, such as 404, and {reason} is
        // what GitHub says of it, in English.
        "GitHub answered {status}: {reason}.",
        status = message.status().into_glib(),
        reason = reason.trim_end_matches('.')
    )
}

/// A token for the API, which allows 5,000 renders an hour instead of 60:
/// `GH_TOKEN` or `GITHUB_TOKEN`, else the GitHub CLI's. Looked for once.
async fn token() -> Option<String> {
    if let Some(known) = TOKEN.with(|t| t.borrow().clone()) {
        return known;
    }
    let found = match std::env::var("GH_TOKEN").or_else(|_| std::env::var("GITHUB_TOKEN")) {
        Ok(token) if !token.trim().is_empty() => Some(token.trim().to_string()),
        _ => cli_token().await,
    };
    TOKEN.with(|t| *t.borrow_mut() = Some(found.clone()));
    found
}

async fn cli_token() -> Option<String> {
    glib::find_program_in_path("gh")?;
    let process = crate::launch::launcher(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE)
        .spawn(&["gh".as_ref(), "auth".as_ref(), "token".as_ref()])
        .ok()?;
    // It can wait on the keyring; render without a token instead.
    let output = glib::future_with_timeout(CLI_WAIT, process.communicate_utf8_future(None)).await;
    let Ok(Ok((stdout, _))) = output else {
        process.force_exit();
        return None;
    };
    if !process.is_successful() {
        return None;
    }
    stdout.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `owner/repo` of the GitHub repository `path` is in, from the `origin`
/// remote in its git config.
pub fn repository(path: &Path) -> Option<String> {
    let top = path.ancestors().find(|dir| dir.join(".git").exists())?;
    let dot_git = top.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        // A worktree or submodule: `gitdir: <path>`, and for a worktree,
        // `commondir` there names the repository that has the config.
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let dir = top.join(text.strip_prefix("gitdir:")?.trim());
        match std::fs::read_to_string(dir.join("commondir")) {
            Ok(common) => dir.join(common.trim()),
            Err(_) => dir,
        }
    };
    origin_repository(&std::fs::read_to_string(git_dir.join("config")).ok()?)
}

fn origin_repository(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line == "[remote \"origin\"]";
            continue;
        }
        let Some((_, url)) = line.split_once('=').filter(|(key, _)| in_origin && key.trim() == "url") else {
            continue;
        };
        let url = url.trim();
        let path = ["git@github.com:", "https://github.com/", "ssh://git@github.com/", "git://github.com/"]
            .iter()
            .find_map(|prefix| url.strip_prefix(prefix))?;
        let path = path.trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let (owner, repo) = path.split_once('/')?;
        return (!owner.is_empty() && !repo.is_empty() && !repo.contains('/')).then(|| format!("{owner}/{repo}"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_from_origin() {
        let config = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = git@github.com:a/b.git\n\
                      [remote \"origin\"]\n\turl = https://github.com/someone/project.git\n\tfetch = x\n";
        assert_eq!(origin_repository(config).as_deref(), Some("someone/project"));
        let ssh = "[remote \"origin\"]\nurl = git@github.com:owner/repo\n";
        assert_eq!(origin_repository(ssh).as_deref(), Some("owner/repo"));
        let other = "[remote \"origin\"]\nurl = https://gitlab.com/owner/repo.git\n";
        assert_eq!(origin_repository(other), None);
    }
}
