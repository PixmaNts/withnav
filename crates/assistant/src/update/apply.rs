//! `assistant update-apply`: the detached helper that installs one release.
//!
//! The host starts it in a transient systemd unit of its own, so it survives the restart of the
//! assistant's unit, and it reports every step in the status file the host serves:
//!
//! 1. **download**: the archive and its `.minisig`, each bounded in size and time;
//! 2. **signature**: verified against the embedded release key before anything is extracted, and
//!    the signed trusted comment must name this version, this target and this archive;
//! 3. **install**: the two binaries are extracted into `<home>/bin/<version>/` (refused if that
//!    folder exists, never overwritten), then `<home>/bin/current` is switched to it atomically;
//! 4. **restart**: `systemctl --user restart` of the assistant's unit;
//! 5. **health**: for up to 60 s, the host must answer its health route from the new binary.
//!
//! A failure after the pointer switched rolls back: the unit is stopped, the pointer put back,
//! engine.db restored from the copy the new release took before migrating it (only when it did
//! migrate, since the old release cannot open a newer schema), and the previous release started
//! again. Every previous release folder is kept.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::signature::PublicKey;
use super::status::{self, Restored, Step, UpdateStatus};
use super::{archive_name, stable_version};

/// The largest release archive downloaded: the two static binaries compress to a few tens of MB.
pub const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
/// A minisign signature file is four short lines.
pub const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;
/// The largest binary taken out of an archive.
const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;
/// How long one download may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long the restarted host has to answer its health route from the new binary.
pub const HEALTH_DEADLINE: Duration = Duration::from_secs(60);
/// The binaries a release archive carries and the helper installs.
const BINARIES: [&str; 2] = ["assistant", "assistant-n1-worker"];

/// The release to install.
#[derive(Clone, Debug)]
pub struct Plan {
    pub version: String,
    pub from: String,
    pub target: String,
    pub archive_url: String,
    pub signature_url: String,
}

/// Where the helper works.
#[derive(Clone, Debug)]
pub struct Layout {
    /// `<home>/bin`: the release folders and the `current` pointer.
    pub bin_dir: PathBuf,
    /// The engine database the new release may migrate.
    pub engine_db: PathBuf,
    /// The status file the host serves.
    pub status_path: PathBuf,
}

impl Layout {
    /// The layout of the home at `home`.
    ///
    /// # Errors
    /// The home's directories cannot be resolved.
    pub fn of_home(home: &Path) -> anyhow::Result<Self> {
        let dirs = crate::AssistantDirs::under(home)?.configured()?;
        Ok(Self {
            bin_dir: home.join("bin"),
            engine_db: dirs.engine_db(),
            status_path: status::path(&dirs.data_dir),
        })
    }
}

/// What the helper does to the outside world: downloads, the service manager and the health
/// probe. Tests replace it; [`SystemOperations`] is the real one.
pub(crate) trait Operations {
    /// The bytes at `url`, refused beyond `limit` bytes.
    async fn download(&mut self, url: &str, limit: u64) -> Result<Vec<u8>, String>;
    fn restart(&mut self) -> Result<(), String>;
    fn stop(&mut self) -> Result<(), String>;
    fn start(&mut self) -> Result<(), String>;
    /// Whether the host answers its health route from the binary in `release_dir`, within the
    /// deadline.
    async fn healthy(&mut self, release_dir: &Path) -> bool;
}

