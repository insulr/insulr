#![no_main]

//! What the app makes of a link clicked in a terminal's output once VTE's
//! patterns have found it: the file and the line it names, as
//! `src/main.rs:42:7` does. The patterns themselves are PCRE2's, run by
//! VTE, and what follows this needs GTK, so this is all of it that can be
//! reached here.

use libfuzzer_sys::fuzz_target;

#[path = "../../crates/insulr-gtk/src/cli.rs"]
#[allow(dead_code, unused_imports)]
mod cli;

fuzz_target!(|data: &[u8]| {
    let Ok(link) = std::str::from_utf8(data) else { return };
    for exists in [false, true] {
        let (file, line) = cli::file_and_line(link, |_| exists);
        match line {
            None => assert_eq!(file, link),
            Some(line) => {
                assert!(!file.is_empty());
                let rest = link.strip_prefix(file.as_str()).expect("the file is where the link starts");
                let digits = rest.strip_prefix(':').expect("a colon after the file");
                let digits = digits.split(':').next().unwrap();
                assert_eq!(digits.parse::<u32>().ok(), Some(line), "{link:?}");
            }
        }
    }
});
