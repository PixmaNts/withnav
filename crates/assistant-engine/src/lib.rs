//! Assistant runtime and its ports.
#![cfg_attr(
    not(feature = "test-support"),
    doc = "Test support is unavailable without its feature.\n\n```compile_fail\nuse assistant_engine::test_support;\n```"
)]

mod guard;
pub mod ports;

pub use guard::Permit;

#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support {}
