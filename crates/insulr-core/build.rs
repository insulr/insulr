//! A crate from crates.io is of a release. cargo puts this file in each
//! crate it packages, and nothing else has it.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::path::Path::new(".cargo_vcs_info.json").exists() {
        println!("cargo::rustc-env=INSULR_RELEASE=1");
    }
}
