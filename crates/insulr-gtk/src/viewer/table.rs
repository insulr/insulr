//! CSV and TSV files as tables: the first row as the header, and each row
//! numbered by the line of the file it starts on, which `page.js` goes to
//! with : as it does to a rendered Markdown file's blocks. Fields are read
//! as RFC 4180 has them, quoted ones holding delimiters, quotes and line
//! breaks. Columns of numbers line up on the right.

use std::fmt::Write;
use std::path::Path;

use super::render::escape;
use crate::i18n::{self, gettext, ngettext};

/// The most rows a table shows: WebKit takes seconds to lay out more.
pub const MOST_ROWS: usize = 5000;
/// Longer fields wrap, rather than making their columns as wide.
const WRAPS_PAST: usize = 80;
/// What a CSV file's fields may be parted by, the first the one it is when
/// none of them is.
const DELIMITERS: [char; 4] = [',', ';', '\t', '|'];

/// Files shown as tables.
pub fn is_tabular(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["csv", "tsv", "tab"].iter().any(|t| e.eq_ignore_ascii_case(t)))
}

/// A row of the file, and the lines of the file it's on.
#[derive(Debug, PartialEq)]
struct Row {
    fields: Vec<String>,
    first: usize,
    last: usize,
}

/// The fields of the file at `path`, whose text is `text`, as a table. With
/// `cut`, `text` is only the start of the file.
pub fn table(path: &Path, text: &str, cut: bool) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (rows, more) = rows(text, delimiter(path, text), MOST_ROWS + 1);
    let Some((header, body)) = rows.split_first() else {
        return super::render::notice(&gettext("The file has no rows."));
    };
    let width = rows.iter().map(|r| r.fields.len()).max().unwrap_or(0);
    let mut out = String::with_capacity(text.len() * 2);
    if more || cut {
        let text = ngettext!(
            // Translators: Show Source is an item of the pane's menu.
            "This shows the first {rows} row. Show Source shows the whole file.",
            "This shows the first {rows} rows. Show Source shows the whole file.",
            body.len(),
            rows = i18n::thousands(body.len())
        );
        out.push_str(&super::render::notice(&text));
    }
    let numeric: Vec<usize> = (0..width).filter(|&c| is_numeric(body, c)).collect();
    if !numeric.is_empty() {
        // After the column of row numbers.
        let cells: Vec<String> = numeric.iter().map(|c| format!(".insulr-table tr > :nth-child({})", c + 2)).collect();
        let _ = write!(out, "<style>{} {{ text-align: right; }}</style>", cells.join(", "));
    }
    out.push_str("<table class=\"insulr-table\"><thead>");
    write_row(&mut out, header, width, "th");
    out.push_str("</thead><tbody>");
    for row in body {
        write_row(&mut out, row, width, "td");
    }
    out.push_str("</tbody></table>");
    out
}

/// `row` as a table row of `width` cells of `cell`, after its number.
fn write_row(out: &mut String, row: &Row, width: usize, cell: &str) {
    let _ = write!(
        out,
        "<tr data-sourcepos=\"{}:1-{}:1\"><th class=\"insulr-n\" data-n=\"{}\"></th>",
        row.first, row.last, row.first
    );
    for c in 0..width {
        let field = row.fields.get(c).map_or("", String::as_str);
        let text = escape(field);
        if field.chars().count() > WRAPS_PAST {
            let _ = write!(out, "<{cell}><div class=\"insulr-long\">{text}</div></{cell}>");
        } else {
            let _ = write!(out, "<{cell}>{text}</{cell}>");
        }
    }
    out.push_str("</tr>");
}

/// The delimiter of the file at `path`, whose text is `text`: a tab in a
/// TSV file, else the one of `DELIMITERS` its first line has the most of
/// outside quotes.
fn delimiter(path: &Path, text: &str) -> char {
    let tsv = path.extension().and_then(|e| e.to_str()).is_some_and(|e| !e.eq_ignore_ascii_case("csv"));
    if tsv {
        return '\t';
    }
    let mut counts = [0usize; DELIMITERS.len()];
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\n' if !quoted => break,
            _ if !quoted => {
                if let Some(i) = DELIMITERS.iter().position(|d| *d == c) {
                    counts[i] += 1;
                }
            }
            _ => {}
        }
    }
    let most = counts.iter().copied().max().unwrap_or(0);
    let at = counts.iter().position(|n| *n == most && most > 0).unwrap_or(0);
    DELIMITERS[at]
}

/// The rows of `text`, fields parted by `delimiter`, up to `most` of them,
/// and whether there are more. Blank lines are left out.
fn rows(text: &str, delimiter: char, most: usize) -> (Vec<Row>, bool) {
    let mut rows = Vec::new();
    let mut fields = Vec::new();
    let mut field = String::new();
    let (mut quoted, mut was_quoted) = (false, false);
    let (mut line, mut first) = (1, 1);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push('\n');
                }
                '\r' if chars.peek() == Some(&'\n') => {}
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() && !was_quoted => (quoted, was_quoted) = (true, true),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                fields.push(std::mem::take(&mut field));
                let fields = std::mem::take(&mut fields);
                let blank = fields.len() == 1 && fields[0].is_empty() && !was_quoted;
                if !blank {
                    if rows.len() == most {
                        return (rows, true);
                    }
                    rows.push(Row { fields, first, last: line });
                }
                was_quoted = false;
                line += 1;
                first = line;
            }
            _ if c == delimiter => {
                fields.push(std::mem::take(&mut field));
                was_quoted = false;
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !fields.is_empty() || was_quoted {
        fields.push(field);
        if rows.len() == most {
            return (rows, true);
        }
        rows.push(Row { fields, first, last: line });
    }
    (rows, false)
}

