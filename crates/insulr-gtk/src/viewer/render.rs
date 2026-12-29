//! Markdown to HTML as GitHub renders it, without the network: comrak (a
//! port of cmark-gfm, GitHub's parser) with GitHub's extensions, raw HTML cut
//! down to what GitHub allows, and code highlighted into GitHub's `pl-`
//! classes, which github-markdown-css colors. Mermaid diagrams, math, alert
//! icons and copy buttons are added in the page by `page.js`.

use std::collections::HashMap;
use std::fmt::{self, Write};
use std::path::Path;
use std::sync::LazyLock;

use comrak::adapters::SyntaxHighlighterAdapter;
use syntect::easy::ScopeRegionIterator;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

const LIGHT_CSS: &str = include_str!("../../vendor/github-markdown-css/github-markdown-light.css");
const DARK_CSS: &str = include_str!("../../vendor/github-markdown-css/github-markdown-dark.css");
const PAGE_CSS: &str = include_str!("page.css");

/// The page backgrounds github-markdown-css gives `.markdown-body`, for the
/// rest of the page and the view before it has loaded.
pub const LIGHT_BACKGROUND: &str = "#ffffff";
pub const DARK_BACKGROUND: &str = "#0d1117";

/// Files shown rendered rather than as source.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["md", "markdown", "mdown", "mkd", "mkdn"].iter().any(|m| e.eq_ignore_ascii_case(m)))
}

/// `text` as GitHub renders a Markdown file.
pub fn markdown(text: &str) -> String {
    let mut options = comrak::Options::default();
    let extension = &mut options.extension;
    extension.strikethrough = true;
    extension.table = true;
    extension.autolink = true;
    extension.tasklist = true;
    extension.footnotes = true;
    extension.alerts = true;
    extension.math_dollars = true;
    extension.math_code = true;
    extension.shortcodes = true;
    extension.header_id_prefix = Some(String::new());
    // GitHub shows front matter as a table; leaving it out beats showing it
    // as a paragraph.
    extension.front_matter_delimiter = Some("---".into());
    options.render.r#unsafe = true;
    options.render.github_pre_lang = true;
    options.render.tasklist_classes = true;
    options.render.gfm_quirks = true;
    // Blocks carry the lines of the file they come from, for `page.js` to
    // go to a line.
    options.render.sourcepos = true;
    let mut plugins = comrak::options::Plugins::default();
    plugins.render.codefence_syntax_highlighter = Some(&Highlighter);
    sanitize(&comrak::markdown_to_html_with_plugins(text, &options, &plugins))
}

/// A file's text as GitHub shows its source: highlighted by its name, with
/// each line in a span of its own for `page.css` to number and `page.js` to
/// go to. It comes already in the box `page.js` gives code for its copy
/// button: moving a long file into one would lay the page out again.
pub fn source(path: &Path, text: &str) -> String {
    // A carriage return that highlighting parts from its line feed would
    // show as a line break of its own.
    let text = &text.replace("\r\n", "\n");
    let set = syntaxes();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let syntax = path
        .extension()
        .and_then(|e| e.to_str())
        .and_then(|e| set.find_syntax_by_extension(e))
        .or_else(|| set.find_syntax_by_extension(name));
    let code = match syntax {
        Some(syntax) => highlight_with(set, syntax, text),
        None => escape(text),
    };
    let (code, count) = lines(&code);
    let digits = count.max(1).to_string().len();
    format!(
        "<div class=\"insulr-code\"><pre class=\"insulr-source\" role=\"none\" style=\"--insulr-digits: {digits}\"><code role=\"none\">{code}</code></pre></div>"
    )
}

