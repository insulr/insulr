//! What `insulr` asks the window to do, which `insulr-app` is handed
//! after `--asked` (see `main`).

pub use insulr_core::asked::*;

/// `file` as `insulr open editor` was given it, and the line it names: `FILE:LINE`
/// or `FILE:LINE:COLUMN`, as compilers print them, unless `exists` says a
/// file has that whole name.
pub fn file_and_line(file: &str, exists: impl Fn(&str) -> bool) -> (String, Option<u32>) {
    if exists(file) {
        return (file.to_string(), None);
    }
    let number = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u32>().ok())?;
    let mut parts = file.rsplitn(3, ':');
    let (last, middle, first) = (parts.next(), parts.next(), parts.next());
    match (first, middle.and_then(number), last.and_then(number)) {
        (Some(path), Some(line), Some(_)) if !path.is_empty() => (path.to_string(), Some(line)),
        _ => match file.rsplit_once(':') {
            Some((path, line)) if !path.is_empty() && number(line).is_some() => (path.to_string(), number(line)),
            _ => (file.to_string(), None),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_off_files_that_are_not_there() {
        let none = |_: &str| false;
        assert_eq!(file_and_line("src/main.rs:42", none), ("src/main.rs".into(), Some(42)));
        assert_eq!(file_and_line("src/main.rs:42:7", none), ("src/main.rs".into(), Some(42)));
        assert_eq!(file_and_line("src/main.rs", none), ("src/main.rs".into(), None));
        assert_eq!(file_and_line("notes:draft", none), ("notes:draft".into(), None));
        assert_eq!(file_and_line(":12", none), (":12".into(), None));
        assert_eq!(file_and_line("a:b:12", none), ("a:b".into(), Some(12)));
        // a file called that, which is what's meant
        assert_eq!(file_and_line("log:3", |f| f == "log:3"), ("log:3".into(), None));
    }
}
