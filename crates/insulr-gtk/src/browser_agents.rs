//! What an agent in one of a workspace's terminals can read and do in a
//! browser pane of that workspace, once the person has let it, with
//! `insulr browser`: read the page, list what can be used on it with a ref
//! for each, click and fill those, run a script in it, save a screenshot,
//! and read what the page logged. The person allows it pane by pane from
//! the pane's menu, as the pane holds the workspace's signed-in profile,
//! and the pane's header says so for as long as it lasts.
//!
//! It goes through WebKit's own calls, without a debugging port. Scripts
//! run in a world of their own (`WORLD`), apart from the page's, which
//! keeps the refs from the last snapshot; `eval`'s runs as the page's own
//! scripts do. What the page logs is caught by a script each page starts
//! with while the pane allows agents (`CONSOLE`), and kept for the tab
//! (see `Console`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use serde_json::Value;
use webkit::javascriptcore;
use webkit::prelude::*;

use crate::cli::BrowserVerb;
use crate::data::Key;
use crate::window::Answer;

/// The script world agents' scripts run in.
const WORLD: &str = "insulr-agent";
/// A message handler in `WORLD`, which keeps that world, and so the refs,
/// from one script to the next: WebKit drops a world nothing holds.
const WORLD_HANDLER: &str = "insulrAgent";
/// The message handler the console script posts to.
const HANDLER: &str = "insulrConsole";
/// On a tab's user content manager: what its pages logged, while agents
/// are allowed.
const CONSOLE_KEY: Key<Installed> = Key::new("insulr-console");
/// How many lines of what a tab's pages logged are kept.
const KEPT: usize = 500;
/// How much of a page's text `read` prints.
const LONGEST_TEXT: usize = 200_000;

/// Passes what a page logs, its errors and what it failed to load to
/// Insulr, as well as to its console. It runs as each page starts, and in
/// the page already showing when agents are let in.
const CONSOLE: &str = r#"(() => {
  if (window.__insulrConsole) return;
  window.__insulrConsole = true;
  const shown = (v) => {
    if (typeof v === 'string') return v;
    if (v instanceof Error) return v.stack ? `${v}\n${v.stack}` : String(v);
    try { return JSON.stringify(v) ?? String(v); } catch (e) { return String(v); }
  };
  const post = (level, args) => {
    try {
      window.webkit.messageHandlers.insulrConsole.postMessage({ level, text: args.map(shown).join(' ') });
    } catch (e) {}
  };
  for (const level of ['log', 'info', 'warn', 'error', 'debug']) {
    const original = console[level];
    console[level] = function (...args) {
      post(level, args);
      return original.apply(this, args);
    };
  }
  addEventListener('error', (e) => {
    if (e.target && e.target !== window && (e.target.src || e.target.href)) {
      post('error', [`Couldn't load ${e.target.src || e.target.href}`]);
    } else if (e.error || e.message !== 'Script error.') {
      // One with no more than that comes from elsewhere, and says nothing.
      post('error', [e.error ? shown(e.error) : `${e.message} (${e.filename}:${e.lineno})`]);
    }
  }, true);
  addEventListener('unhandledrejection', (e) => post('error', ['Unhandled rejection: ' + shown(e.reason)]));
})();"#;

/// The page's address, title, selected text and text, as JSON.
const READ: &str = r#"JSON.stringify({
  url: location.href,
  title: document.title,
  selection: String(getSelection() || ''),
  text: (document.body || document.documentElement).innerText,
})"#;

