#[cfg(assistant_test_support)]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("database path"));
    let stage = args
        .next()
        .expect("stage")
        .into_string()
        .expect("UTF-8 stage");
    let boundary = args
        .next()
        .map(|value| {
            value
                .into_string()
                .expect("UTF-8 boundary")
                .parse()
                .expect("numeric boundary")
        })
        .unwrap_or(0);
    assert!(args.next().is_none());
    if stage.starts_with("proposal-") {
        assistant_engine::test_support::crash_points::proposal_child(&path, &stage);
    } else if stage.starts_with("card-") {
        assistant_engine::test_support::crash_points::card_child(&path, &stage);
    } else if stage.starts_with("demo-") {
        assistant_engine::test_support::crash_points::demo_child(&path, &stage);
    } else if stage.starts_with("m1-") {
        assistant_engine::test_support::crash_points::m1_child(&path, &stage, boundary);
    } else {
        assistant_engine::test_support::crash_points::checkpoint_child(&path, &stage, boundary);
    }
}

#[cfg(not(assistant_test_support))]
fn main() {
    eprintln!("test fixture unavailable in this build");
    std::process::exit(1);
}
