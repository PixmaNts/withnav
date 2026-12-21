use std::path::Path;

fn copy_files(source: &Path, destination: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = destination.join(entry.file_name());
        if file_type.is_dir() {
            std::fs::create_dir_all(&target)?;
            copy_files(&entry.path(), &target)?;
        } else if file_type.is_file() {
            // Watching the directory alone is not enough: a checkout that rewrites a file in place
            // can leave the directory timestamp unchanged, and a shared target dir then keeps last
            // build's staged copy. A stale bundle was embedded and served that way on
            // 2026-12-14, so every asset is named to cargo directly.
            println!("cargo:rerun-if-changed={}", entry.path().display());
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn main() -> std::io::Result<()> {
    // The updater installs the release archive built for this binary's own target.
    println!(
        "cargo:rustc-env=ASSISTANT_TARGET={}",
        std::env::var("TARGET").expect("cargo sets TARGET")
    );
    // The shared assistant web app; its committed bundle is rebuilt by `npm run build` there.
    let source = Path::new("../assistant-poc/web/dist-single");
    println!("cargo:rerun-if-changed=../assistant-poc/web/dist-single");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"))
        .join("web-dist");
    // Cargo owns OUT_DIR; replacing its staging copy prevents removed assets from surviving.
    if output.exists() {
        std::fs::remove_dir_all(&output)?;
    }
    std::fs::create_dir_all(&output)?;
    if source.is_dir() {
        copy_files(source, &output)?;
    }
    if !output.join("index.html").is_file() {
        std::fs::write(
            output.join("index.html"),
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Assistant</title><body><p>Assistant web app is not built.</p></body></html>",
        )?;
    }
    Ok(())
}