/// `code`, highlighted or escaped, with each line, its newline included, in
/// a span of class `insulr-line` that has its number in `data-n`, and how
/// many lines it has. Each is a paragraph to a screen reader: with all of
/// them one text, Orca reads a line that wraps over and over. Highlighting
/// spans that run past the end of a line are closed with it and opened again
/// on the next, so the lines nest. (CSS counters would number them without
/// the attribute, but WebKit takes minutes to lay out a long file numbered
/// that way.)
fn lines(code: &str) -> (String, usize) {
    let mut out = String::with_capacity(code.len() + code.len() / 4);
    let mut open: Vec<&str> = Vec::new();
    let mut in_line = false;
    let mut count = 0;
    let mut rest = code;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("</span>") {
            open.pop();
            // Closed already when the line before ended.
            if in_line {
                out.push_str("</span>");
            }
            rest = after;
            continue;
        }
        if !in_line {
            count += 1;
            let _ = write!(out, "<span class=\"insulr-line\" role=\"paragraph\" data-n=\"{count}\">");
            out.extend(open.iter().copied());
            in_line = true;
        }
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |i| i + 1);
            out.push_str(&rest[..end]);
            open.push(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let end = match rest.find(['<', '\n']) {
            Some(i) if rest.as_bytes()[i] == b'\n' => i + 1,
            Some(i) => i,
            None => rest.len(),
        };
        out.push_str(&rest[..end]);
        if rest[..end].ends_with('\n') {
            out.push_str(&"</span>".repeat(open.len() + 1));
            in_line = false;
        }
        rest = &rest[end..];
    }
    if in_line {
        out.push_str(&"</span>".repeat(open.len() + 1));
    }
    (out, count)
}

/// How a page lays out its body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// A `.markdown-body` article in GitHub's stylesheet.
    Article,
    /// One as wide as what it holds, such as a table (see `table`).
    Wide,
    /// An image, video or audio file filling the page (see `media`).
    Media,
}

/// The page for `body` in the theme's colors.
pub fn page(title: &str, body: &str, dark: bool, layout: Layout) -> String {
    let (css, background, mode) =
        if dark { (DARK_CSS, DARK_BACKGROUND, "dark") } else { (LIGHT_CSS, LIGHT_BACKGROUND, "light") };
    let (class, css, open, close) = match layout {
        Layout::Article => ("", css, "<article class=\"markdown-body\">", "</article>"),
        Layout::Wide => ("", css, "<article class=\"markdown-body insulr-wide\">", "</article>"),
        Layout::Media => (" class=\"insulr-media-page\"", "", "<main class=\"insulr-media\">", "</main>"),
    };
    format!(
        "<!doctype html><html data-color-mode=\"{mode}\"{class}><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title><style>{css}</style><style>html{{background-color:{background}}}{PAGE_CSS}</style>\
         </head><body>{open}{body}{close}</body></html>",
        title = escape(title)
    )
}

