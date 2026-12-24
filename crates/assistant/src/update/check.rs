//! Whether this host may update itself, and which release it is offered.
//!
//! Updates are offered only to a release build ([`super::RELEASE`] not `dev`) that embeds the
//! owner's release key, runs under the systemd user unit, and whose unit starts it through the
//! home's launch pointer. Anything else is reported as one disabled reason the screen explains;
//! nothing is fetched then.
//!
//! The offer comes from the GitHub Releases API: stable releases only (neither a draft nor a
//! pre-release, a plain `X.Y.Z` tag), strictly newer than the running release, with an archive and
//! its signature for this target. Never a downgrade. One answer is kept six hours; a failure is
//! reported in the answer and kept five minutes, never fatal to the host.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::status::{self, Step, UpdateStatus};
use super::{archive_name, stable_version};

/// How long a successful answer of the releases API is reused.
pub const CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);
/// How long a failed check is reused before the API is asked again.
pub const FAILURE_TTL: Duration = Duration::from_secs(5 * 60);
/// How often a host on which updates are enabled checks in the background.
pub const DAILY: Duration = Duration::from_secs(24 * 60 * 60);
/// The releases API answer is a JSON list of a few releases; anything larger is not it.
const MAX_RELEASES_BYTES: usize = 4 * 1024 * 1024;
/// A release's notes as shown on the screen; the rest of a longer body is cut.
const MAX_NOTES_CHARS: usize = 16 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Why updates are disabled on this host.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DisabledReason {
    /// A build made outside the release workflow.
    DevBuild,
    /// Built by the Nix package: the system's configuration updates it.
    NixPackage,
    /// `release.pub` is still the placeholder: no download could be verified.
    NoReleaseKey,
    /// Not running under the systemd user unit (a terminal, tmux): restart by hand.
    NotUnderService,
    /// The unit starts a fixed binary path instead of the launch pointer: reinstall it once.
    ServiceOutdated,
}

/// Whether this host may update itself.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Channel {
    Enabled,
    Disabled {
        reason: DisabledReason,
        detail: String,
        /// For `service_outdated`: the commands that rewrite the unit around the pointer.
        #[serde(skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
}

/// What the host knows about the service it runs under.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ServiceProbe {
    /// This process belongs to [`crate::service::UNIT_NAME`]'s cgroup.
    pub under_unit: bool,
    /// The unit file starts this home through `bin/current`, which exists.
    pub unit_uses_pointer: bool,
    /// The commands that reinstall the unit for this home and listen address.
    pub reinstall_command: String,
}

impl ServiceProbe {
    /// Reads `/proc/self/cgroup` and the unit file. A host without a home (`serve` on the user's
    /// directories) is never under the unit: `install-service` always names a home.
    pub fn detect(home: Option<&Path>, listen: SocketAddr) -> Self {
        let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let unit = crate::service::unit_path()
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok());
        let binary = std::env::current_exe()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| "bosco".to_owned());
        Self {
            under_unit: home.is_some() && under_unit(&cgroup),
            unit_uses_pointer: match (home, unit) {
                (Some(home), Some(unit)) => crate::service::unit_uses_pointer(home, &unit),
                _ => false,
            },
            reinstall_command: home
                .map(|home| reinstall_command(&binary, home, listen))
                .unwrap_or_default(),
        }
    }
}

/// Whether one line of `/proc/self/cgroup` puts this process in the unit's cgroup
/// (`0::/user.slice/user-1000.slice/user@1000.service/app.slice/bosco.service`).
/// A process started from a terminal or tmux sits in a session scope instead.
pub fn under_unit(cgroup: &str) -> bool {
    cgroup.lines().any(|line| {
        line.rsplit(':')
            .next()
            .and_then(|path| path.rsplit('/').next())
            .is_some_and(|leaf| leaf == crate::service::UNIT_NAME)
    })
}

/// The commands that rewrite the unit through the launch pointer, keeping the listen address.
pub fn reinstall_command(binary: &str, home: &Path, listen: SocketAddr) -> String {
    format!(
        "{} --home {} install-service --force --listen {listen} && systemctl --user daemon-reload && systemctl --user restart bosco",
        shell_word(binary),
        shell_word(&home.display().to_string())
    )
}

