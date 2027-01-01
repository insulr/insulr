//! How `insulr` prints a list or JSON. A script, reading a pipe or a file,
//! gets what the reference describes: a line for each row with tabs between
//! its fields, and JSON as compact as it comes. A person at a terminal gets
//! a heading over each column and the columns lined up, as `docker ps`
//! prints them, and JSON indented and colored.

use std::io::{self, IsTerminal as _, Write as _};

use serde::{Deserialize, Serialize};
use serde_json::ser::{Formatter, PrettyFormatter};
use unicode_width::UnicodeWidthStr as _;

use crate::signals::{self, Signal};

/// The spaces between two columns that are lined up.
const GAP: usize = 3;

/// Writes `text` to this process's standard output.
pub fn out(text: &str) {
    let mut out = io::stdout().lock();
    if let Err(e) = out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        unwritten(&e);
    }
}

/// Ends this process when what it prints can't be written, as on a full
/// disk: what it was asked for may have been done by then, so it says only
/// that. One whose reader has gone ends quietly, as `SIGPIPE` has it.
pub fn unwritten(e: &io::Error) -> ! {
    if e.kind() == io::ErrorKind::BrokenPipe {
        signals::end_by(Signal::PIPE.as_raw());
    }
    let _ = writeln!(io::stderr(), "insulr: couldn't write its output: {e}");
    std::process::exit(1)
}

/// Where `insulr`'s standard output goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stdout {
    /// A pipe or a file, which a script reads.
    #[default]
    Piped,
    /// A terminal that's sent no color, as `NO_COLOR` or a `TERM` of
    /// `dumb` asks.
    Terminal,
    /// A terminal.
    Color,
}

impl Stdout {
    /// This process's.
    pub fn here() -> Stdout {
        if !std::io::stdout().is_terminal() {
            return Stdout::Piped;
        }
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
            || std::env::var("TERM").is_ok_and(|term| term == "dumb");
        if no_color { Stdout::Terminal } else { Stdout::Color }
    }

    pub fn is_piped(&self) -> bool {
        *self == Stdout::Piped
    }

    /// `value` as JSON, ending in a newline. What's printed is made of
    /// maps keyed by strings, which can't fail to be JSON.
    pub fn json(self, value: &(impl Serialize + ?Sized)) -> String {
        let mut out = match self {
            Stdout::Piped => serde_json::to_vec(value),
            Stdout::Terminal => serde_json::to_vec_pretty(value),
            Stdout::Color => {
                let mut out = Vec::new();
                let colored = Colored { pretty: PrettyFormatter::new(), key: false };
                value.serialize(&mut serde_json::Serializer::with_formatter(&mut out, colored)).map(|()| out)
            }
        }
        .unwrap_or_default();
        out.push(b'\n');
        String::from_utf8(out).unwrap_or_default()
    }

    /// The rows of `table`, and for a person its headings first.
    pub fn table(self, table: &Table) -> String {
        if self.is_piped() {
            return table.rows.iter().map(|row| format!("{}\n", row.join("\t"))).collect();
        }
        let shown = |field: &str| field.replace(|c: char| c.is_control(), " ");
        let lines: Vec<Vec<String>> = std::iter::once(table.headings.iter().map(|h| h.to_string()).collect())
            .chain(table.rows.iter().map(|row| row.iter().map(|field| shown(field)).collect()))
            .collect();
        let mut widths = vec![0; table.headings.len()];
        for line in &lines {
            for (width, field) in widths.iter_mut().zip(line) {
                *width = (*width).max(field.width());
            }
        }
        let mut out = String::new();
        for line in &lines {
            let mut text = String::new();
            for (i, field) in line.iter().enumerate() {
                text.push_str(field);
                if i + 1 < line.len() {
                    let short = widths.get(i).map_or(0, |width| width - field.width());
                    text.extend(std::iter::repeat_n(' ', short + GAP));
                }
            }
            out.push_str(text.trim_end());
            out.push('\n');
        }
        out
    }
}

/// Rows of fields under a heading for each.
#[derive(Debug, Clone, Default)]
pub struct Table {
    headings: Vec<&'static str>,
    rows: Vec<Vec<String>>,
}

impl Table {
    pub fn new(headings: &[&'static str]) -> Table {
        Table { headings: headings.to_vec(), rows: Vec::new() }
    }

    /// Adds a row, a field for each heading.
    pub fn row<S: Into<String>>(&mut self, fields: impl IntoIterator<Item = S>) {
        let row: Vec<String> = fields.into_iter().map(Into::into).collect();
        debug_assert_eq!(row.len(), self.headings.len(), "a field for each heading");
        self.rows.push(row);
    }
}

/// Writes JSON indented, as `serde_json::to_string_pretty` does, and in
/// color.
struct Colored<'a> {
    pretty: PrettyFormatter<'a>,
    /// Writing an object's key.
    key: bool,
}