/// `text` set apart from the page, for what went wrong.
pub fn notice(text: &str) -> String {
    format!("<p class=\"insulr-notice\">{}</p>", escape(text))
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// Raw HTML as GitHub lets it through: no scripts, styles, forms or frames,
/// and only the classes the renderer gives its own markup. The view runs no
/// scripts from the page either way (see `viewer::new_view`).
fn sanitize(html: &str) -> String {
    let mut cleaner = ammonia::Builder::default();
    cleaner
        .add_tags(["input", "section", "picture", "source"])
        .add_tag_attributes("input", ["type", "checked", "disabled"])
        .add_tag_attributes("source", ["srcset", "media", "type", "sizes"])
        .add_tag_attributes("img", ["loading"])
        .add_tag_attributes("details", ["open"])
        .add_generic_attributes(["id", "align", "dir", "aria-label", "aria-hidden"])
        .add_generic_attribute_prefixes(["data-"])
        .add_allowed_classes(
            "div",
            [
                "markdown-alert",
                "markdown-alert-note",
                "markdown-alert-tip",
                "markdown-alert-important",
                "markdown-alert-warning",
                "markdown-alert-caution",
            ],
        )
        .add_allowed_classes("p", ["markdown-alert-title"])
        .add_allowed_classes("ul", ["contains-task-list"])
        .add_allowed_classes("ol", ["contains-task-list"])
        .add_allowed_classes("li", ["task-list-item"])
        .add_allowed_classes("input", ["task-list-item-checkbox"])
        .add_allowed_classes("a", ["anchor", "footnote-backref"])
        .add_allowed_classes("sup", ["footnote-ref"])
        .add_allowed_classes("section", ["footnotes"])
        .add_allowed_classes("span", HIGHLIGHT_CLASSES.iter().copied());
    cleaner.clean(html).to_string()
}

/// Code blocks as GitHub highlights them (see `highlight`).
struct Highlighter;

impl SyntaxHighlighterAdapter for Highlighter {
    fn write_highlighted(&self, output: &mut dyn Write, lang: Option<&str>, code: &str) -> fmt::Result {
        output.write_str(&highlight(lang.unwrap_or_default(), code))
    }

    /// `lang` first, then the rest by name, as the map has no order.
    fn write_pre_tag(
        &self,
        output: &mut dyn Write,
        attributes: HashMap<&'static str, std::borrow::Cow<'_, str>>,
    ) -> fmt::Result {
        let mut attributes: Vec<_> = attributes.into_iter().collect();
        attributes.sort_by_key(|(name, _)| (*name != "lang", *name));
        comrak::html::write_opening_tag(output, "pre", attributes)
    }

    fn write_code_tag(
        &self,
        output: &mut dyn Write,
        attributes: HashMap<&'static str, std::borrow::Cow<'_, str>>,
    ) -> fmt::Result {
        comrak::html::write_opening_tag(output, "code", attributes)
    }
}

/// bat's syntaxes, which add TypeScript, TOML, Dockerfile and others to
/// Sublime Text's. Loading them takes a moment, so only once.
fn syntaxes() -> &'static SyntaxSet {
    static SET: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
    &SET
}

/// The syntax a code block's language names, by extension or name, with
/// the names GitHub takes that neither covers.
fn syntax_for<'a>(set: &'a SyntaxSet, lang: &str) -> Option<&'a SyntaxReference> {
    let lang = lang.trim().to_ascii_lowercase();
    let token = match lang.as_str() {
        "" | "text" | "txt" | "plain" | "plaintext" | "mermaid" | "math" => return None,
        "shell" | "console" | "shell-session" | "zsh" | "sh" => "bash",
        "jsonc" | "json5" => "json",
        "docker" => "dockerfile",
        "make" => "makefile",
        "golang" => "go",
        "rust" => "rs",
        "python" | "py3" => "py",
        "javascript" | "node" => "js",
        "typescript" => "ts",
        other => other,
    };
    set.find_syntax_by_token(token)
}

/// `code` with each token in a span of the `pl-` class GitHub gives its
/// TextMate scope (see `SCOPE_CLASSES`), nested as the scopes are; plain
/// escaped text in a language there's no syntax for.
pub fn highlight(lang: &str, code: &str) -> String {
    let set = syntaxes();
    match syntax_for(set, lang) {
        Some(syntax) => highlight_with(set, syntax, code),
        None => escape(code),
    }
}

fn highlight_with(set: &SyntaxSet, syntax: &SyntaxReference, code: &str) -> String {
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut classes: HashMap<Scope, Option<&'static str>> = HashMap::new();
    let mut open: Vec<&'static str> = Vec::new();
    let mut out = String::with_capacity(code.len() * 2);
    for line in LinesWithEndings::from(code) {
        let Ok(ops) = state.parse_line(line, set) else { return escape(code) };
        for (text, op) in ScopeRegionIterator::new(&ops, line) {
            if stack.apply(op).is_err() {
                return escape(code);
            }
            if text.is_empty() {
                continue;
            }
            let wanted: Vec<&'static str> = stack
                .as_slice()
                .iter()
                .filter_map(|scope| *classes.entry(*scope).or_insert_with(|| class_for(&scope.build_string())))
                .collect();
            let kept = open.iter().zip(&wanted).take_while(|(a, b)| a == b).count();
            for _ in kept..open.len() {
                out.push_str("</span>");
            }
            open.truncate(kept);
            for class in &wanted[kept..] {
                let _ = write!(out, "<span class=\"{class}\">");
                open.push(class);
            }
            out.push_str(&escape(text));
        }
    }
    for _ in &open {
        out.push_str("</span>");
    }
    out
}

