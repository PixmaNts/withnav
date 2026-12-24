//! The release contract the updater relies on, and the updater itself.
//!
//! - [`RELEASE`]: the release version this binary was built for, or [`DEV_RELEASE`].
//! - [`signature`]: minisign signature verification against the embedded release key.
//! - [`check`]: whether this host may update itself, and the newest stable release offered.
//! - [`apply`]: the detached helper that downloads, verifies, installs, restarts and rolls back.
//! - [`status`]: the progress file the helper writes and the host serves.

pub mod apply;
pub mod check;
pub mod signature;
pub mod status;

/// The identity of a build made outside the release workflow.
pub const DEV_RELEASE: &str = "dev";

/// The release version this binary was built for: the tag without its `v` (`0.2.0`), which the
/// release workflow passes as `BOSCO_RELEASE_VERSION` at compile time, or [`DEV_RELEASE`]
/// for any other build.
///
/// A `dev` build is never offered updates: it has no version to compare a release with, and
/// replacing a locally built binary with a published one would silently discard the owner's
/// local changes.
pub const RELEASE: &str = match option_env!("BOSCO_RELEASE_VERSION") {
    Some(version) if !version.is_empty() => version,
    _ => DEV_RELEASE,
};

/// What `bosco --version` prints after the name: the release version for a release build, the
/// version a package was made from (`BOSCO_PACKAGE_VERSION`, which the Nix package sets: the
/// crate's own number is not the product's), else the crate version marked `(dev)`, so two local
/// builds can still be told apart. [`RELEASE`] (and the health route's `release`) stays `dev` for
/// all but a release build: a package never offers to replace itself.
pub const DISPLAY_VERSION: &str = match (
    option_env!("BOSCO_RELEASE_VERSION"),
    option_env!("BOSCO_PACKAGE_VERSION"),
) {
    (Some(version), _) | (_, Some(version)) if !version.is_empty() => version,
    _ => concat!(env!("CARGO_PKG_VERSION"), " (dev)"),
};

/// The target triple this binary was compiled for (`x86_64-unknown-linux-musl` for a release):
/// the archive the updater installs is the one built for the same target.
pub const TARGET: &str = env!("BOSCO_TARGET");

/// The GitHub Releases API of the repository the release workflow publishes to.
pub const RELEASES_URL: &str = "https://api.github.com/repos/PixmaNts/withnav/releases";

/// The release archive of `version` for `target`, as the release workflow names it.
pub fn archive_name(version: &str, target: &str) -> String {
    format!("bosco-{version}-{target}.tar.gz")
}

/// A stable release version `X.Y.Z` (digits only, an optional leading `v`), or `None` for
/// anything else: a pre-release (`0.2.0-rc.1`), build metadata or `dev` is never offered.
pub fn stable_version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let mut number = || -> Option<u64> {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        // A leading zero is not semver (`01.2.3`): refuse rather than compare it numerically.
        if part.len() > 1 && part.starts_with('0') {
            return None;
        }
        part.parse().ok()
    };
    let version = (number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_three_part_versions_are_stable() {
        assert_eq!(stable_version("0.2.0"), Some((0, 2, 0)));
        assert_eq!(stable_version("v1.10.3"), Some((1, 10, 3)));
        for refused in [
            "dev",
            "0.2",
            "0.2.0-rc.1",
            "0.2.0+build",
            "1.2.3.4",
            "01.2.3",
            "",
        ] {
            assert_eq!(stable_version(refused), None, "{refused}");
        }
    }
}
