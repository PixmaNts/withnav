//! The release contract the updater relies on: which build this is, and whether a downloaded
//! release archive was signed by the owner's key.
//!
//! - [`RELEASE`]: the release version this binary was built for, or [`DEV_RELEASE`].
//! - [`signature`]: minisign signature verification against the embedded release key.

pub mod signature;

/// The identity of a build made outside the release workflow.
pub const DEV_RELEASE: &str = "dev";

/// The release version this binary was built for: the tag without its `v` (`0.2.0`), which the
/// release workflow passes as `ASSISTANT_RELEASE_VERSION` at compile time, or [`DEV_RELEASE`]
/// for any other build.
///
/// A `dev` build is never offered updates: it has no version to compare a release with, and
/// replacing a locally built binary with a published one would silently discard the owner's
/// local changes.
pub const RELEASE: &str = match option_env!("ASSISTANT_RELEASE_VERSION") {
    Some(version) if !version.is_empty() => version,
    _ => DEV_RELEASE,
};