fn shell_word(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+'))
    {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// The channel for a build of `current`, with or without a release key, under `service`.
pub fn channel(current: &str, key_present: bool, service: &ServiceProbe) -> Channel {
    let disabled = |reason, detail: &str, command: Option<String>| Channel::Disabled {
        reason,
        detail: detail.to_owned(),
        command,
    };
    if stable_version(current).is_none() {
        return disabled(
            DisabledReason::DevBuild,
            "a build made outside the release workflow is never updated",
            None,
        );
    }
    if !key_present {
        return disabled(
            DisabledReason::NoReleaseKey,
            "no release key configured: no download could be verified",
            None,
        );
    }
    if !service.under_unit {
        return disabled(
            DisabledReason::NotUnderService,
            "not running under the systemd user unit: install a release and restart by hand",
            None,
        );
    }
    if !service.unit_uses_pointer {
        return disabled(
            DisabledReason::ServiceOutdated,
            "the unit does not start Bosco through bin/current: reinstall it once",
            Some(service.reinstall_command.clone()),
        );
    }
    Channel::Enabled
}

/// One release of the GitHub Releases API, as far as the updater reads it.
#[derive(Clone, Debug, Deserialize)]
pub struct GithubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<GithubAsset>,
}

/// One asset of a release.
#[derive(Clone, Debug, Deserialize)]
pub struct GithubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// A release offered to this host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Offer {
    pub version: String,
    /// The release body: the CHANGELOG section the release workflow publishes.
    pub notes: String,
    pub published_at: Option<String>,
    /// The archive's size in bytes, as the API reports it.
    pub size: u64,
    #[serde(skip)]
    pub archive_url: String,
    #[serde(skip)]
    pub signature_url: String,
}

/// The newest stable release strictly newer than `current` with an archive and its signature for
/// `target`, or `None`.
pub fn newest_offer(releases: &[GithubRelease], current: &str, target: &str) -> Option<Offer> {
    let current = stable_version(current)?;
    releases
        .iter()
        .filter(|release| !release.draft && !release.prerelease)
        .filter_map(|release| {
            let version = stable_version(&release.tag_name)?;
            if version <= current {
                return None;
            }
            let name = release.tag_name.trim_start_matches('v');
            let archive = archive_name(name, target);
            let signature = format!("{archive}.minisig");
            let asset = |wanted: &str| release.assets.iter().find(|asset| asset.name == wanted);
            let (archive, signature) = (asset(&archive)?, asset(&signature)?);
            let notes: String = release
                .body
                .as_deref()
                .unwrap_or_default()
                .chars()
                .take(MAX_NOTES_CHARS)
                .collect();
            Some((
                version,
                Offer {
                    version: name.to_owned(),
                    notes,
                    published_at: release.published_at.clone(),
                    size: archive.size,
                    archive_url: archive.browser_download_url.clone(),
                    signature_url: signature.browser_download_url.clone(),
                },
            ))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, offer)| offer)
}

/// The answer of `GET /api/v1/admin/update`.
#[derive(Clone, Debug, Serialize)]
pub struct UpdateView {
    pub current: String,
    pub channel: Channel,
    pub latest: Option<Offer>,
    pub available: bool,
    /// When the releases API was last asked (RFC 3339), if it was.
    pub checked_at: Option<String>,
    /// Why the last check failed, if it did.
    pub error: Option<String>,
}

/// Starts the detached helper that applies one update.
pub trait Launcher: Send + Sync {
    /// Starts the helper for `request` and returns once it runs on its own.
    ///
    /// # Errors
    /// The helper could not be started; nothing was changed.
    fn launch(&self, request: &LaunchRequest) -> Result<(), String>;

    /// Whether a helper is running now. Its unit, not the age of the status file, says so: a
    /// download may legitimately take twenty minutes, and a helper that died says nothing.
    fn helper_active(&self) -> bool;
}

/// What the helper is started with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchRequest {
    pub home: PathBuf,
    pub version: String,
    pub from: String,
    pub archive_url: String,
    pub signature_url: String,
    pub health_url: String,
}