/// Applies `plan` and returns the final status, written to the status file at every step.
pub(crate) async fn apply(
    plan: &Plan,
    layout: &Layout,
    key: &PublicKey,
    ops: &mut impl Operations,
) -> UpdateStatus {
    let report = |step: Step| {
        let status = UpdateStatus::at(step, &plan.version, &plan.from);
        record(layout, &status);
    };
    let fail = |step: Step, reason: String, restored: Restored| {
        let mut status = UpdateStatus::at(Step::Failed, &plan.version, &plan.from);
        status.failed_step = Some(step);
        status.reason = Some(reason);
        status.restored = Some(restored);
        record(layout, &status);
        status
    };

    report(Step::Download);
    if stable_version(&plan.version).is_none() {
        return fail(
            Step::Download,
            format!("{} is not a stable release version", plan.version),
            Restored::default(),
        );
    }
    let archive = match ops.download(&plan.archive_url, MAX_ARCHIVE_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => return fail(Step::Download, error, Restored::default()),
    };
    let signature = match ops.download(&plan.signature_url, MAX_SIGNATURE_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => return fail(Step::Download, error, Restored::default()),
    };

    report(Step::Signature);
    if let Err(reason) = verify(plan, key, &archive, &signature) {
        return fail(Step::Signature, reason, Restored::default());
    }

    report(Step::Install);
    let release_dir = layout.bin_dir.join(&plan.version);
    let pointer = layout.bin_dir.join("current");
    let previous = match fs::read_link(&pointer) {
        Ok(target) => target,
        Err(error) => {
            return fail(
                Step::Install,
                format!(
                    "{} is not the launch pointer ({error}); reinstall the service",
                    pointer.display()
                ),
                Restored::default(),
            );
        }
    };
    if let Err(reason) = install(&archive, plan, &layout.bin_dir, &release_dir) {
        return fail(Step::Install, reason, Restored::default());
    }
    let sidecars_before = migration_backups(&layout.engine_db);
    if let Err(error) = switch_pointer(&layout.bin_dir, Path::new(&plan.version)) {
        return fail(
            Step::Install,
            format!("switching {} failed: {error}", pointer.display()),
            Restored::default(),
        );
    }

    report(Step::Restart);
    let failure = match ops.restart() {
        Err(error) => Some((
            Step::Restart,
            format!("restarting the service failed: {error}"),
        )),
        Ok(()) => {
            report(Step::Health);
            if ops.healthy(&release_dir).await {
                None
            } else {
                Some((
                    Step::Health,
                    format!(
                        "the new release did not answer its health check within {} s",
                        HEALTH_DEADLINE.as_secs()
                    ),
                ))
            }
        }
    };
    let Some((step, reason)) = failure else {
        let done = UpdateStatus::at(Step::Done, &plan.version, &plan.from);
        record(layout, &done);
        return done;
    };
    let restored = roll_back(plan, layout, &previous, &sidecars_before, ops).await;
    fail(step, reason, restored)
}

/// Puts the previous release back after a restart that never became healthy.
async fn roll_back(
    plan: &Plan,
    layout: &Layout,
    previous: &Path,
    sidecars_before: &BTreeSet<OsString>,
    ops: &mut impl Operations,
) -> Restored {
    let mut restored = Restored::default();
    if let Err(error) = ops.stop() {
        tracing::warn!(%error, "stopping the service before the rollback failed");
    }
    match switch_pointer(&layout.bin_dir, previous) {
        Ok(()) => restored.pointer = true,
        Err(error) => tracing::error!(%error, "restoring the launch pointer failed"),
    }
    let after = migration_backups(&layout.engine_db);
    if let Some(backup) = after.difference(sidecars_before).next() {
        let backup = layout
            .engine_db
            .parent()
            .unwrap_or(Path::new("."))
            .join(backup);
        match restore_database(&layout.engine_db, &backup, &plan.version) {
            Ok(()) => restored.database = true,
            Err(error) => {
                tracing::error!(%error, "restoring engine.db before the migration failed")
            }
        }
    }
    if let Err(error) = ops.start() {
        tracing::error!(%error, "starting the previous release failed");
    }
    let previous_dir = if previous.is_absolute() {
        previous.to_path_buf()
    } else {
        layout.bin_dir.join(previous)
    };
    restored.previous_running = ops.healthy(&previous_dir).await;
    restored
}

fn record(layout: &Layout, status: &UpdateStatus) {
    if let Err(error) = status::write(&layout.status_path, status) {
        tracing::error!(%error, "writing the update status failed");
    }
}

/// The trusted comment every release signature carries, field by field.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct TrustedComment {
    pub version: String,
    pub target: String,
    pub file: String,
}

/// Reads exactly `version:<v> target:<t> file:<archive>`: single spaces, that order, each value
/// non-empty. Any other comment is refused rather than searched for the three fields: the release
/// workflow and `scripts/sign-assistant-release.sh` write only this form, so anything else was not
/// signed for this updater.
pub(crate) fn parse_trusted_comment(text: &str) -> Result<TrustedComment, String> {
    let refused = || {
        format!("the trusted comment is not \"version:<v> target:<t> file:<archive>\": {text:?}")
    };
    let fields: Vec<&str> = text.split(' ').collect();
    let [version, target, file] = fields.as_slice() else {
        return Err(refused());
    };
    let value = |field: &str, name: &str| {
        field
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix(':'))
            .filter(|value| !value.is_empty() && !value.contains(char::is_whitespace))
            .map(str::to_owned)
    };
    match (
        value(version, "version"),
        value(target, "target"),
        value(file, "file"),
    ) {
        (Some(version), Some(target), Some(file)) => Ok(TrustedComment {
            version,
            target,
            file,
        }),
        _ => Err(refused()),
    }
}

