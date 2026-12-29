//! Figures as the user's language writes them. The marks in them come from
//! the locale, as GLib's sizes have them: "1.5" is "1,5" in German.

use std::ffi::CStr;

use super::{fill, pgettext_noop};

/// `value` with `places` decimals.
pub fn decimal(value: f64, places: usize) -> String {
    format!("{value:.places$}").replace('.', &mark(libc::RADIXCHAR))
}

/// `value`, which is in percent, with `places` decimals.
pub fn percent(value: f64, places: usize) -> String {
    // Translators: {number} is such as 12.5. Some languages have a space
    // before the sign, which is best one that a line doesn't break at.
    let percent = pgettext_noop("a share", "{number}%");
    fill(percent.english(), &percent.get(), &[("number", &decimal(value, places))])
}

/// `n` with a mark between its thousands.
pub fn thousands(n: usize) -> String {
    let between = match mark(libc::THOUSEP) {
        // The locale C has none.
        none if none.is_empty() && mark(libc::RADIXCHAR) == "." => ",".to_string(),
        between => between,
    };
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push_str(&between);
        }
        out.push(c);
    }
    out
}

/// What the locale has for `item` of `nl_langinfo`.
fn mark(item: libc::nl_item) -> String {
    // SAFETY: it gives a string of the C library's own, which stays as it is
    // until the locale changes, and that's set once, as GTK starts.
    unsafe { CStr::from_ptr(libc::nl_langinfo(item)) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_have_their_marks() {
        // English here, as no test sets the locale.
        assert_eq!(decimal(21.04, 1), "21.0");
        assert_eq!(decimal(709.4, 0), "709");
        assert_eq!(percent(3.46, 1), "3.5%");
        assert_eq!(percent(120.0, 0), "120%");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(5000), "5,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