/// Why an install was refused.
#[derive(Debug, Eq, PartialEq)]
pub enum InstallRefusal {
    /// Updates are disabled on this host.
    Unavailable,
    /// The version asked is not the one offered (anymore).
    NotOffered,
    /// Another update is still running.
    Running,
    /// The helper could not be started.
    Launch(String),
    /// The status file could not be written.
    Status(String),
}

#[derive(Clone)]
struct Checked {
    at: Instant,
    wall: Option<String>,
    result: Result<Option<Offer>, String>,
}

/// Everything the updater needs from its host.
pub struct UpdaterConfig {
    pub current: String,
    /// The version a package was made from (`BOSCO_PACKAGE_VERSION`), for a build that is no
    /// release.
    pub package: Option<String>,
    pub target: String,
    pub key_present: bool,
    pub service: ServiceProbe,
    pub releases_url: String,
    pub home: Option<PathBuf>,
    pub status_path: Option<PathBuf>,
    pub health_url: String,
    pub launcher: Arc<dyn Launcher>,
}

/// The host's updater: the channel, the cached offer and the install it starts.
pub struct Updater {
    config: UpdaterConfig,
    channel: Channel,
    client: reqwest::Client,
    cache: tokio::sync::Mutex<Option<Checked>>,
    /// Held across a whole install: two requests must never both pass the checks and launch.
    install_lock: tokio::sync::Mutex<()>,
}