/// Whether every field of column `column` in `rows` that has anything is a
/// number, and one does.
fn is_numeric(rows: &[Row], column: usize) -> bool {
    let mut any = false;
    for row in rows {
        let field = row.fields.get(column).map_or("", |f| f.trim());
        if field.is_empty() {
            continue;
        }
        let digits = field.trim_start_matches(['-', '+']).trim_end_matches('%');
        let starts = digits.starts_with(|c: char| c.is_ascii_digit() || c == '.');
        if !starts || digits.replace('_', "").parse::<f64>().is_err() {
            return false;
        }
        any = true;
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(text: &str, delimiter: char) -> Vec<Vec<String>> {
        rows(text, delimiter, usize::MAX).0.into_iter().map(|r| r.fields).collect()
    }

    #[test]
    fn fields_are_read_as_rfc_4180_has_them() {
        let text = "name,note\r\n\"Smith, J\",\"said \"\"hi\"\"\"\nplain,\"two\nlines\"\n";
        assert_eq!(
            fields(text, ','),
            [vec!["name", "note"], vec!["Smith, J", "said \"hi\""], vec!["plain", "two\nlines"]]
        );
        // A quote inside a field that didn't start with one is just a quote.
        assert_eq!(fields("a,b\"c\n", ','), [vec!["a", "b\"c"]]);
        // Empty fields, a quoted empty one, and no newline at the end.
        assert_eq!(fields(",\"\",x", ','), [vec!["", "", "x"]]);
    }

    #[test]
    fn blank_lines_are_left_out_and_rows_know_their_lines() {
        let (rows, more) = rows("a\n\n\"b\nc\"\nd\n", ',', usize::MAX);
        assert!(!more);
        let lines: Vec<(usize, usize)> = rows.iter().map(|r| (r.first, r.last)).collect();
        assert_eq!(lines, [(1, 1), (3, 4), (5, 5)]);
        // A quoted empty field is a row, not a blank line.
        assert_eq!(fields("\"\"\n", ','), [vec![""]]);
    }

    #[test]
    fn rows_stop_at_the_most() {
        let (rows, more) = rows("1\n2\n3\n", ',', 2);
        assert_eq!(rows.len(), 2);
        assert!(more);
        let (_, more) = super::rows("1\n2\n", ',', 2);
        assert!(!more);
    }

    #[test]
    fn delimiters_by_name_and_first_line() {
        let csv = Path::new("a.csv");
        assert_eq!(delimiter(csv, "a,b,c\n1,2,3\n"), ',');
        assert_eq!(delimiter(csv, "a;b;c\n1,5;2,5;3\n"), ';');
        assert_eq!(delimiter(csv, "\"a;b\",c\n"), ',');
        assert_eq!(delimiter(csv, "a|b\n"), '|');
        assert_eq!(delimiter(csv, "alone\n"), ',');
        assert_eq!(delimiter(Path::new("a.TSV"), "a,b\tc\n"), '\t');
        assert!(is_tabular(Path::new("data.CSV")) && is_tabular(Path::new("x.tsv")) && !is_tabular(Path::new("x.txt")));
    }

    #[test]
    fn a_table_has_its_header_numbers_and_ragged_rows_filled() {
        let html = table(Path::new("t.csv"), "\u{feff}item,count\nfork,3\nspoon\n", false);
        assert!(html.starts_with("<style>.insulr-table tr > :nth-child(3) { text-align: right; }</style>"), "{html}");
        assert!(html.contains("<thead><tr data-sourcepos=\"1:1-1:1\"><th class=\"insulr-n\" data-n=\"1\"></th><th>item</th><th>count</th></tr></thead>"), "{html}");
        assert!(
            html.contains(
                "<tr data-sourcepos=\"3:1-3:1\"><th class=\"insulr-n\" data-n=\"3\"></th><td>spoon</td><td></td></tr>"
            ),
            "{html}"
        );
        assert!(!html.contains("insulr-notice"), "{html}");
        assert!(table(Path::new("t.csv"), "a\n<b>\n", true).contains("&lt;b&gt;"));
        let html = table(Path::new("t.csv"), "a\nb\n", true);
        assert!(html.contains("first 1 row. Show Source"), "{html}");
        let many = format!("a\n{}", "1\n".repeat(MOST_ROWS + 1));
        let html = table(Path::new("t.csv"), &many, false);
        assert!(html.contains("first 5,000 rows. Show Source"), "{html}");
        assert!(table(Path::new("t.csv"), "\n\n", false).contains("no rows"));
        let long = "x".repeat(WRAPS_PAST + 1);
        assert!(table(Path::new("t.csv"), &format!("a\n{long}\n"), false).contains("<div class=\"insulr-long\">"));
    }

    #[test]
    fn numbers_line_up_but_not_words_that_parse() {
        let rows = |cells: &[&str]| -> Vec<Row> {
            cells.iter().map(|c| Row { fields: vec![c.to_string()], first: 1, last: 1 }).collect()
        };
        assert!(is_numeric(&rows(&["1", "-2.5", "", "3e4", "40%", "+.5"]), 0));
        assert!(!is_numeric(&rows(&["1", "inf"]), 0));
        assert!(!is_numeric(&rows(&["NaN"]), 0));
        assert!(!is_numeric(&rows(&["", ""]), 0));
        assert!(!is_numeric(&rows(&["2026-12-06"]), 0));
    }
}