/// Lists what can be used on the page, and the landmarks and headings
/// around it, a line each with its role, its name and a ref, indented
/// under what holds it, as `- button "Save" [ref=e3]`. The refs are kept
/// in this world for `click` and `fill`, until the next snapshot.
const SNAPSHOT: &str = r#"(() => {
  const MOST = 1500;
  const refs = (window.__insulrRefs = new Map());
  const lines = [];
  let more = 0;
  const words = (s) => (s || '').replace(/\s+/g, ' ').trim();
  const clip = (s, n = 80) => (s.length > n ? s.slice(0, n - 1) + '…' : s);
  const quote = (s) => '"' + clip(s).replace(/"/g, '\\"') + '"';
  const ROLES = new Set(['button', 'link', 'textbox', 'searchbox', 'checkbox', 'radio', 'combobox', 'listbox',
    'option', 'slider', 'spinbutton', 'switch', 'tab', 'menuitem', 'menuitemcheckbox', 'menuitemradio',
    'treeitem', 'heading', 'img', 'navigation', 'main', 'banner', 'contentinfo', 'complementary', 'search',
    'form', 'dialog', 'alertdialog', 'alert', 'tablist', 'menu', 'menubar', 'region', 'iframe', 'focusable']);
  const NAMED_BY_TEXT = new Set(['button', 'link', 'heading', 'tab', 'menuitem', 'menuitemcheckbox',
    'menuitemradio', 'option', 'treeitem', 'checkbox', 'radio', 'switch', 'focusable']);
  const implicit = (el) => {
    switch (el.localName) {
      case 'a': return el.hasAttribute('href') ? 'link' : null;
      case 'button': case 'summary': return 'button';
      case 'input': {
        const type = (el.getAttribute('type') || 'text').toLowerCase();
        if (type === 'hidden') return null;
        return { button: 'button', submit: 'button', reset: 'button', image: 'button', checkbox: 'checkbox',
          radio: 'radio', range: 'slider', search: 'searchbox', number: 'spinbutton' }[type] || 'textbox';
      }
      case 'textarea': return 'textbox';
      case 'select': return el.multiple || el.size > 1 ? 'listbox' : 'combobox';
      case 'option': return 'option';
      case 'h1': case 'h2': case 'h3': case 'h4': case 'h5': case 'h6': return 'heading';
      case 'img': return el.getAttribute('alt') ? 'img' : null;
      case 'nav': return 'navigation';
      case 'main': return 'main';
      case 'aside': return 'complementary';
      case 'form': return 'form';
      case 'dialog': return 'dialog';
      case 'iframe': return 'iframe';
    }
    if (el.isContentEditable && !el.parentElement?.isContentEditable) return 'textbox';
    if (el.hasAttribute('onclick') || (el.hasAttribute('tabindex') && el.tabIndex >= 0)) return 'focusable';
    return null;
  };
  const nameOf = (el, role) => {
    const by = el.getAttribute('aria-labelledby');
    if (by) {
      const named = words(by.split(/\s+/).map((id) => el.ownerDocument.getElementById(id)?.textContent || '').join(' '));
      if (named) return named;
    }
    const label = words(el.getAttribute('aria-label'));
    if (label) return label;
    if (el.labels?.length) return words([...el.labels].map((l) => l.innerText || l.textContent).join(' '));
    if (el.localName === 'img') return words(el.alt);
    if (el.localName === 'input' && ['button', 'submit', 'reset'].includes(el.type)) return words(el.value);
    if (el.localName === 'iframe') return words(el.title || el.name);
    if (NAMED_BY_TEXT.has(role)) return words(el.innerText || el.textContent) || words(el.title);
    return words(el.title || el.placeholder);
  };
  const told = (el, role) => {
    const said = [];
    if (role === 'heading') said.push(`level=${el.getAttribute('aria-level') || el.localName.slice(1)}`);
    if (role === 'link') {
      const href = el.getAttribute('href') || '';
      said.push(`href=${clip(href.startsWith('javascript:') ? 'javascript:…' : href, 120)}`);
    }
    if (el.localName === 'input' && el.type === 'password') said.push('password');
    else if (['textbox', 'searchbox', 'combobox', 'spinbutton', 'slider'].includes(role) && 'value' in el && el.value) {
      said.push(`value=${quote(String(el.value))}`);
    } else if (el.isContentEditable && role === 'textbox') {
      const text = words(el.innerText);
      if (text) said.push(`value=${quote(text)}`);
    }
    if (el.checked || el.getAttribute('aria-checked') === 'true') said.push('checked');
    if (el.getAttribute('aria-selected') === 'true' || (role === 'option' && el.selected)) said.push('selected');
    if (el.getAttribute('aria-expanded') === 'true') said.push('expanded');
    if (el.disabled || el.getAttribute('aria-disabled') === 'true') said.push('disabled');
    if (role === 'textbox' && el.placeholder && !said.some((s) => s.startsWith('value='))) {
      said.push(`placeholder=${quote(el.placeholder)}`);
    }
    return said.map((s) => ` [${s}]`).join('');
  };
  const hidden = (el) => {
    if (el.hidden || el.inert || el.getAttribute('aria-hidden') === 'true') return true;
    const style = getComputedStyle(el);
    return style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse';
  };
  const boxed = (el) => {
    const box = el.getBoundingClientRect();
    return box.width > 0 && box.height > 0;
  };
  const walk = (parent, depth) => {
    for (const el of parent.children) {
      if (hidden(el)) continue;
      const role = el.getAttribute('role')?.split(/\s+/)[0] || implicit(el);
      let inner = depth;
      if (role && ROLES.has(role) && role !== 'none' && role !== 'presentation' && boxed(el)) {
        if (lines.length < MOST) {
          const ref = `e${refs.size + 1}`;
          refs.set(ref, el);
          const name = nameOf(el, role);
          lines.push(`${'  '.repeat(depth)}- ${role}${name ? ' ' + quote(name) : ''}${told(el, role)} [ref=${ref}]`);
        } else {
          more += 1;
        }
        inner = depth + 1;
      }
      if (el.shadowRoot) walk(el.shadowRoot, inner);
      if (el.localName === 'iframe') {
        try {
          if (el.contentDocument?.body) walk(el.contentDocument.body, inner);
        } catch (e) {}
      }
      walk(el, inner);
    }
  };
  walk(document.body || document.documentElement, 0);
  if (more) lines.push(`… and ${more} more, past the first ${MOST}`);
  return lines.join('\n');
})()"#;

