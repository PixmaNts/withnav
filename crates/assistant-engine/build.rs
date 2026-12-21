fn main() {
    println!("cargo:rustc-check-cfg=cfg(assistant_test_support)");
    // Cargo's PROFILE identifies the dev/release inheritance family, not the
    // invoked custom profile name or whether the artifact is a test binary.
    if std::env::var_os("CARGO_FEATURE_TEST_SUPPORT").is_some()
        && std::env::var("PROFILE").as_deref() == Ok("debug")
    {
        println!("cargo:rustc-cfg=assistant_test_support");
    }
}