impl Updater {
    pub fn new(mut config: UpdaterConfig) -> Self {
        let mut channel = channel(&config.current, config.key_present, &config.service);
        // The owner reads the package's version instead of « dev »; the channel stays disabled.
        if config.current == super::DEV_RELEASE
            && let Some(version) = config.package.clone()
        {
            config.current = version;
            channel = Channel::Disabled {
                reason: DisabledReason::NixPackage,
                detail: "installed by a Nix package: NixOS updates it".to_owned(),
                command: None,
            };
        }
        let client = reqwest::Client::builder()
            .https_only(!cfg!(debug_assertions))
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("bosco/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self {
            config,
            channel,
            client,
            cache: tokio::sync::Mutex::new(None),
            install_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// The updater of a host run outside any home: this build's channel, never enabled.
    pub fn unconfigured() -> Self {
        Self::new(UpdaterConfig {
            current: super::RELEASE.to_owned(),
            package: option_env!("BOSCO_PACKAGE_VERSION").map(str::to_owned),
            target: super::TARGET.to_owned(),
            key_present: super::signature::release_key().is_ok(),
            service: ServiceProbe::default(),
            releases_url: super::RELEASES_URL.to_owned(),
            home: None,
            status_path: None,
            health_url: String::new(),
            launcher: Arc::new(SystemdLauncher),
        })
    }

    /// The updater of `serve` on `home` (when given), listening on `listen`.
    pub fn for_host(home: Option<&Path>, data_dir: &Path, listen: SocketAddr) -> Self {
        let health_ip = if listen.ip().is_unspecified() {
            if listen.is_ipv4() {
                std::net::IpAddr::from([127, 0, 0, 1])
            } else {
                std::net::IpAddr::from(std::net::Ipv6Addr::LOCALHOST)
            }
        } else {
            listen.ip()
        };
        Self::new(UpdaterConfig {
            current: super::RELEASE.to_owned(),
            package: option_env!("BOSCO_PACKAGE_VERSION").map(str::to_owned),
            target: super::TARGET.to_owned(),
            key_present: super::signature::release_key().is_ok(),
            service: ServiceProbe::detect(home, listen),
            releases_url: super::RELEASES_URL.to_owned(),
            home: home.map(Path::to_path_buf),
            status_path: Some(status::path(data_dir)),
            health_url: format!(
                "http://{}/api/v1/health",
                SocketAddr::new(health_ip, listen.port())
            ),
            launcher: Arc::new(SystemdLauncher),
        })
    }

    pub fn channel(&self) -> &Channel {
        &self.channel
    }

    /// The channel, and the offer when enabled: from the cache unless it expired or `refresh`.
    pub async fn view(&self, refresh: bool) -> UpdateView {
        let mut view = UpdateView {
            current: self.config.current.clone(),
            channel: self.channel.clone(),
            latest: None,
            available: false,
            checked_at: None,
            error: None,
        };
        if self.channel != Channel::Enabled {
            return view;
        }
        let checked = self.checked(refresh).await;
        view.checked_at = checked.wall;
        match checked.result {
            Ok(offer) => {
                view.available = offer.is_some();
                view.latest = offer;
            }
            Err(error) => view.error = Some(error),
        }
        view
    }

    async fn checked(&self, refresh: bool) -> Checked {
        let mut cache = self.cache.lock().await;
        if let Some(checked) = cache.as_ref() {
            let ttl = if checked.result.is_ok() {
                CACHE_TTL
            } else {
                FAILURE_TTL
            };
            if !refresh && checked.at.elapsed() < ttl {
                return checked.clone();
            }
        }
        let result = self
            .fetch()
            .await
            .map(|releases| newest_offer(&releases, &self.config.current, &self.config.target));
        if let Err(error) = &result {
            tracing::warn!(%error, "checking for a Bosco release failed");
        }
        let checked = Checked {
            at: Instant::now(),
            wall: time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .ok(),
            result,
        };
        *cache = Some(checked.clone());
        checked
    }

    async fn fetch(&self) -> Result<Vec<GithubRelease>, String> {
        check_url(&self.config.releases_url)?;
        let mut response = self
            .client
            .get(&self.config.releases_url)
            .query(&[("per_page", "30")])
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
            .map_err(|error| format!("the releases API did not answer: {error}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "the releases API answered HTTP {}",
                response.status().as_u16()
            ));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| format!("the releases API answer was cut: {error}"))?
        {
            if body.len() + chunk.len() > MAX_RELEASES_BYTES {
                return Err("the releases API answer is too large".to_owned());
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body)
            .map_err(|error| format!("the releases API answer is not a release list: {error}"))
    }

    /// The current update's progress, `idle` when none was ever started; an in-progress step
    /// whose helper no longer runs is marked `stale`.
    pub fn status(&self) -> UpdateStatus {
        let mut status = self
            .config
            .status_path
            .as_deref()
            .and_then(|path| match status::read(path) {
                Ok(status) => status,
                Err(error) => {
                    tracing::warn!(%error, "reading the update status failed");
                    None
                }
            })
            .unwrap_or_else(UpdateStatus::idle);
        status.stale = status.step.in_progress() && !self.config.launcher.helper_active();
        status
    }

    /// At start: an update still in progress whose helper no longer runs was interrupted (the
    /// machine rebooted, the helper was killed). It is recorded as failed at the step it reached,
    /// with where `bin/current` really points, so the screen stops showing a step that will never
    /// move and offers the install again.
    pub fn recover_interrupted(&self) {
        let (Some(status_path), Some(home)) = (
            self.config.status_path.as_deref(),
            self.config.home.as_deref(),
        ) else {
            return;
        };
        let current = self.status();
        if !current.stale {
            return;
        }
        let mut failed = UpdateStatus::at(
            Step::Failed,
            current.version.as_deref().unwrap_or_default(),
            current.from.as_deref().unwrap_or_default(),
        );
        failed.failed_step = Some(current.step);
        failed.reason = Some("interrupted: the update helper stopped before finishing".to_owned());
        failed.pointer = std::fs::read_link(crate::service::launch_pointer(home))
            .ok()
            .map(|target| target.display().to_string());
        if let Err(error) = status::write(status_path, &failed) {
            tracing::warn!(%error, "recording the interrupted update failed");
        }
    }

    /// Starts installing `version`: only the release currently offered, while no other update
    /// runs. Returns the first status the helper continues from.
    ///
    /// # Errors
    /// One [`InstallRefusal`]; nothing was started then.
    pub async fn install(&self, version: &str) -> Result<UpdateStatus, InstallRefusal> {
        let (Channel::Enabled, Some(home), Some(status_path)) = (
            &self.channel,
            self.config.home.as_deref(),
            self.config.status_path.as_deref(),
        ) else {
            return Err(InstallRefusal::Unavailable);
        };
        let _installing = self.install_lock.lock().await;
        if self.config.launcher.helper_active() {
            return Err(InstallRefusal::Running);
        }
        let offer = match self.checked(false).await.result {
            Ok(Some(offer)) if offer.version == version => offer,
            _ => return Err(InstallRefusal::NotOffered),
        };
        let first = UpdateStatus::at(Step::Download, &offer.version, &self.config.current);
        status::write(status_path, &first)
            .map_err(|error| InstallRefusal::Status(error.to_string()))?;
        let request = LaunchRequest {
            home: home.to_path_buf(),
            version: offer.version.clone(),
            from: self.config.current.clone(),
            archive_url: offer.archive_url,
            signature_url: offer.signature_url,
            health_url: self.config.health_url.clone(),
        };
        if let Err(error) = self.config.launcher.launch(&request) {
            // A helper of another host process (or one started by hand) holds the unit name: its
            // status is the one to keep, never overwritten by this refusal.
            if self.config.launcher.helper_active() {
                return Err(InstallRefusal::Running);
            }
            let mut failed = UpdateStatus::at(Step::Failed, &offer.version, &self.config.current);
            failed.failed_step = Some(Step::Download);
            failed.reason = Some(format!("the update helper could not start: {error}"));
            failed.restored = Some(Default::default());
            if let Err(error) = status::write(status_path, &failed) {
                tracing::warn!(%error, "recording the failed update start failed");
            }
            return Err(InstallRefusal::Launch(error));
        }
        Ok(first)
    }

    /// Checks for a release once a day while the host runs, so the header shows an update the
    /// owner did not go looking for. Returns at once when updates are disabled.
    pub async fn run_daily(self: Arc<Self>) {
        if self.channel != Channel::Enabled {
            return;
        }
        loop {
            let _ = self.checked(true).await;
            tokio::time::sleep(DAILY).await;
        }
    }
}

/// Release downloads and the releases API go over HTTPS only. A debug build (tests, never a
/// release: the release workflow builds `--release`, and a `dev` build is never updated) may also
/// reach a plain-HTTP loopback fixture.
pub(crate) fn check_url(url: &str) -> Result<(), String> {
    let parsed =
        reqwest::Url::parse(url).map_err(|error| format!("{url} is not a URL: {error}"))?;
    let loopback_fixture = cfg!(debug_assertions)
        && parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if parsed.scheme() == "https" || loopback_fixture {
        Ok(())
    } else {
        Err(format!("{url} is not HTTPS: refused"))
    }
}

/// Starts the helper as a transient systemd user service (`systemd-run --user --unit=…`): the
/// helper must outlive the restart of the assistant's own unit, and a process of that unit, even
/// in its own process group, is killed with the unit's cgroup when the unit restarts. The fixed
/// transient unit name also refuses a second helper while one runs.
pub struct SystemdLauncher;

/// The transient unit the helper runs in.
pub const HELPER_UNIT: &str = "bosco-update";

impl Launcher for SystemdLauncher {
    fn launch(&self, request: &LaunchRequest) -> Result<(), String> {
        let binary = std::env::current_exe()
            .map_err(|error| format!("cannot resolve the bosco binary: {error}"))?;
        let output = std::process::Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet"])
            .arg(format!("--unit={HELPER_UNIT}"))
            .arg("--")
            .arg(binary)
            .arg("--home")
            .arg(&request.home)
            .arg("update-apply")
            .args(["--version", &request.version])
            .args(["--from", &request.from])
            .args(["--archive-url", &request.archive_url])
            .args(["--signature-url", &request.signature_url])
            .args(["--health-url", &request.health_url])
            .output()
            .map_err(|error| format!("systemd-run could not run: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "systemd-run failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    fn helper_active(&self) -> bool {
        std::process::Command::new("systemctl")
            .args(["--user", "is-active", "--quiet", HELPER_UNIT])
            .status()
            .is_ok_and(|status| status.success())
    }
}

#[cfg(test)]
mod tests;
