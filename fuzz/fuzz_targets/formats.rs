#![no_main]

//! Insulr's TOML files, read as each kind insulr-core knows: strictly, as
//! insulrd reads its own, and leniently, as the app reads `gui.toml` and a
//! layout's keys. What's read and written again must read back as the
//! same; what the lenient reading passed over must survive being written.

use std::fmt::Debug;
use std::path::Path;

use insulr_core::formats::{self, Format};
use insulr_core::{Config, Profile, Workspace, connections};
use libfuzzer_sys::fuzz_target;
use serde::Serialize;
use serde::de::DeserializeOwned;

fn kind<T: DeserializeOwned + Serialize + PartialEq + Debug>(format: &Format, text: &str) {
    let path = Path::new("fuzzed.toml");
    if let Ok(read) = formats::read::<T>(format, path, text)
        && let Ok(written) = formats::text(format, &read)
    {
        let back: T =
            formats::read(format, path, &written).unwrap_or_else(|e| panic!("{written}\ndoesn't read back: {e:#}"));
        assert_eq!(back, read, "{written}");
    }
    let Ok(lenient) = formats::lenient::<T>(format, path, text) else { return };
    let Ok((written, _)) = formats::text_keeping(format, &lenient.value, &lenient.kept) else { return };
    let back =
        formats::lenient::<T>(format, path, &written).unwrap_or_else(|e| panic!("{written}\ndoesn't read back: {e:#}"));
    assert_eq!(back.value, lenient.value, "{written}");
    assert!(back.newer.is_none());
    let (again, _) = formats::text_keeping(format, &back.value, &back.kept).unwrap();
    assert_eq!(again, written);
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    kind::<Config>(&formats::CONFIG, text);
    kind::<Profile>(&formats::PROFILE, text);
    kind::<Workspace>(&formats::WORKSPACE, text);
    kind::<connections::File>(&formats::CONNECTIONS, text);
    // As `insulr` reads a profile's gui.toml, and the app a layout, before
    // their own types.
    kind::<toml::Table>(&formats::PROFILE_GUI, text);
    kind::<toml::Table>(&formats::LAYOUT, text);
    let _ = Workspace::parse_key(text);
});