/// Finds the element a snapshot's ref names, for `CLICK` and `FILL`, or
/// says why there's none.
const FIND: &str = r#"
  const el = window.__insulrRefs?.get(ref);
  if (!el) return { error: `there's no ${ref}: refs come from the page's last snapshot, so take one` };
  if (!el.isConnected) return { error: `${ref} has gone from the page; take a new snapshot` };
  el.scrollIntoView({ block: 'center', inline: 'center' });
"#;

/// Clicks the element `ref` names as a pointer would: pressed, let go,
/// then clicked, at its middle.
const CLICK: &str = r#"
  const box = el.getBoundingClientRect();
  const at = { bubbles: true, cancelable: true, composed: true, view: window, button: 0,
    clientX: box.left + box.width / 2, clientY: box.top + box.height / 2 };
  el.dispatchEvent(new PointerEvent('pointerdown', at));
  el.dispatchEvent(new MouseEvent('mousedown', at));
  if (typeof el.focus === 'function') el.focus();
  el.dispatchEvent(new PointerEvent('pointerup', at));
  el.dispatchEvent(new MouseEvent('mouseup', at));
  el.click();
  return { done: true };
"#;

/// Puts `text` in the element `ref` names, in place of what's there, and
/// tells the page as typing would. Set from this world, the value goes
/// past what a page's framework put on the element, which then sees it
/// change.
const FILL: &str = r#"
  if (typeof el.focus === 'function') el.focus();
  const typed = () => {
    el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType: 'insertText', data: text }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  if (el.localName === 'select') {
    const options = [...el.options];
    const option = options.find((o) => o.value === text || o.label.trim() === text || o.textContent.trim() === text);
    if (!option) return { error: `${ref} has no option ${text}; it has ${options.map((o) => o.label.trim()).join(', ')}` };
    el.value = option.value;
    typed();
    return { done: true };
  }
  if (el.isContentEditable) {
    el.textContent = text;
    typed();
    return { done: true };
  }
  if (el.localName === 'input' && ['checkbox', 'radio', 'button', 'submit', 'reset', 'image', 'file'].includes(el.type)) {
    return { error: `${ref} is a ${el.type}, which takes a click, not text` };
  }
  if (!('value' in el)) return { error: `${ref} isn't something to type in` };
  el.value = text;
  typed();
  return { done: true };
"#;

/// What a tab's pages logged, newest last, while agents are let in.
#[derive(Default)]
struct Console {
    lines: RefCell<VecDeque<String>>,
}

impl Console {
    fn push(&self, line: String) {
        let mut lines = self.lines.borrow_mut();
        if lines.len() == KEPT {
            lines.pop_front();
        }
        lines.push_back(line);
    }
}

/// What `install` added to a tab's user content manager, to take away.
struct Installed {
    console: Rc<Console>,
    handler: glib::SignalHandlerId,
    script: webkit::UserScript,
}

