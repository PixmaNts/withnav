use std::sync::Mutex;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const TARGET: &str = "x86_64-unknown-linux-musl";

fn enabled_service() -> ServiceProbe {
    ServiceProbe {
        under_unit: true,
        unit_uses_pointer: true,
        reinstall_command: "assistant --home /h install-service --force".to_owned(),
    }
}

fn release(tag: &str, prerelease: bool, draft: bool) -> Value {
    let version = tag.trim_start_matches('v');
    let archive = format!("assistant-{version}-{TARGET}.tar.gz");
    json!({
        "tag_name": tag,
        "draft": draft,
        "prerelease": prerelease,
        "body": format!("## {version}\n- notes of {version}"),
        "published_at": "2026-12-18T10:00:00Z",
        "assets": [
            {"name": archive, "browser_download_url": format!("https://example/{archive}"), "size": 14_200_000},
            {"name": format!("{archive}.minisig"), "browser_download_url": format!("https://example/{archive}.minisig"), "size": 300},
            {"name": format!("assistant-{version}-aarch64-unknown-linux-musl.tar.gz"), "browser_download_url": "https://example/other", "size": 1}
        ]
    })
}

#[derive(Default)]
struct RecordingLauncher {
    launched: Mutex<Vec<LaunchRequest>>,
    refuse: bool,
}

impl Launcher for RecordingLauncher {
    fn launch(&self, request: &LaunchRequest) -> Result<(), String> {
        if self.refuse {
            return Err("systemd-run failed: no user manager".to_owned());
        }
        self.launched.lock().unwrap().push(request.clone());
        Ok(())
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    server: MockServer,
    status_path: PathBuf,
    launcher: Arc<RecordingLauncher>,
}

impl Setup {
    async fn new(releases: ResponseTemplate) -> Self {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/releases"))
            .respond_with(releases)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let status_path = status::path(&dir.path().join("data"));
        Self {
            _dir: dir,
            server,
            status_path,
            launcher: Arc::new(RecordingLauncher::default()),
        }
    }

    fn updater(&self, current: &str) -> Updater {
        Updater::new(UpdaterConfig {
            current: current.to_owned(),
            target: TARGET.to_owned(),
            key_present: true,
            service: enabled_service(),
            releases_url: format!("{}/releases", self.server.uri()),
            home: Some(PathBuf::from("/h")),
            status_path: Some(self.status_path.clone()),
            health_url: "http://127.0.0.1:8711/api/v1/health".to_owned(),
            launcher: self.launcher.clone(),
        })
    }

    async fn requests(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }
}

#[test]
fn a_dev_build_is_disabled_before_anything_else() {
    let channel = channel("dev", false, &ServiceProbe::default());
    assert_eq!(
        serde_json::to_value(&channel).unwrap(),
        json!({"state": "disabled", "reason": "dev_build", "detail": "a build made outside the release workflow is never updated"})
    );
}

#[test]
fn a_release_without_key_is_disabled() {
    assert!(matches!(
        channel("0.1.0", false, &enabled_service()),
        Channel::Disabled {
            reason: DisabledReason::NoReleaseKey,
            command: None,
            ..
        }
    ));
}

#[test]
fn a_release_outside_the_unit_is_restarted_by_hand() {
    let service = ServiceProbe {
        under_unit: false,
        ..enabled_service()
    };
    assert!(matches!(
        channel("0.1.0", true, &service),
        Channel::Disabled {
            reason: DisabledReason::NotUnderService,
            command: None,
            ..
        }
    ));
}

#[test]
fn a_unit_without_the_pointer_asks_for_the_reinstall_command() {
    let service = ServiceProbe {
        unit_uses_pointer: false,
        ..enabled_service()
    };
    assert_eq!(
        channel("0.1.0", true, &service),
        Channel::Disabled {
            reason: DisabledReason::ServiceOutdated,
            detail: "the unit does not start the assistant through bin/current: reinstall it once"
                .to_owned(),
            command: Some("assistant --home /h install-service --force".to_owned()),
        }
    );
    assert_eq!(channel("0.1.0", true, &enabled_service()), Channel::Enabled);
}

#[test]
fn the_unit_is_recognised_from_the_cgroup_and_a_terminal_is_not() {
    assert!(under_unit(
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/withnav-assistant.service\n"
    ));
    assert!(!under_unit(
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/tmux-spawn-1.scope\n"
    ));
    assert!(!under_unit(
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/withnav-assistant-update.service\n"
    ));
    assert!(!under_unit(""));
}

#[test]
fn the_reinstall_command_keeps_the_home_and_the_listen_address() {
    assert_eq!(
        reinstall_command(
            "/h/bin/0.1.0/assistant",
            Path::new("/srv/my home"),
            "127.0.0.1:9000".parse().unwrap()
        ),
        "/h/bin/0.1.0/assistant --home '/srv/my home' install-service --force --listen 127.0.0.1:9000 && systemctl --user daemon-reload && systemctl --user restart withnav-assistant"
    );
}

#[tokio::test]
async fn a_disabled_channel_never_asks_the_releases_api() {
    let setup = Setup::new(ResponseTemplate::new(200).set_body_json(json!([]))).await;
    let updater = Updater::new(UpdaterConfig {
        current: "dev".to_owned(),
        ..setup.updater("0.1.0").config
    });

    let view = updater.view(true).await;

    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        json!({
            "current": "dev",
            "channel": {"state": "disabled", "reason": "dev_build", "detail": "a build made outside the release workflow is never updated"},
            "latest": null, "available": false, "checked_at": null, "error": null
        })
    );
    assert_eq!(setup.requests().await, 0);
    assert_eq!(
        updater.install("0.2.0").await,
        Err(InstallRefusal::Unavailable)
    );
}