/// The signature must verify, and its signed trusted comment must name this version, this target
/// and this archive: a validly signed archive of another release or another architecture is
/// refused too.
fn verify(plan: &Plan, key: &PublicKey, archive: &[u8], signature: &[u8]) -> Result<(), String> {
    let signature =
        std::str::from_utf8(signature).map_err(|_| "the signature file is not text".to_owned())?;
    let trusted = key
        .verify(archive, signature)
        .map_err(|error| format!("signature refused: {error}"))?;
    let comment = parse_trusted_comment(&trusted)?;
    let expected_file = archive_name(&plan.version, &plan.target);
    for (name, value, expected) in [
        ("version", &comment.version, plan.version.as_str()),
        ("target", &comment.target, plan.target.as_str()),
        ("file", &comment.file, expected_file.as_str()),
    ] {
        if value != expected {
            return Err(format!(
                "the signed {name} is {value}, not {expected}: refused"
            ));
        }
    }
    Ok(())
}

/// Extracts the two binaries into a staging folder, then renames it to `release_dir`.
fn install(archive: &[u8], plan: &Plan, bin_dir: &Path, release_dir: &Path) -> Result<(), String> {
    if fs::symlink_metadata(release_dir).is_ok() {
        return Err(format!(
            "{} already exists and is never overwritten; move it aside to install this release again",
            release_dir.display()
        ));
    }
    let staging = bin_dir.join(format!(".staging-{}-{}", plan.version, std::process::id()));
    fs::create_dir(&staging)
        .map_err(|error| format!("creating {} failed: {error}", staging.display()))?;
    let prefix = format!("assistant-{}-{}", plan.version, plan.target);
    extract(archive, &prefix, &staging)?;
    if fs::symlink_metadata(release_dir).is_ok() {
        return Err(format!(
            "{} appeared during the install",
            release_dir.display()
        ));
    }
    fs::rename(&staging, release_dir).map_err(|error| {
        format!(
            "moving the release into {} failed: {error}",
            release_dir.display()
        )
    })
}

/// Takes `<prefix>/assistant` and `<prefix>/assistant-n1-worker` out of the gzip tar archive, as
/// regular files only, and nothing else: no path from the archive is ever joined to the disk.
fn extract(archive: &[u8], prefix: &str, into: &Path) -> Result<(), String> {
    let mut found = BTreeSet::new();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let entries = tar
        .entries()
        .map_err(|error| format!("the archive is unreadable: {error}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|error| format!("the archive is unreadable: {error}"))?;
        let path = entry
            .path()
            .map_err(|error| format!("the archive is unreadable: {error}"))?
            .into_owned();
        let Some(name) = BINARIES
            .iter()
            .find(|name| path == Path::new(prefix).join(name))
        else {
            continue;
        };
        if !entry.header().entry_type().is_file() {
            return Err(format!(
                "{} in the archive is not a regular file",
                path.display()
            ));
        }
        if !found.insert(*name) {
            return Err(format!("{} appears twice in the archive", path.display()));
        }
        let target = into.join(name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o755);
        }
        let mut file = options
            .open(&target)
            .map_err(|error| format!("writing {} failed: {error}", target.display()))?;
        let copied = io::copy(&mut (&mut entry).take(MAX_BINARY_BYTES + 1), &mut file)
            .map_err(|error| format!("extracting {name} failed: {error}"))?;
        if copied > MAX_BINARY_BYTES {
            return Err(format!("{name} in the archive is too large"));
        }
        file.sync_all()
            .map_err(|error| format!("writing {} failed: {error}", target.display()))?;
    }
    match BINARIES.iter().find(|name| !found.contains(*name)) {
        Some(missing) => Err(format!("the archive has no {prefix}/{missing}")),
        None => Ok(()),
    }
}

/// Points `<bin_dir>/current` at `target` in one rename, so the unit never starts a half-made
/// pointer.
fn switch_pointer(bin_dir: &Path, target: &Path) -> io::Result<()> {
    let next = bin_dir.join(".current.next");
    if fs::symlink_metadata(&next).is_ok() {
        fs::remove_file(&next)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, &next)?;
    #[cfg(not(unix))]
    return Err(io::Error::other("the launch pointer needs a Unix symlink"));
    fs::rename(&next, bin_dir.join("current"))
}

/// The engine's pre-migration copies of `engine_db` (`engine.db.pre-migration-<from>-to-<to>.db`):
/// one that appears during an update is the copy the new release took before migrating.
fn migration_backups(engine_db: &Path) -> BTreeSet<OsString> {
    let (Some(parent), Some(name)) = (engine_db.parent(), engine_db.file_name()) else {
        return BTreeSet::new();
    };
    let mut prefix = name.to_owned();
    prefix.push(".pre-migration-");
    let prefix = prefix.to_string_lossy().into_owned();
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|file| {
            let file = file.to_string_lossy();
            file.starts_with(&prefix) && file.ends_with(".db")
        })
        .collect()
}

