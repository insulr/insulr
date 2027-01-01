//! THIRD-PARTY-NOTICES, the licenses of what Insulr is built from, which
//! goes with every package. It's too long for the about window, which says
//! where it is.

use std::path::PathBuf;

use gtk::glib;

/// Where the file is in a data directory such as `/usr/share`: the
/// Makefile's `LICENSEDIR`, those of Arch's insulr-bin and insulr-git, and
/// Debian's.
const PLACES: [&str; 4] = ["licenses/insulr", "licenses/insulr-bin", "licenses/insulr-git", "doc/insulr"];

/// What the about window says of them, as markup, with a link to the file
/// where it's installed, or else in the repository at `repo`.
pub fn markup(repo: &str) -> String {
    let own = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.join("share")));
    let data = own.into_iter().chain([glib::user_data_dir()]).chain(glib::system_data_dirs());
    let (uri, name) = match installed(data) {
        Some(file) => (glib::filename_to_uri(&file, None).unwrap_or_default().into(), file.display().to_string()),
        None => (format!("{repo}/blob/main/THIRD-PARTY-NOTICES"), "THIRD-PARTY-NOTICES".to_string()),
    };
    format!(
        "Insulr is built from Rust's standard library, Rust crates, the syntax definitions that bat collects, \
         github-markdown-css, MathJax, Mermaid, Octicons, and starry-night, under the MIT, Apache 2.0, BSD, ISC, \
         MPL 2.0, and Unicode licenses.\n\n\
         Their copyright notices and licenses are in <a href=\"{}\">{}</a>.",
        glib::markup_escape_text(&uri),
        glib::markup_escape_text(&name)
    )
}

/// The file in the first of the data directories that has it.
fn installed(data: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    data.into_iter()
        .flat_map(|dir| PLACES.map(|place| dir.join(place).join("THIRD-PARTY-NOTICES")))
        .find(|file| file.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notices_are_found_where_each_package_puts_them() {
        let root = std::env::temp_dir().join(format!("insulr-notices-{}", std::process::id()));
        for place in PLACES {
            let (none, data) = (root.join("none"), root.join(place.replace('/', "-")));
            assert_eq!(installed([none.clone(), data.clone()]), None);
            let file = data.join(place).join("THIRD-PARTY-NOTICES");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
            assert_eq!(installed([none, data]), Some(file));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