#[tokio::test]
async fn the_newest_stable_release_is_offered_and_cached() {
    let setup = Setup::new(ResponseTemplate::new(200).set_body_json(json!([
        release("v0.3.0-rc.1", false, false),
        release("v0.4.0", true, false),
        release("v0.5.0", false, true),
        release("v0.2.1", false, false),
        release("v0.2.0", false, false),
        release("v0.1.0", false, false),
        release("v0.0.9", false, false),
    ])))
    .await;
    let updater = setup.updater("0.1.0");

    let view = serde_json::to_value(updater.view(false).await).unwrap();

    assert_eq!(view["available"], true);
    assert_eq!(view["channel"], json!({"state": "enabled"}));
    assert_eq!(
        view["latest"],
        json!({"version": "0.2.1", "notes": "## 0.2.1\n- notes of 0.2.1", "published_at": "2026-12-18T10:00:00Z", "size": 14_200_000})
    );
    assert_eq!(view["error"], Value::Null);
    assert!(view["checked_at"].is_string());
    let _ = updater.view(false).await;
    assert_eq!(
        setup.requests().await,
        1,
        "a second read within six hours is cached"
    );
    let _ = updater.view(true).await;
    assert_eq!(setup.requests().await, 2, "a refresh asks again");
}

#[tokio::test]
async fn older_and_equal_releases_are_never_offered() {
    let setup = Setup::new(ResponseTemplate::new(200).set_body_json(json!([
        release("v0.2.0", false, false),
        release("v0.1.9", false, false),
        release("v0.3.0", true, false),
    ])))
    .await;

    let view = setup.updater("0.2.0").view(false).await;

    assert!(!view.available);
    assert_eq!(view.latest, None);
    assert_eq!(view.error, None);
}

#[tokio::test]
async fn a_release_without_this_targets_signature_is_not_offered() {
    let mut unsigned = release("v0.2.0", false, false);
    unsigned["assets"].as_array_mut().unwrap().remove(1);
    let setup = Setup::new(ResponseTemplate::new(200).set_body_json(json!([unsigned]))).await;

    let view = setup.updater("0.1.0").view(false).await;

    assert!(!view.available);
}

#[tokio::test]
async fn a_failing_releases_api_is_reported_not_fatal() {
    let setup = Setup::new(ResponseTemplate::new(503)).await;
    let updater = setup.updater("0.1.0");

    let view = updater.view(false).await;

    assert!(!view.available);
    assert_eq!(view.latest, None);
    assert_eq!(
        view.error.as_deref(),
        Some("the releases API answered HTTP 503")
    );
    assert_eq!(view.channel, Channel::Enabled);
    assert_eq!(
        updater.install("0.2.0").await,
        Err(InstallRefusal::NotOffered)
    );
}

#[tokio::test]
async fn an_unreadable_releases_answer_is_reported() {
    let setup = Setup::new(ResponseTemplate::new(200).set_body_string("<html>")).await;

    let error = setup.updater("0.1.0").view(false).await.error.unwrap();

    assert!(
        error.starts_with("the releases API answer is not a release list"),
        "{error}"
    );
}

#[tokio::test]
async fn installing_the_offered_release_launches_the_helper_once() {
    let setup = Setup::new(
        ResponseTemplate::new(200).set_body_json(json!([release("v0.2.0", false, false)])),
    )
    .await;
    let updater = setup.updater("0.1.0");

    assert_eq!(updater.status(), UpdateStatus::idle());
    assert_eq!(
        updater.install("0.1.5").await,
        Err(InstallRefusal::NotOffered)
    );
    let first = updater.install("0.2.0").await.unwrap();

    assert_eq!(first, UpdateStatus::at(Step::Download, "0.2.0", "0.1.0"));
    assert_eq!(updater.status().step, Step::Download);
    assert_eq!(
        *setup.launcher.launched.lock().unwrap(),
        [LaunchRequest {
            home: PathBuf::from("/h"),
            version: "0.2.0".to_owned(),
            from: "0.1.0".to_owned(),
            archive_url: format!("https://example/assistant-0.2.0-{TARGET}.tar.gz"),
            signature_url: format!("https://example/assistant-0.2.0-{TARGET}.tar.gz.minisig"),
            health_url: "http://127.0.0.1:8711/api/v1/health".to_owned(),
        }]
    );
    assert_eq!(updater.install("0.2.0").await, Err(InstallRefusal::Running));
    assert_eq!(setup.launcher.launched.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_helper_that_cannot_start_is_recorded_as_failed() {
    let mut setup = Setup::new(
        ResponseTemplate::new(200).set_body_json(json!([release("v0.2.0", false, false)])),
    )
    .await;
    setup.launcher = Arc::new(RecordingLauncher {
        refuse: true,
        ..Default::default()
    });
    let updater = setup.updater("0.1.0");

    assert_eq!(
        updater.install("0.2.0").await,
        Err(InstallRefusal::Launch(
            "systemd-run failed: no user manager".to_owned()
        ))
    );
    let status = updater.status();
    assert_eq!(status.step, Step::Failed);
    assert_eq!(
        status.reason.as_deref(),
        Some("the update helper could not start: systemd-run failed: no user manager")
    );
}