/// Moves the migrated database (and its WAL, shared memory and migration marker) aside, puts the
/// pre-migration copy in its place, and renames that copy so the next migration can take a new
/// one. Nothing is deleted.
fn restore_database(engine_db: &Path, backup: &Path, version: &str) -> io::Result<()> {
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp();
    let with = |path: &Path, suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    for suffix in ["", "-wal", "-shm", ".migration-in-progress"] {
        let file = with(engine_db, suffix);
        if fs::symlink_metadata(&file).is_ok() {
            fs::rename(
                &file,
                with(&file, &format!(".failed-update-{version}-{stamp}")),
            )?;
        }
    }
    fs::copy(backup, engine_db)?;
    fs::File::open(engine_db)?.sync_all()?;
    fs::rename(backup, with(backup, ".restored"))
}

/// The real world: HTTP downloads, `systemctl --user` on the assistant's unit, and the health
/// route checked against the unit's main process.
pub struct SystemOperations {
    client: reqwest::Client,
    health_url: String,
}

impl SystemOperations {
    pub fn new(health_url: String) -> Self {
        let client = reqwest::Client::builder()
            .timeout(DOWNLOAD_TIMEOUT)
            .connect_timeout(Duration::from_secs(15))
            .user_agent(concat!("withnav-assistant/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self { client, health_url }
    }

    fn systemctl(verb: &str) -> Result<(), String> {
        let output = std::process::Command::new("systemctl")
            .args(["--user", verb, crate::service::UNIT_NAME])
            .output()
            .map_err(|error| format!("systemctl could not run: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        }
    }

    /// The executable of the unit's main process, as the kernel resolved it at exec time.
    fn main_executable() -> Option<PathBuf> {
        let output = std::process::Command::new("systemctl")
            .args(["--user", "show", "-p", "MainPID", "--value"])
            .arg(crate::service::UNIT_NAME)
            .output()
            .ok()?;
        let pid: u32 = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .ok()?;
        if pid == 0 {
            return None;
        }
        fs::read_link(format!("/proc/{pid}/exe")).ok()
    }
}

impl Operations for SystemOperations {
    async fn download(&mut self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        download(&self.client, url, limit).await
    }

    fn restart(&mut self) -> Result<(), String> {
        Self::systemctl("restart")
    }

    fn stop(&mut self) -> Result<(), String> {
        Self::systemctl("stop")
    }

    fn start(&mut self) -> Result<(), String> {
        Self::systemctl("start")
    }

    async fn healthy(&mut self, release_dir: &Path) -> bool {
        let Ok(expected) = fs::canonicalize(release_dir) else {
            return false;
        };
        let deadline = tokio::time::Instant::now() + HEALTH_DEADLINE;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let answered = self
                .client
                .get(&self.health_url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success());
            // The public health route names no release; the unit's main process does: the
            // update is healthy only once the answering host is the binary just installed.
            let running_new = Self::main_executable()
                .and_then(|exe| exe.parent().map(Path::to_path_buf))
                .is_some_and(|dir| dir == expected);
            if answered && running_new {
                return true;
            }
        }
        false
    }
}

/// Downloads `url`, refused beyond `limit` bytes or on any HTTP status other than success.
pub(crate) async fn download(
    client: &reqwest::Client,
    url: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("downloading {url} failed: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "downloading {url} failed: HTTP {}",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err(format!("{url} is larger than {limit} bytes: refused"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("downloading {url} failed: {error}"))?
    {
        if body.len() as u64 + chunk.len() as u64 > limit {
            return Err(format!("{url} is larger than {limit} bytes: refused"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The helper's entry point: applies `plan` on `home` with the real operations and the embedded
/// release key. Returns whether the update is done.
///
/// # Errors
/// The home's layout cannot be resolved; a refused update is a `false` with its status written.
pub async fn run(home: &Path, plan: Plan, health_url: String) -> anyhow::Result<bool> {
    let layout = Layout::of_home(home)?;
    let key = match super::signature::release_key() {
        Ok(key) => key,
        Err(error) => {
            let mut status = UpdateStatus::at(Step::Failed, &plan.version, &plan.from);
            status.failed_step = Some(Step::Signature);
            status.reason = Some(error.to_string());
            status.restored = Some(Restored::default());
            record(&layout, &status);
            return Ok(false);
        }
    };
    let mut ops = SystemOperations::new(health_url);
    let status = apply(&plan, &layout, &key, &mut ops).await;
    Ok(status.step == Step::Done)
}

#[cfg(test)]
mod tests;
