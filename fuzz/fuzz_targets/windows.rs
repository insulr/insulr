#![no_main]

//! The windows document every Insulr attached to an insulrd puts and takes
//! (`Request::PutWindows`, `Reply::Windows`), which may come from another
//! machine's Insulr. What's read is pruned, compared and written again as
//! an Insulr does; what's written must read back the same.

use insulr_core::windows::{self, Shape, Windows};
use libfuzzer_sys::fuzz_target;

fn shapes(shape: &Shape) {
    let _ = (shape.name(), shape.color(), shape.opener(), shape.labels(), shape.identity(), shape.unshown());
    assert!(!shape.differs(shape));
    let _ = shape.pruned(&|_| true);
    let _ = shape.pruned(&|pane| matches!(pane, Shape::Terminal(_)));
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let Ok(document) = serde_json::from_str::<serde_json::Value>(text) else { return };
    let Ok(read) = Windows::of(document) else { return };
    for (_, _, tab) in read.tabs() {
        assert!(!tab.differs(tab));
        shapes(&tab.shape);
        for pane in tab.shape.panes() {
            shapes(pane);
        }
    }
    let _ = read.terminals();
    assert!(!read.differs(&read));
    assert!(read.same(&read));
    for keep in [&|_: &Shape| true, &|pane: &Shape| matches!(pane, Shape::Terminal(_)), &|pane: &Shape| {
        !matches!(pane.bare(), Shape::Other(_))
    }] as [&dyn Fn(&Shape) -> bool; 3]
    {
        let pruned = read.pruned(&|name| !name.is_empty(), keep);
        for (_, view, tab) in pruned.tabs() {
            assert!(view.selected < view.tabs.len(), "{view:?}");
            if let Some(parent) = tab.parent {
                assert!(parent < view.tabs.len());
            }
        }
        let mut kept = pruned.clone();
        kept.keep_rest_of(&read);
        let _ = kept.differs(&read);
    }
    let written = read.value();
    let back = Windows::of(written.clone()).unwrap_or_else(|version| panic!("{written} is version {version}"));
    assert_eq!(back.value(), written);
    assert!(!back.differs(&read), "{written}");
    let parents: Vec<Option<usize>> = data.iter().map(|b| (b % 4 != 0).then_some(usize::from(b / 4))).collect();
    let kept: Vec<usize> = (0..parents.len()).filter(|i| !data[*i].is_multiple_of(3)).collect();
    let _ = windows::kept_parents(&parents, &kept);
    let _ = windows::label(text);
});