/// Starts catching what `view`'s pages log, from now and in each page it
/// loads, for agents to read with `insulr browser console`. Tabs a page
/// opened share their opener's.
pub fn install(view: &webkit::WebView) {
    let Some(manager) = view.user_content_manager() else { return };
    if CONSOLE_KEY.is_set(&manager) {
        return;
    }
    let console = Rc::new(Console::default());
    manager.register_script_message_handler(HANDLER, None);
    manager.register_script_message_handler(WORLD_HANDLER, Some(WORLD));
    let caught = console.clone();
    let handler = manager.connect_script_message_received(Some(HANDLER), move |_, value| {
        let said: Value = value.to_json(0).and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default();
        let level = said["level"].as_str().unwrap_or("log");
        caught.push(format!("[{level}] {}", said["text"].as_str().unwrap_or_default()));
    });
    let script = webkit::UserScript::new(
        CONSOLE,
        webkit::UserContentInjectedFrames::AllFrames,
        webkit::UserScriptInjectionTime::Start,
        &[],
        &[],
    );
    manager.add_script(&script);
    CONSOLE_KEY.set(&manager, Installed { console, handler, script });
    view.evaluate_javascript(CONSOLE, None, None, None::<&gtk::gio::Cancellable>, |_| {});
}

/// Stops catching what `view`'s pages log, and forgets what they did.
pub fn uninstall(view: &webkit::WebView) {
    let Some(manager) = view.user_content_manager() else { return };
    let Some(installed) = CONSOLE_KEY.take(&manager) else { return };
    manager.disconnect(installed.handler);
    manager.remove_script(&installed.script);
    manager.unregister_script_message_handler(HANDLER, None);
    manager.unregister_script_message_handler(WORLD_HANDLER, Some(WORLD));
}

/// Notes in what `view`'s pages logged that it has loaded another, at
/// `uri`.
pub fn loaded(view: &webkit::WebView, uri: &str) {
    if let Some(console) = console_of(view) {
        console.push(format!("-- {uri}"));
    }
}

fn console_of(view: &webkit::WebView) -> Option<Rc<Console>> {
    let manager = view.user_content_manager()?;
    CONSOLE_KEY.shared(&manager).map(|installed| installed.console.clone())
}

/// Does what `insulr browser` asked, in `view`, the page a pane that lets
/// agents in shows, and answers: files it names are relative to `cwd`.
pub fn run(view: webkit::WebView, verb: BrowserVerb, cwd: PathBuf, answer: Answer) {
    glib::spawn_future_local(async move {
        answer(act(&view, verb, &cwd).await);
    });
}

async fn act(view: &webkit::WebView, verb: BrowserVerb, cwd: &Path) -> Result<String, String> {
    match verb {
        BrowserVerb::Read => {
            let json = in_world(view, READ).await?;
            Ok(read_out(&serde_json::from_str(&json).map_err(|e| e.to_string())?))
        }
        BrowserVerb::Snapshot => {
            let lines = in_world(view, SNAPSHOT).await?;
            Ok(if lines.is_empty() { "Nothing on the page can be used.\n".into() } else { format!("{lines}\n") })
        }
        BrowserVerb::Click(target) => on_ref(view, &target, None, CLICK).await,
        BrowserVerb::Fill(target, text) => on_ref(view, &target, Some(&text), FILL).await,
        BrowserVerb::Eval(script) => {
            let value = eval(view, &script).await?;
            Ok(match value.is_undefined() {
                true => String::new(),
                false => {
                    format!("{}\n", value.to_json(2).map(|j| j.to_string()).unwrap_or_else(|| value.to_str().into()))
                }
            })
        }
        BrowserVerb::Screenshot { file, full } => {
            let region = if full { webkit::SnapshotRegion::FullDocument } else { webkit::SnapshotRegion::Visible };
            let texture = view
                .snapshot_future(region, webkit::SnapshotOptions::NONE)
                .await
                .map_err(|e| format!("couldn't take a screenshot: {}", e.message()))?;
            let path = match file {
                Some(file) => cwd.join(file),
                None => screenshot_path().ok_or("there's nowhere to save a screenshot")?,
            };
            save_png(&texture, &path)?;
            Ok(format!("{}\n", path.display()))
        }
        BrowserVerb::Console { clear } => {
            let console = console_of(view).ok_or("the pane hasn't caught what its pages log")?;
            let text: String = console.lines.borrow().iter().map(|line| format!("{line}\n")).collect();
            if clear {
                console.lines.borrow_mut().clear();
            }
            Ok(text)
        }
    }
}

