fn main() {
    if cfg!(target_os = "linux") {
        eprintln!("assistant launcher is not implemented");
    } else {
        eprintln!("assistant launcher is unsupported on this platform");
    }
    std::process::exit(1);
}
