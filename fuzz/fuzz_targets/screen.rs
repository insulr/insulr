#![no_main]

//! insulrd's screen fed arbitrary bytes, as a terminal's program writes
//! them. The first bytes give the sizes, the history kept, where the
//! output is split for the second screen and where the terminal is
//! resized in it; the rest is the output. `screen.dict` has the sequences
//! insulrd reads itself.

use insulr_core::terminals::Size;
use insulr_fuzz::Twins;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [rows, cols, rows_after, cols_after, history, at, middle, output @ ..] = data else { return };
    // Up to 63 rows and 255 columns: screen_ops tries the rest.
    let size = |rows: u8, cols: u8| Size { rows: u16::from(rows % 64), cols: u16::from(cols), ..Size::default() };
    let mut twins = Twins::new(size(*rows, *cols), usize::from(*history));
    twins.follow();
    let middle = usize::from(*middle) * output.len() / 255;
    let (before, after) = output.split_at(middle);
    twins.feed(before, usize::from(*at));
    twins.resize(size(*rows_after, *cols_after));
    twins.feed(after, usize::from(*at));
    twins.typed(after);
    twins.read(usize::from(*history));
    twins.attach();
    twins.end(0);
});