/// The class of the longest selector in `SCOPE_CLASSES` that `scope` starts
/// with, as TextMate themes pick their rules.
fn class_for(scope: &str) -> Option<&'static str> {
    static TABLE: LazyLock<HashMap<&'static str, &'static str>> =
        LazyLock::new(|| SCOPE_CLASSES.iter().copied().collect());
    let mut selector = scope;
    loop {
        if let Some(class) = TABLE.get(selector) {
            return Some(class);
        }
        selector = &selector[..selector.rfind('.')?];
    }
}

/// GitHub's TextMate scopes and the `pl-` ("pretty lights") classes it
/// colors them with, from starry-night's `lib/theme.js` (see
/// `vendor/README.md`), without the scopes only GitHub's own grammars have.
const SCOPE_CLASSES: &[(&str, &str)] = &[
    ("brackethighlighter.angle", "pl-ba"),
    ("brackethighlighter.curly", "pl-ba"),
    ("brackethighlighter.quote", "pl-ba"),
    ("brackethighlighter.round", "pl-ba"),
    ("brackethighlighter.square", "pl-ba"),
    ("brackethighlighter.tag", "pl-ba"),
    ("brackethighlighter.unmatched", "pl-bu"),
    ("carriage-return", "pl-c2"),
    ("comment", "pl-c"),
    ("constant", "pl-c1"),
    ("constant.character.escape", "pl-cce"),
    ("constant.other.reference.link", "pl-corl"),
    ("entity", "pl-e"),
    ("entity.name", "pl-en"),
    ("entity.name.constant", "pl-c1"),
    ("entity.name.tag", "pl-ent"),
    ("invalid.broken", "pl-bu"),
    ("invalid.deprecated", "pl-bu"),
    ("invalid.illegal", "pl-ii"),
    ("invalid.unimplemented", "pl-bu"),
    ("keyword", "pl-k"),
    ("keyword.operator.symbol", "pl-kos"),
    ("keyword.other.mark", "pl-kos"),
    ("markup.bold", "pl-mb"),
    ("markup.changed", "pl-mc"),
    ("markup.deleted", "pl-md"),
    ("markup.heading", "pl-mh"),
    ("markup.ignored", "pl-mi2"),
    ("markup.inserted", "pl-mi1"),
    ("markup.italic", "pl-mi"),
    ("markup.list", "pl-ml"),
    ("markup.quote", "pl-ent"),
    ("markup.raw", "pl-c1"),
    ("markup.untracked", "pl-mi2"),
    ("message.error", "pl-bu"),
    ("meta.diff.header", "pl-c1"),
    ("meta.diff.header.from-file", "pl-md"),
    ("meta.diff.header.to-file", "pl-mi1"),
    ("meta.diff.range", "pl-mdr"),
    ("meta.module-reference", "pl-c1"),
    ("meta.output", "pl-c1"),
    ("meta.property-name", "pl-c1"),
    ("meta.separator", "pl-ms"),
    ("punctuation.definition.changed", "pl-mc"),
    ("punctuation.definition.comment", "pl-c"),
    ("punctuation.definition.deleted", "pl-md"),
    ("punctuation.definition.inserted", "pl-mi1"),
    ("punctuation.definition.string", "pl-pds"),
    ("punctuation.section.embedded", "pl-pse"),
    ("source.regexp", "pl-pds"),
    ("source.ruby.embedded", "pl-sre"),
    ("storage", "pl-k"),
    ("storage.modifier.import", "pl-smi"),
    ("storage.modifier.package", "pl-smi"),
    ("storage.type", "pl-k"),
    ("storage.type.java", "pl-smi"),
    ("string", "pl-s"),
    ("string.comment", "pl-c"),
    ("string.other.link", "pl-corl"),
    ("string.regexp", "pl-sr"),
    ("string.regexp.arbitrary-repitition", "pl-sra"),
    ("string.regexp.character-class", "pl-pds"),
    ("string.unquoted.import.ada", "pl-kos"),
    ("sublimelinter.gutter-mark", "pl-sg"),
    ("sublimelinter.mark.error", "pl-bu"),
    ("sublimelinter.mark.warning", "pl-smw"),
    ("support", "pl-c1"),
    ("support.constant", "pl-c1"),
    ("support.variable", "pl-c1"),
    ("variable", "pl-v"),
    ("variable.language", "pl-c1"),
    ("variable.other", "pl-smi"),
    ("variable.other.constant", "pl-c1"),
    ("variable.parameter.function", "pl-smi"),
];