/// Runs `script` in the agents' world of `view`'s page, for the string it
/// gives.
async fn in_world(view: &webkit::WebView, script: &str) -> Result<String, String> {
    let value = view
        .evaluate_javascript_future(script, Some(WORLD), Some("insulr-agent:"))
        .await
        .map_err(|e| format!("the page didn't answer: {}", e.message()))?;
    Ok(if value.is_string() { value.to_str().to_string() } else { String::new() })
}

/// Runs `body` on the element `target` names, a ref from the last
/// snapshot, with `text` for it.
async fn on_ref(view: &webkit::WebView, target: &str, text: Option<&str>, body: &str) -> Result<String, String> {
    let quoted = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let script = format!(
        "JSON.stringify(((ref, text) => {{{FIND}{body}}})({}, {}))",
        quoted(target),
        quoted(text.unwrap_or_default())
    );
    let said: Value = serde_json::from_str(&in_world(view, &script).await?).unwrap_or_default();
    match said["error"].as_str() {
        Some(error) => Err(error.to_string()),
        None => Ok(String::new()),
    }
}

/// Runs `script` as the page's own scripts run, waiting for what it gives
/// back when that's a promise: as an expression, which can `await`, when
/// it reads as one, else as statements, which give back what they
/// `return`. Which it is, is found by compiling it, without running it.
async fn eval(view: &webkit::WebView, script: &str) -> Result<javascriptcore::Value, String> {
    let expression = format!("return (\n{}\n);", script.trim().trim_end_matches(';'));
    let check = format!(
        "(() => {{ try {{ new (async () => {{}}).constructor({}); return true; }} catch (e) {{ return !(e instanceof \
         SyntaxError); }} }})()",
        serde_json::to_string(&expression).unwrap_or_default()
    );
    let is_expression = view
        .evaluate_javascript_future(&check, Some(WORLD), None)
        .await
        .map(|value| value.to_boolean())
        .unwrap_or(true);
    let body = if is_expression { expression } else { script.to_string() };
    view.call_async_javascript_function_future(&body, None, None, Some("insulr-agent:eval"))
        .await
        .map_err(|e| format!("the script failed: {}", e.message()))
}

/// What `read` prints of what `READ` gave.
fn read_out(page: &Value) -> String {
    let field = |name: &str| page[name].as_str().unwrap_or_default();
    let mut text = field("text").trim().to_string();
    if text.len() > LONGEST_TEXT {
        let cut = (0..=LONGEST_TEXT).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
        text.truncate(cut);
        text.push_str(&format!("\n… (the rest is past the first {LONGEST_TEXT} bytes)"));
    }
    let mut out = format!("URL: {}\nTitle: {}\n", field("url"), field("title"));
    let selected = field("selection").trim();
    if !selected.is_empty() {
        out.push_str(&format!("Selected: {selected}\n"));
    }
    out.push_str(&format!("\n{text}\n"));
    out
}

/// Where a screenshot without a file named goes: Insulr's runtime
/// directory, which only you can reach.
pub(crate) fn screenshot_path() -> Option<PathBuf> {
    let dir = insulr_core::paths::private_runtime_dir().ok()?.join("screenshots");
    std::fs::create_dir_all(&dir).ok()?;
    let now = glib::DateTime::now_local().ok()?.format("%Y%m%d-%H%M%S").ok()?;
    let mut path = dir.join(format!("{now}.png"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("{now}-{n}.png"));
    }
    Some(path)
}

fn save_png(texture: &gdk::Texture, path: &Path) -> Result<(), String> {
    texture.save_to_png(path).map_err(|e| format!("couldn't save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_page_says_where_it_is_first() {
        let page =
            serde_json::json!({ "url": "http://localhost:5173/", "title": "App", "selection": " ", "text": "Hi\n" });
        assert_eq!(read_out(&page), "URL: http://localhost:5173/\nTitle: App\n\nHi\n");
        let chosen = serde_json::json!({ "url": "u", "title": "t", "selection": "this", "text": "" });
        assert!(read_out(&chosen).contains("Selected: this\n"));
        let long = serde_json::json!({ "url": "u", "title": "t", "text": "é".repeat(LONGEST_TEXT) });
        assert!(read_out(&long).ends_with(&format!("past the first {LONGEST_TEXT} bytes)\n")));
    }
}
