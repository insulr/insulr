//! Prints the licenses of the syntax definitions from bat that two-face
//! builds into the viewers, for scripts/notices.sh.
//!
//!     cargo run -p insulr-gtk --example syntax-licenses

fn main() {
    for license in two_face::acknowledgement::listing().for_syntaxes() {
        println!("--------------------------------------------------------------------------------");
        println!("{}\n", license.rel_path.display());
        println!("{}\n", license.text.trim_end());
    }
}
