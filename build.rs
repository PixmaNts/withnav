#[path = "build_version.rs"]
mod build_version;

use std::path::Path;

// The WebUI is embedded from `webui/dist` with `include_dir!`, which cannot tell
// cargo to watch that folder on stable Rust: without this line a rebuilt `dist`
// would not trigger a rebuild and `nav web` would keep serving the old page.
fn main() {
    println!("cargo:rerun-if-changed=webui/dist");
    let manifest_dir_str =
        std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let manifest_dir = Path::new(&manifest_dir_str);
    let base = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    // Only a release says its branch and commit. Watching the repository rebuilt this package and
    // relinked its hundred test programs at every edit and commit, an empty one included
    // (7 minutes for an empty commit, measured on 2026-12-24).
    println!("cargo:rerun-if-env-changed=WITHNAV_STAMP");
    let stamped = std::env::var("PROFILE").as_deref() == Ok("release")
        || std::env::var_os("WITHNAV_STAMP").is_some();
    let version = if stamped {
        build_version::emit_rerun_directives(manifest_dir);
        build_version::version(manifest_dir, &base)
    } else {
        format!("{base}-dev")
    };
    println!("cargo:rustc-env=WITHNAV_VERSION={version}");
}
