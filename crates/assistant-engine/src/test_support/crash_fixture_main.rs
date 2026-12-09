#[cfg(assistant_test_support)]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("database path"));
    let stage = args
        .next()
        .expect("stage")
        .into_string()
        .expect("UTF-8 stage");
    assert!(args.next().is_none());
    assistant_engine::test_support::crash_points::checkpoint_child(&path, &stage);
}

#[cfg(not(assistant_test_support))]
fn main() {
    eprintln!("test fixture unavailable in this build");
    std::process::exit(1);
}
