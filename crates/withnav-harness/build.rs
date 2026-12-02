#[path = "../../build_version.rs"]
mod build_version;

use std::path::Path;

// The same `WITHNAV_VERSION` the `nav` binary is built with: the fetch tool sends it in its user
// agent, and two different values for one build would make that header lie about the release.
fn main() {
    let manifest_dir_str =
        std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    // The version is computed for the repository root, where `nav`'s own build script runs: from
    // this crate's folder the git suffix (branch, commit, dirty) would be left out.
    let workspace_root = Path::new(&manifest_dir_str).join("../..");
    let workspace_root = workspace_root.canonicalize().unwrap_or(workspace_root);
    let base = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    build_version::emit_rerun_directives(&workspace_root);
    let version = build_version::version(&workspace_root, &base);
    println!("cargo:rustc-env=WITHNAV_VERSION={version}");
}