/// Every class in `SCOPE_CLASSES`, which the sanitizer keeps on spans.
const HIGHLIGHT_CLASSES: &[&str] = &[
    "pl-ba", "pl-bu", "pl-c", "pl-c1", "pl-c2", "pl-cce", "pl-corl", "pl-e", "pl-en", "pl-ent", "pl-ii", "pl-k",
    "pl-kos", "pl-mb", "pl-mc", "pl-md", "pl-mdr", "pl-mh", "pl-mi", "pl-mi1", "pl-mi2", "pl-ml", "pl-ms", "pl-pds",
    "pl-pse", "pl-s", "pl-smi", "pl-smw", "pl-sg", "pl-sr", "pl-sra", "pl-sre", "pl-v",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_survives_sanitizing() {
        for (_, class) in SCOPE_CLASSES {
            assert!(HIGHLIGHT_CLASSES.contains(class), "{class}");
        }
    }

    #[test]
    fn longest_selector_wins() {
        assert_eq!(class_for("keyword.control.rust"), Some("pl-k"));
        assert_eq!(class_for("entity.name.function.rust"), Some("pl-en"));
        assert_eq!(class_for("entity.name.tag.html"), Some("pl-ent"));
        assert_eq!(class_for("entity.other.attribute-name"), Some("pl-e"));
        assert_eq!(class_for("source.rust"), None);
        assert_eq!(class_for("meta.diff.header.from-file"), Some("pl-md"));
    }

    #[test]
    fn code_gets_github_classes() {
        let html = markdown("```rust\nfn main() { let s = \"hi\"; }\n```\n");
        assert!(html.contains("<pre lang=\"rust\" data-sourcepos=\"1:1-3:3\"><code>"), "{html}");
        assert!(html.contains("<span class=\"pl-k\">fn</span>"), "{html}");
        assert!(html.contains("<span class=\"pl-en\">main</span>"), "{html}");
        assert!(html.contains("<span class=\"pl-s\"><span class=\"pl-pds\">\"</span>hi"), "{html}");
        // Languages without a syntax stay plain, for page.js to find.
        let html = markdown("```mermaid\ngraph TD; A-->B;\n```\n");
        assert!(
            html.contains("<pre lang=\"mermaid\" data-sourcepos=\"1:1-3:3\"><code>graph TD; A--&gt;B;\n</code></pre>"),
            "{html}"
        );
    }

    #[test]
    fn github_extensions() {
        let html = markdown(
            "# Hello *world*\n\n> [!WARNING]\n> Careful.\n\n- [x] done\n- [ ] not\n\n~~gone~~ :tada: \
             https://example.com\n\nA note[^1] and $x^2$.\n\n[^1]: The note.\n",
        );
        assert!(html.contains("<h1 id=\"hello-world\" data-sourcepos=\"1:1-1:15\">"), "{html}");
        assert!(html.contains("class=\"anchor\""), "{html}");
        assert!(
            html.contains("<div class=\"markdown-alert markdown-alert-warning\" data-sourcepos=\"3:1-4:10\">"),
            "{html}"
        );
        assert!(html.contains("<p class=\"markdown-alert-title\">Warning</p>"), "{html}");
        assert!(html.contains("<ul class=\"contains-task-list\" data-sourcepos=\"6:1-7:9\">"), "{html}");
        assert!(html.contains("class=\"task-list-item-checkbox\""), "{html}");
        assert!(html.contains(">gone</del>"), "{html}");
        assert!(html.contains("🎉"), "{html}");
        assert!(html.contains("href=\"https://example.com\""), "{html}");
        assert!(html.contains("class=\"footnotes\" data-footnotes"), "{html}");
        assert!(html.contains("<span data-math-style=\"inline\" data-sourcepos=\"11:16-11:20\">x^2</span>"), "{html}");
    }

    #[test]
    fn raw_html_as_github_allows() {
        let html = markdown(
            "<p align=\"center\"><img src=\"logo.png\" width=\"80\" onerror=\"alert(1)\"></p>\n\n\
             <details><summary>More</summary>\n\nHidden\n</details>\n\n\
             <details open><summary>Less</summary>\n\nShown\n</details>\n\n\
             <script>alert(1)</script><style>body{}</style><iframe src=\"x\"></iframe>\n\n\
             <span class=\"pl-k\" style=\"color:red\">k</span> <b class=\"evil\">b</b> \
             <a href=\"javascript:alert(1)\">j</a>\n\n\
             <picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png\"><img src=\"light.png\"></picture>\n",
        );
        assert!(html.contains("<p align=\"center\"><img src=\"logo.png\" width=\"80\">"), "{html}");
        assert!(html.contains("<details><summary>More</summary>"), "{html}");
        assert!(html.contains("<details open=\"\"><summary>Less</summary>"), "{html}");
        assert!(!html.contains("script") && !html.contains("alert") && !html.contains("iframe"), "{html}");
        assert!(!html.contains("style") && !html.contains("evil"), "{html}");
        assert!(html.contains("<span class=\"pl-k\">k</span>"), "{html}");
        assert!(html.contains("<source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png\">"), "{html}");
    }

    #[test]
    fn source_by_file_name() {
        let html = source(Path::new("Cargo.toml"), "[package]\nname = \"x\"\n");
        assert!(html.contains("pl-"), "{html}");
        let html = source(Path::new("a.csv"), "a,b\r\nc,d\r\n");
        assert!(!html.contains('\r') && html.contains("data-n=\"2\""), "{html}");
        let html = source(Path::new("notes.unknown"), "<b>\n");
        assert_eq!(
            html,
            "<div class=\"insulr-code\"><pre class=\"insulr-source\" role=\"none\" style=\"--insulr-digits: 1\"><code role=\"none\">\
             <span class=\"insulr-line\" role=\"paragraph\" data-n=\"1\">&lt;b&gt;\n</span></code></pre></div>"
        );
    }

    #[test]
    fn source_lines_nest() {
        let (html, count) = lines("<span class=\"pl-c\">/* a\n\nb */</span>\n<span class=\"pl-k\">fn</span> x");
        assert_eq!(count, 4);
        assert_eq!(
            html,
            "<span class=\"insulr-line\" role=\"paragraph\" data-n=\"1\"><span class=\"pl-c\">/* a\n</span></span>\
             <span class=\"insulr-line\" role=\"paragraph\" data-n=\"2\"><span class=\"pl-c\">\n</span></span>\
             <span class=\"insulr-line\" role=\"paragraph\" data-n=\"3\"><span class=\"pl-c\">b */</span>\n</span>\
             <span class=\"insulr-line\" role=\"paragraph\" data-n=\"4\"><span class=\"pl-k\">fn</span> x</span>"
        );
        assert_eq!(lines(""), (String::new(), 0));
        let html = source(Path::new("long.txt"), &"x\n".repeat(120));
        assert!(html.contains("<pre class=\"insulr-source\" role=\"none\" style=\"--insulr-digits: 3\">"), "{html}");
        assert!(
            html.contains("<span class=\"insulr-line\" role=\"paragraph\" data-n=\"120\">x\n</span></code>"),
            "{html}"
        );
        assert_eq!(html.matches("\">x\n</span>").count(), 120, "{html}");
    }
}