impl Colored<'_> {
    const KEY: &'static [u8] = b"\x1b[1;34m";
    const STRING: &'static [u8] = b"\x1b[32m";
    const NUMBER: &'static [u8] = b"\x1b[36m";
    const BOOL: &'static [u8] = b"\x1b[33m";
    const NULL: &'static [u8] = b"\x1b[90m";
    const RESET: &'static [u8] = b"\x1b[0m";

    /// Writes what `write` does in color `sgr`, unless it's in a key, as a
    /// number that keys a map is.
    fn paint<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        sgr: &[u8],
        write: impl FnOnce(&mut PrettyFormatter, &mut W) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.key {
            return write(&mut self.pretty, writer);
        }
        writer.write_all(sgr)?;
        write(&mut self.pretty, writer)?;
        writer.write_all(Self::RESET)
    }
}

macro_rules! numbers {
    ($($name:ident: $type:ty),*) => {$(
        fn $name<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: $type) -> io::Result<()> {
            self.paint(writer, Self::NUMBER, |pretty, writer| pretty.$name(writer, value))
        }
    )*};
}

macro_rules! layout {
    ($($name:ident$(($first:ident))?),*) => {$(
        fn $name<W: ?Sized + io::Write>(&mut self, writer: &mut W $(, $first: bool)?) -> io::Result<()> {
            self.pretty.$name(writer $(, $first)?)
        }
    )*};
}

impl Formatter for Colored<'_> {
    numbers!(
        write_i8: i8, write_i16: i16, write_i32: i32, write_i64: i64, write_i128: i128,
        write_u8: u8, write_u16: u16, write_u32: u32, write_u64: u64, write_u128: u128,
        write_f32: f32, write_f64: f64, write_number_str: &str
    );
    layout!(
        begin_array,
        end_array,
        begin_array_value(first),
        end_array_value,
        begin_object,
        end_object,
        begin_object_value,
        end_object_value
    );

    fn write_null<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.paint(writer, Self::NULL, |pretty, writer| pretty.write_null(writer))
    }

    fn write_bool<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: bool) -> io::Result<()> {
        self.paint(writer, Self::BOOL, |pretty, writer| pretty.write_bool(writer, value))
    }

    fn begin_string<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        writer.write_all(if self.key { Self::KEY } else { Self::STRING })?;
        writer.write_all(b"\"")
    }

    fn end_string<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        writer.write_all(b"\"")?;
        writer.write_all(Self::RESET)
    }

    fn begin_object_key<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        self.key = true;
        self.pretty.begin_object_key(writer, first)
    }

    fn end_object_key<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.key = false;
        self.pretty.end_object_key(writer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn json_is_compact_for_scripts_and_indented_for_people() {
        let value = json!({ "pane": 4, "title": "vim \u{1b}x", "agent": null, "tabs": [], "on": [true, {}] });
        assert_eq!(Stdout::Piped.json(&value), format!("{value}\n"));
        assert_eq!(Stdout::Terminal.json(&value), serde_json::to_string_pretty(&value).unwrap() + "\n");
        let colored = Stdout::Color.json(&json!({ "a": ["b", 1, false, null] }));
        assert_eq!(
            colored,
            "{\n  \x1b[1;34m\"a\"\x1b[0m: [\n    \x1b[32m\"b\"\x1b[0m,\n    \x1b[36m1\x1b[0m,\n    \
             \x1b[33mfalse\x1b[0m,\n    \x1b[90mnull\x1b[0m\n  ]\n}\n"
        );
        // what a string holds can't reach the terminal as an escape
        assert!(!Stdout::Color.json(&json!("\u{1b}[2J")).contains("\u{1b}[2J"));
        // a struct's fields keep their order, and a map's numbers as keys are keys
        #[derive(Serialize)]
        struct Event {
            seq: u64,
            kind: &'static str,
            panes: std::collections::BTreeMap<u32, bool>,
        }
        let event = Event { seq: 3, kind: "a", panes: [(7, true)].into() };
        assert_eq!(Stdout::Piped.json(&event), "{\"seq\":3,\"kind\":\"a\",\"panes\":{\"7\":true}}\n");
        assert_eq!(
            Stdout::Color.json(&event),
            "{\n  \x1b[1;34m\"seq\"\x1b[0m: \x1b[36m3\x1b[0m,\n  \x1b[1;34m\"kind\"\x1b[0m: \x1b[32m\"a\"\x1b[0m,\n  \
             \x1b[1;34m\"panes\"\x1b[0m: {\n    \x1b[1;34m\"7\"\x1b[0m: \x1b[33mtrue\x1b[0m\n  }\n}\n"
        );
    }

    #[test]
    fn tables_have_headings_for_people_only() {
        let mut table = Table::new(&["PANE", "KIND", "TITLE"]);
        table.row(["4", "terminal", "vim\tnotes"]);
        table.row(["12", "browser", ""]);
        table.row(["7", "日本語", "x"]);
        assert_eq!(Stdout::Piped.table(&table), "4\tterminal\tvim\tnotes\n12\tbrowser\t\n7\t日本語\tx\n");
        assert_eq!(
            Stdout::Terminal.table(&table),
            "PANE   KIND       TITLE\n4      terminal   vim notes\n12     browser\n7      日本語     x\n"
        );
        assert_eq!(Stdout::Color.table(&Table::new(&["NAME"])), "NAME\n");
        assert_eq!(Stdout::Piped.table(&Table::new(&["NAME"])), "");
    }
}
