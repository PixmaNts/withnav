//! `bosco update-apply`: the detached helper that installs one release.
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

use assistant_engine::{migration_marker, pre_migration_copies};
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
const BINARIES: [&str; 2] = ["bosco", "bosco-n1-worker"];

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
    /// Whether the assistant's unit is confirmed stopped: engine.db is replaced only then, never
    /// under a process that may still write it.
    fn inactive(&mut self) -> bool;
    /// Whether the host answers its health route from the binary in `release_dir`, within the
    /// deadline.
    async fn healthy(&mut self, release_dir: &Path) -> bool;
    /// Says `line` in the journal of the helper's own unit.
    fn say(&mut self, line: &str);
}

/// Applies `plan` and returns the final status, written to the status file at every step.
/// Its end is one line of the journal, whatever it was.
/// `own_release` is the helper's own [`super::RELEASE`]: it installs only a strictly newer stable
/// release, whatever the host asked, so a stale or forged request can never downgrade.
pub(crate) async fn apply(
    plan: &Plan,
    layout: &Layout,
    key: &PublicKey,
    own_release: &str,
    ops: &mut impl Operations,
) -> UpdateStatus {
    let status = steps(plan, layout, key, own_release, ops).await;
    ops.say(&ending(&status));
    status
}

async fn steps(
    plan: &Plan,
    layout: &Layout,
    key: &PublicKey,
    own_release: &str,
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
        status.pointer = fs::read_link(layout.bin_dir.join("current"))
            .ok()
            .map(|target| target.display().to_string());
        record(layout, &status);
        status
    };

    report(Step::Download);
    let Some(wanted) = stable_version(&plan.version) else {
        return fail(
            Step::Download,
            format!("{} is not a stable release version", plan.version),
            Restored::default(),
        );
    };
    if stable_version(own_release).is_none_or(|own| wanted <= own) {
        return fail(
            Step::Download,
            format!(
                "{} is not newer than the running release {own_release}: refused",
                plan.version
            ),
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
    let sidecars_before = pre_migration_copies(&layout.engine_db);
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
    // Kept for inspection, out of the way: the same version can be installed again later. Only
    // once the pointer no longer names it, or the unit would start a missing folder.
    if !restored.pointer {
        return fail(step, reason, restored);
    }
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp();
    let failed_dir = layout
        .bin_dir
        .join(format!("{}.failed-{stamp}", plan.version));
    if let Err(error) =
        fs::rename(&release_dir, &failed_dir).and_then(|()| sync_dir(&layout.bin_dir))
    {
        tracing::warn!(%error, "moving the failed release folder aside failed");
    }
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
    let stopped = match ops.stop() {
        Ok(()) => ops.inactive(),
        Err(error) => {
            tracing::warn!(%error, "stopping the service before the rollback failed");
            false
        }
    };
    match switch_pointer(&layout.bin_dir, previous) {
        Ok(()) => restored.pointer = true,
        Err(error) => tracing::error!(%error, "restoring the launch pointer failed"),
    }
    let after = pre_migration_copies(&layout.engine_db);
    if let Some(backup) = after.difference(sidecars_before).next()
        && stopped
    {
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

/// How the update ended, in one line.
fn ending(status: &UpdateStatus) -> String {
    let unknown = || "an unknown version".to_owned();
    let from = status.from.clone().unwrap_or_else(unknown);
    let version = status.version.clone().unwrap_or_else(unknown);
    if status.step == Step::Done {
        return format!("update from {from} to {version} done");
    }
    let step = match status.failed_step {
        Some(Step::Signature) => "signature",
        Some(Step::Install) => "install",
        Some(Step::Restart) => "restart",
        Some(Step::Health) => "health",
        _ => "download",
    };
    // One line whatever the reason holds: the error of `systemctl` can span several.
    let reason = status.reason.as_deref().unwrap_or("no reason given");
    let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let running = match &status.restored {
        Some(restored) if restored.previous_running => format!("; {from} runs again"),
        _ if matches!(status.failed_step, Some(Step::Restart | Step::Health)) => {
            format!("; {from} does not answer")
        }
        _ => format!("; {from} was left as it is"),
    };
    format!("update from {from} to {version} failed at {step}: {reason}{running}")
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
/// workflow and `scripts/sign-bosco-release.sh` write only this form, so anything else was not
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
    let prefix = format!("bosco-{}-{}", plan.version, plan.target);
    let moved = extract(archive, &prefix, &staging).and_then(|()| {
        if fs::symlink_metadata(release_dir).is_ok() {
            return Err(format!(
                "{} appeared during the install",
                release_dir.display()
            ));
        }
        fs::rename(&staging, release_dir)
            .and_then(|()| sync_dir(bin_dir))
            .map_err(|error| {
                format!(
                    "moving the release into {} failed: {error}",
                    release_dir.display()
                )
            })
    });
    if moved.is_err() && fs::symlink_metadata(&staging).is_ok() {
        // The helper's own half-extracted folder: nothing else ever lives under this name.
        if let Err(error) = fs::remove_dir_all(&staging) {
            tracing::warn!(%error, "removing the staging folder failed");
        }
    }
    moved
}

/// Makes a rename inside `dir` durable: without it a power cut can bring back the old name.
fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// Takes `<prefix>/bosco` and `<prefix>/bosco-n1-worker` out of the gzip tar archive, as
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
    link_pointer(target, &next)?;
    fs::rename(&next, bin_dir.join("current"))?;
    sync_dir(bin_dir)
}

#[cfg(unix)]
fn link_pointer(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Updates apply to the Linux service install only; elsewhere there is no pointer to switch.
#[cfg(not(unix))]
fn link_pointer(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::other("the launch pointer needs a Unix symlink"))
}

/// Puts the pre-migration backup back as engine.db, which exists at every instant: the engine
/// starts an empty database when it finds none. The backup is copied beside it
/// (`engine.db.restoring`, synced), the migrated database takes its WAL in and is kept under a
/// second name, its WAL and shared memory are moved aside, and the copy is renamed over it. A
/// failure leaves the migrated database where it was. The migration marker goes last, so it still
/// refuses a start until the copy is in. The backup is renamed so the next migration can take a new
/// one. Nothing is deleted.
fn restore_database(engine_db: &Path, backup: &Path, version: &str) -> io::Result<()> {
    let stamp = time::OffsetDateTime::now_utc().unix_timestamp();
    let with = |path: &Path, suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let failed = |path: &Path| with(path, &format!(".failed-update-{version}-{stamp}"));
    let restoring = with(engine_db, ".restoring");
    if let Err(error) =
        fs::copy(backup, &restoring).and_then(|_| fs::File::open(&restoring)?.sync_all())
    {
        if fs::symlink_metadata(&restoring).is_ok() {
            // Only the copy this function just started; the backup itself is untouched.
            let _ = fs::remove_file(&restoring);
        }
        return Err(error);
    }
    // Without it, a cut once the WAL is aside would start the previous release on a database that
    // misses its last writes, without a word.
    if let Err(error) = fold_log(engine_db) {
        tracing::warn!(%error, "engine.db could not take its log in; both are moved aside as they are");
    }
    if fs::symlink_metadata(engine_db).is_ok() {
        fs::hard_link(engine_db, failed(engine_db))?;
    }
    let mut aside = Vec::new();
    let replaced = ["-wal", "-shm"]
        .into_iter()
        .map(|suffix| with(engine_db, suffix))
        .filter(|file| fs::symlink_metadata(file).is_ok())
        .try_for_each(|file| {
            fs::rename(&file, failed(&file))?;
            aside.push(file);
            Ok::<_, io::Error>(())
        })
        .and_then(|()| fs::rename(&restoring, engine_db));
    if let Err(error) = replaced {
        // The migrated database stays in use: give it its log back.
        for file in aside {
            if let Err(error) = fs::rename(failed(&file), &file) {
                tracing::error!(%error, file = %file.display(), "putting a database file back failed");
            }
        }
        // It keeps one name: SQLite looks for another log under the second one, and a backup the
        // running host takes then fails on it.
        let _ = fs::remove_file(failed(engine_db));
        return Err(error);
    }
    let marker = migration_marker(engine_db);
    if fs::symlink_metadata(&marker).is_ok() {
        fs::rename(&marker, failed(&marker))?;
    }
    fs::rename(backup, with(backup, ".restored"))?;
    match engine_db.parent() {
        Some(parent) => sync_dir(parent),
        None => Ok(()),
    }
}

/// Copies the write-ahead log of the stopped database at `path` into it, so that the file alone
/// holds everything.
fn fold_log(path: &Path) -> rusqlite::Result<()> {
    use rusqlite::{Connection, OpenFlags, config::DbConfig};
    let database = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // Alone on it, SQLite lays down no shared memory; and closing it must not delete a log it
    // could not read.
    database.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    database.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    database.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
}

/// The real world: HTTP downloads, `systemctl --user` on the assistant's unit, and the health
/// route checked against the unit's main process.
pub struct SystemOperations {
    client: reqwest::Client,
    /// The health probe goes to the host's own loopback listener, which serves plain HTTP: it
    /// gets a client of its own, so the download client can refuse anything but HTTPS.
    health_client: reqwest::Client,
    health_url: String,
}

impl SystemOperations {
    pub fn new(health_url: String) -> Self {
        let client = reqwest::Client::builder()
            .https_only(!cfg!(debug_assertions))
            .timeout(DOWNLOAD_TIMEOUT)
            .connect_timeout(Duration::from_secs(15))
            .user_agent(concat!("bosco/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        // The health probe asks this host's own listener; a redirect would send it elsewhere.
        let health_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            client,
            health_client,
            health_url,
        }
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

/// Printed on stderr rather than logged: `BOSCO_LOG` keeps only warnings by default, and a success
/// matters as much as a failure to whoever reads the journal later.
fn say(line: &str) {
    eprintln!("{line}");
}

impl Operations for SystemOperations {
    fn say(&mut self, line: &str) {
        say(line);
    }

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

    fn inactive(&mut self) -> bool {
        // Only a state systemd names: a systemctl that could not answer is not "stopped".
        std::process::Command::new("systemctl")
            .args(["--user", "is-active", crate::service::UNIT_NAME])
            .output()
            .is_ok_and(|output| {
                matches!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    "inactive" | "failed"
                )
            })
    }

    async fn healthy(&mut self, release_dir: &Path) -> bool {
        let Ok(expected) = fs::canonicalize(release_dir) else {
            return false;
        };
        let deadline = tokio::time::Instant::now() + HEALTH_DEADLINE;
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let answered = self
                .health_client
                .get(&self.health_url)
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
    super::check::check_url(url)?;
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
            say(&ending(&status));
            return Ok(false);
        }
    };
    let mut ops = SystemOperations::new(health_url);
    let status = apply(&plan, &layout, &key, super::RELEASE, &mut ops).await;
    Ok(status.step == Step::Done)
}

// The fixtures lay the `current` pointer down as a symlink, which only the Linux install has.
#[cfg(all(test, unix))]
mod tests;
