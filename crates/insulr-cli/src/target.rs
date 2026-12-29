//! The terminal `--pane PANE` names, for the commands insulrd answers: a
//! terminal's id, or a pane's number, which the window knows the terminal
//! of. Without `--pane`, it's the terminal this runs in.

use anyhow::{Context, Result, bail};
use insulr_core::api::Client;
use insulr_core::asked::Asked;
use serde_json::Value;

/// The id of the terminal `pane` names, or with `None`, of the terminal
/// this runs in.
pub fn terminal(pane: Option<&str>) -> Result<String> {
    let Some(pane) = pane else {
        return std::env::var("INSULR_TERMINAL")
            .ok()
            .filter(|id| !id.is_empty())
            .context("say which terminal with --pane PANE, its pane's number or its id; insulr pane list shows them");
    };
    if !insulr_core::terminals::valid_id(pane) {
        bail!("{pane:?} is neither a pane's number nor a terminal's id");
    }
    // A terminal's id is looked for first, as the window looks.
    let number = pane.parse::<u64>().ok();
    if number.is_none() || is_kept(pane) {
        return Ok(pane.to_string());
    }
    let listed = panes().with_context(|| format!("can't tell which terminal pane {pane} shows"))?;
    let shown = listed.iter().find(|p| p["pane"].as_u64() == number).with_context(|| {
        format!(
            "there's no pane {pane}: give its number in insulr pane list's PANE column, which isn't the one its \
             header shows, or its terminal's id"
        )
    })?;
    match shown["terminal"].as_str() {
        Some(id) => Ok(id.to_string()),
        None => bail!("pane {pane} shows no terminal that insulrd keeps"),
    }
}

/// Whether insulrd keeps a terminal with this id.
pub fn is_kept(id: &str) -> bool {
    Client::connect().and_then(|mut client| client.terminals()).is_ok_and(|kept| kept.iter().any(|t| t.id == id))
}

/// Every pane, as `insulr pane list --json` gives them, from the window.
fn panes() -> Result<Vec<Value>> {
    let listed = crate::app::answer(&Asked::Panes { json: true, usage: false, cursor: None })?;
    serde_json::from_str(&listed).context("reading what the Insulr window said")
}
