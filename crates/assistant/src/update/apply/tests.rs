use std::collections::HashMap;
use std::io::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signer, SigningKey};

use super::*;

const TARGET: &str = "x86_64-unknown-linux-musl";
const KEY_ID: [u8; 8] = [7; 8];
const ARCHIVE_URL: &str = "http://fixture/archive.tar.gz";
const SIGNATURE_URL: &str = "http://fixture/archive.tar.gz.minisig";

fn signing_key() -> SigningKey {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).unwrap();
    SigningKey::from_bytes(&seed)
}

fn public_key(key: &SigningKey) -> PublicKey {
    let mut bytes = b"Ed".to_vec();
    bytes.extend_from_slice(&KEY_ID);
    bytes.extend_from_slice(key.verifying_key().as_bytes());
    PublicKey::parse(&format!(
        "untrusted comment: minisign public key\n{}\n",
        STANDARD.encode(bytes)
    ))
    .unwrap()
}

/// A prehashed (`ED`) minisign signature of `file` with `trusted` as its trusted comment.
fn sign(key: &SigningKey, file: &[u8], trusted: &str) -> Vec<u8> {
    let signature = key.sign(&Blake2b512::digest(file));
    let mut bytes = b"ED".to_vec();
    bytes.extend_from_slice(&KEY_ID);
    bytes.extend_from_slice(&signature.to_bytes());
    let mut global = signature.to_bytes().to_vec();
    global.extend_from_slice(trusted.as_bytes());
    format!(
        "untrusted comment: signature from minisign secret key\n{}\ntrusted comment: {trusted}\n{}\n",
        STANDARD.encode(bytes),
        STANDARD.encode(key.sign(&global).to_bytes())
    )
    .into_bytes()
}

fn trusted(version: &str, target: &str) -> String {
    format!(
        "version:{version} target:{target} file:{}",
        archive_name(version, target)
    )
}

/// A release archive as the release workflow tars it: one folder with both binaries and a licence.
fn archive(version: &str) -> Vec<u8> {
    let prefix = format!("bosco-{version}-{TARGET}");
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (name, body) in [
        ("bosco", format!("bosco {version}")),
        ("bosco-n1-worker", format!("worker {version}")),
        ("LICENSE-MIT", "licence".to_owned()),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("{prefix}/{name}"), body.as_bytes())
            .unwrap();
    }
    let mut encoder = builder.into_inner().unwrap();
    encoder.flush().unwrap();
    encoder.finish().unwrap()
}

struct Home {
    _dir: tempfile::TempDir,
    layout: Layout,
}

impl Home {
    /// A home whose pointer names the release `0.1.0`, installed under `bin/0.1.0`.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        fs::create_dir_all(bin_dir.join("0.1.0")).unwrap();
        fs::write(bin_dir.join("0.1.0/bosco"), "bosco 0.1.0").unwrap();
        std::os::unix::fs::symlink("0.1.0", bin_dir.join("current")).unwrap();
        let data = dir.path().join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("engine.db"), "schema 31").unwrap();
        let layout = Layout {
            bin_dir,
            engine_db: data.join("engine.db"),
            status_path: status::path(&data),
        };
        Self { _dir: dir, layout }
    }

    fn pointer(&self) -> PathBuf {
        fs::read_link(self.layout.bin_dir.join("current")).unwrap()
    }

    fn status(&self) -> UpdateStatus {
        status::read(&self.layout.status_path).unwrap().unwrap()
    }
}

fn plan(version: &str) -> Plan {
    Plan {
        version: version.to_owned(),
        from: "0.1.0".to_owned(),
        target: TARGET.to_owned(),
        archive_url: ARCHIVE_URL.to_owned(),
        signature_url: SIGNATURE_URL.to_owned(),
    }
}

/// Serves fixed files, records every service action, and answers health per release folder.
#[derive(Default)]
struct Fake {
    files: HashMap<String, Vec<u8>>,
    actions: Vec<String>,
    healthy_dirs: Vec<PathBuf>,
    /// Run on `restart`: what the new release does to the home when it starts.
    on_restart: Option<Box<dyn FnMut()>>,
    /// The unit is still reported active after `stop`.
    still_active: bool,
    /// The lines of the journal.
    said: Vec<String>,
}

impl Operations for Fake {
    fn say(&mut self, line: &str) {
        self.said.push(line.to_owned());
    }
    async fn download(&mut self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        self.actions.push(format!("download {url}"));
        let bytes = self.files.get(url).cloned().ok_or("404")?;
        if bytes.len() as u64 > limit {
            return Err("too large".to_owned());
        }
        Ok(bytes)
    }
    fn restart(&mut self) -> Result<(), String> {
        self.actions.push("restart".to_owned());
        if let Some(hook) = self.on_restart.as_mut() {
            hook();
        }
        Ok(())
    }
    fn stop(&mut self) -> Result<(), String> {
        self.actions.push("stop".to_owned());
        Ok(())
    }
    fn start(&mut self) -> Result<(), String> {
        self.actions.push("start".to_owned());
        Ok(())
    }
    fn inactive(&mut self) -> bool {
        !self.still_active
    }
    async fn healthy(&mut self, release_dir: &Path) -> bool {
        self.actions.push(format!(
            "health {}",
            release_dir.file_name().unwrap().to_string_lossy()
        ));
        self.healthy_dirs.iter().any(|dir| dir == release_dir)
    }
}

fn fake(archive: Vec<u8>, signature: Vec<u8>) -> Fake {
    Fake {
        files: HashMap::from([
            (ARCHIVE_URL.to_owned(), archive),
            (SIGNATURE_URL.to_owned(), signature),
        ]),
        ..Fake::default()
    }
}

#[tokio::test]
async fn a_signed_release_is_installed_the_pointer_switched_and_the_service_restarted() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));
    let release = home.layout.bin_dir.join("0.2.0");
    ops.healthy_dirs.push(release.clone());

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.step, Step::Done, "{status:?}");
    assert_eq!(
        home.status(),
        UpdateStatus {
            updated_at: home.status().updated_at,
            ..status
        }
    );
    assert_eq!(home.pointer(), Path::new("0.2.0"));
    assert_eq!(
        fs::read_to_string(release.join("bosco")).unwrap(),
        "bosco 0.2.0"
    );
    assert_eq!(
        fs::read_to_string(release.join("bosco-n1-worker")).unwrap(),
        "worker 0.2.0"
    );
    assert!(
        !release.join("LICENSE-MIT").exists(),
        "only the binaries are taken"
    );
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(release.join("bosco"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }
    assert_eq!(
        ops.actions,
        [
            format!("download {ARCHIVE_URL}"),
            format!("download {SIGNATURE_URL}"),
            "restart".to_owned(),
            "health 0.2.0".to_owned(),
        ]
    );
    assert!(
        home.layout.bin_dir.join("0.1.0/bosco").is_file(),
        "the previous release is kept"
    );
    assert_eq!(
        fs::read_to_string(&home.layout.engine_db).unwrap(),
        "schema 31"
    );
}

#[tokio::test]
async fn a_bad_signature_extracts_nothing_and_leaves_the_pointer() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut tampered = bytes.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    let mut ops = fake(tampered, sign(&key, &bytes, &trusted("0.2.0", TARGET)));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.step, Step::Failed);
    assert_eq!(status.failed_step, Some(Step::Signature));
    assert_eq!(
        status.reason.as_deref(),
        Some("signature refused: the file does not match its signature")
    );
    assert_eq!(status.restored, Some(Restored::default()));
    assert_eq!(home.status().step, Step::Failed);
    assert!(!home.layout.bin_dir.join("0.2.0").exists());
    assert_eq!(home.pointer(), Path::new("0.1.0"));
    assert!(!ops.actions.iter().any(|action| action == "restart"));
    let leftovers: Vec<_> = fs::read_dir(&home.layout.bin_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers.len(), 2, "{leftovers:?}");
}

#[tokio::test]
async fn a_signature_for_another_target_is_refused() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(
        bytes.clone(),
        sign(
            &key,
            &bytes,
            &trusted("0.2.0", "aarch64-unknown-linux-musl"),
        ),
    );

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.failed_step, Some(Step::Signature));
    assert_eq!(
        status.reason.as_deref(),
        Some(
            "the signed target is aarch64-unknown-linux-musl, not x86_64-unknown-linux-musl: refused"
        )
    );
    assert!(!home.layout.bin_dir.join("0.2.0").exists());
    assert_eq!(home.pointer(), Path::new("0.1.0"));
}

#[tokio::test]
async fn a_signature_for_another_version_is_refused() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.1.5", TARGET)));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(
        status.reason.as_deref(),
        Some("the signed version is 0.1.5, not 0.2.0: refused")
    );
    assert!(!home.layout.bin_dir.join("0.2.0").exists());
}

#[tokio::test]
async fn an_existing_release_folder_is_never_overwritten() {
    let home = Home::new();
    let existing = home.layout.bin_dir.join("0.2.0");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("bosco"), "hand-made").unwrap();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.failed_step, Some(Step::Install));
    assert!(
        status
            .reason
            .unwrap()
            .contains("already exists and is never overwritten")
    );
    assert_eq!(
        fs::read_to_string(existing.join("bosco")).unwrap(),
        "hand-made"
    );
    assert_eq!(home.pointer(), Path::new("0.1.0"));
    assert!(!ops.actions.iter().any(|action| action == "restart"));
}

#[tokio::test]
async fn an_unhealthy_release_is_rolled_back_without_touching_an_unmigrated_database() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));
    ops.healthy_dirs.push(home.layout.bin_dir.join("0.1.0"));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.step, Step::Failed);
    assert_eq!(status.failed_step, Some(Step::Health));
    assert_eq!(
        status.restored,
        Some(Restored {
            pointer: true,
            database: false,
            previous_running: true
        })
    );
    assert_eq!(home.pointer(), Path::new("0.1.0"));
    assert_eq!(
        fs::read_to_string(&home.layout.engine_db).unwrap(),
        "schema 31"
    );
    assert_eq!(
        ops.actions[2..],
        ["restart", "health 0.2.0", "stop", "start", "health 0.1.0"]
    );
    assert!(
        !home.layout.bin_dir.join("0.2.0").exists(),
        "moved out of the way"
    );
    assert_eq!(failed_dirs(&home).len(), 1, "kept for inspection");
    assert_eq!(status.pointer.as_deref(), Some("0.1.0"));
    assert_eq!(home.status().step, Step::Failed);
}

#[tokio::test]
async fn an_unhealthy_release_that_migrated_gets_its_pre_migration_database_back() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));
    let db = home.layout.engine_db.clone();
    let backup = db.with_file_name("engine.db.pre-migration-31-to-32.db");
    let older = db.with_file_name("engine.db.pre-migration-30-to-31.db");
    fs::write(&older, "schema 30").unwrap();
    let (hook_db, hook_backup) = (db.clone(), backup.clone());
    ops.on_restart = Some(Box::new(move || {
        // What the engine does when the new release opens an older schema.
        fs::copy(&hook_db, &hook_backup).unwrap();
        fs::write(&hook_db, "schema 32").unwrap();
        fs::write(hook_db.with_file_name("engine.db-wal"), "wal 32").unwrap();
    }));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(
        status.restored,
        Some(Restored {
            pointer: true,
            database: true,
            previous_running: false
        })
    );
    assert_eq!(fs::read_to_string(&db).unwrap(), "schema 31");
    assert!(!db.with_file_name("engine.db-wal").exists());
    assert!(
        !backup.exists(),
        "renamed so the next migration can take its own copy"
    );
    assert_eq!(
        fs::read_to_string(db.with_file_name("engine.db.pre-migration-31-to-32.db.restored"))
            .unwrap(),
        "schema 31"
    );
    assert_eq!(
        fs::read_to_string(&older).unwrap(),
        "schema 30",
        "an older copy is untouched"
    );
    let aside: Vec<String> = fs::read_dir(db.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".failed-update-0.2.0-"))
        .collect();
    assert_eq!(
        aside.len(),
        2,
        "the migrated database and its WAL are kept aside: {aside:?}"
    );
    assert_eq!(home.pointer(), Path::new("0.1.0"));
}

#[tokio::test]
async fn an_archive_without_the_worker_is_refused_and_leaves_no_release_folder() {
    let home = Home::new();
    let key = signing_key();
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(3);
    header.set_mode(0o755);
    header.set_cksum();
    builder
        .append_data(
            &mut header,
            format!("bosco-0.2.0-{TARGET}/bosco"),
            &b"bin"[..],
        )
        .unwrap();
    let bytes = builder.into_inner().unwrap().finish().unwrap();
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.failed_step, Some(Step::Install));
    assert_eq!(
        status.reason.as_deref(),
        Some("the archive has no bosco-0.2.0-x86_64-unknown-linux-musl/bosco-n1-worker")
    );
    assert!(!home.layout.bin_dir.join("0.2.0").exists());
    assert_eq!(home.pointer(), Path::new("0.1.0"));
    let staging = fs::read_dir(&home.layout.bin_dir)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".staging-")
        })
        .count();
    assert_eq!(staging, 0, "the half-extracted folder is removed");
}

#[tokio::test]
async fn a_download_failure_is_reported_and_changes_nothing() {
    let home = Home::new();
    let key = signing_key();
    let mut ops = Fake::default();

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.failed_step, Some(Step::Download));
    assert_eq!(status.reason.as_deref(), Some("404"));
    assert_eq!(home.pointer(), Path::new("0.1.0"));
}

#[tokio::test]
async fn a_download_beyond_its_limit_is_refused() {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/big"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![0u8; 5000]))
        .mount(&server)
        .await;
    let client = reqwest::Client::new();
    let url = format!("{}/big", server.uri());

    assert_eq!(download(&client, &url, 5000).await.unwrap().len(), 5000);
    assert_eq!(
        download(&client, &url, 4096).await.unwrap_err(),
        format!("{url} is larger than 4096 bytes: refused")
    );
}

#[test]
fn the_trusted_comment_is_read_field_by_field_and_exactly() {
    assert_eq!(
        parse_trusted_comment(
            "version:0.2.0 target:x86_64-unknown-linux-musl file:bosco-0.2.0-x86_64-unknown-linux-musl.tar.gz"
        ),
        Ok(TrustedComment {
            version: "0.2.0".to_owned(),
            target: "x86_64-unknown-linux-musl".to_owned(),
            file: "bosco-0.2.0-x86_64-unknown-linux-musl.tar.gz".to_owned(),
        })
    );
    for refused in [
        "version:0.2.0 target:t",
        "version:0.2.0 target:t file:f extra:x",
        "version:0.2.0 target:t file:f timestamp:1",
        "target:t version:0.2.0 file:f",
        "version:0.2.0 version:0.3.0 file:f",
        "version: target:t file:f",
        "version:0.2.0  target:t file:f",
        "version:0.2.0\ttarget:t\tfile:f",
        " version:0.2.0 target:t file:f",
        "timestamp:1766300000\tfile:f\tversion:0.2.0",
        "",
    ] {
        assert_eq!(
            parse_trusted_comment(refused),
            Err(format!(
                "the trusted comment is not \"version:<v> target:<t> file:<archive>\": {refused:?}"
            )),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn a_signed_comment_with_an_extra_field_is_refused() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let comment = format!("{} note:hello", trusted("0.2.0", TARGET));
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &comment));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.failed_step, Some(Step::Signature));
    assert!(
        status
            .reason
            .unwrap()
            .starts_with("the trusted comment is not")
    );
    assert!(!home.layout.bin_dir.join("0.2.0").exists());
    assert_eq!(home.pointer(), Path::new("0.1.0"));
}

fn failed_dirs(home: &Home) -> Vec<String> {
    fs::read_dir(&home.layout.bin_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("0.2.0.failed-"))
        .collect()
}

/// A fake whose new release migrates engine.db (31 to 32) when it starts.
fn migrating(ops: &mut Fake, home: &Home) {
    let db = home.layout.engine_db.clone();
    let backup = db.with_file_name("engine.db.pre-migration-31-to-32.db");
    ops.on_restart = Some(Box::new(move || {
        fs::copy(&db, &backup).unwrap();
        fs::write(&db, "schema 32").unwrap();
    }));
}

#[tokio::test]
async fn a_release_not_newer_than_the_helper_itself_is_refused() {
    for (own, version) in [("0.2.0", "0.2.0"), ("0.3.0", "0.2.0"), ("dev", "0.2.0")] {
        let home = Home::new();
        let key = signing_key();
        let bytes = archive(version);
        let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted(version, TARGET)));

        let status = apply(
            &plan(version),
            &home.layout,
            &public_key(&key),
            own,
            &mut ops,
        )
        .await;

        assert_eq!(status.failed_step, Some(Step::Download), "{own}");
        assert_eq!(
            status.reason.as_deref(),
            Some(
                format!("{version} is not newer than the running release {own}: refused").as_str()
            )
        );
        assert!(
            ops.actions.is_empty(),
            "nothing downloaded: {:?}",
            ops.actions
        );
        assert_eq!(home.pointer(), Path::new("0.1.0"));
    }
}

#[tokio::test]
async fn a_rolled_back_release_can_be_installed_again() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let signature = sign(&key, &bytes, &trusted("0.2.0", TARGET));
    let mut first = fake(bytes.clone(), signature.clone());
    let failed = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut first,
    )
    .await;
    assert_eq!(failed.step, Step::Failed);

    let mut second = fake(bytes, signature);
    second.healthy_dirs.push(home.layout.bin_dir.join("0.2.0"));
    let done = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut second,
    )
    .await;

    assert_eq!(done.step, Step::Done, "{done:?}");
    assert_eq!(home.pointer(), Path::new("0.2.0"));
    assert_eq!(failed_dirs(&home).len(), 1);
}

#[tokio::test]
async fn the_database_is_left_alone_while_the_unit_still_runs_after_stop() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));
    migrating(&mut ops, &home);
    ops.still_active = true;

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(
        status.restored.as_ref().map(|r| (r.pointer, r.database)),
        Some((true, false))
    );
    assert_eq!(
        fs::read_to_string(&home.layout.engine_db).unwrap(),
        "schema 32"
    );
    assert!(
        home.layout
            .engine_db
            .with_file_name("engine.db.pre-migration-31-to-32.db")
            .is_file()
    );
}

// Given a new release that migrated engine.db, whose shared memory cannot be moved aside once its
//   write-ahead log is
// When the update is rolled back
// Then the home still has its engine.db, under that name alone and with its log: the service never
//   starts on a new, empty one
#[tokio::test]
async fn a_failed_restore_leaves_the_migrated_database_with_its_log() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));
    let db = home.layout.engine_db.clone();
    ops.on_restart = Some(Box::new(move || {
        fs::copy(
            &db,
            db.with_file_name("engine.db.pre-migration-31-to-32.db"),
        )
        .unwrap();
        fs::write(&db, "schema 32").unwrap();
        fs::write(db.with_file_name("engine.db-wal"), "wal").unwrap();
        fs::write(db.with_file_name("engine.db-shm"), "shm").unwrap();
        // Every name the shared memory could be moved to during this test is a folder.
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        for stamp in now..now + 60 {
            let taken = format!("engine.db-shm.failed-update-0.2.0-{stamp}");
            fs::create_dir(db.with_file_name(taken)).unwrap();
        }
    }));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.restored.as_ref().map(|r| r.database), Some(false));
    let db = &home.layout.engine_db;
    assert_eq!(fs::read_to_string(db).unwrap(), "schema 32");
    let log = fs::read_to_string(db.with_file_name("engine.db-wal"));
    assert_eq!(log.unwrap(), "wal");
    let names = fs::read_dir(db.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("engine.db.failed-update-"))
        .count();
    assert_eq!(names, 0, "the database in use has one name");
}

// Given a new release killed after it migrated engine.db, what it last wrote in the log alone
// When the update is rolled back
// Then the file set aside holds it without the log. That file is what engine.db was until the
//   instant it was replaced: a cut before that never leaves a database short of its last writes
#[tokio::test]
async fn the_migrated_database_takes_its_log_in_before_anything_moves() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));
    let db = home.layout.engine_db.clone();
    ops.on_restart = Some(Box::new(move || {
        let backup = db.with_file_name("engine.db.pre-migration-31-to-32.db");
        fs::copy(&db, backup).unwrap();
        // Copied while it is open: closing it would empty the log, which a killed process does not.
        let folder = tempfile::tempdir().unwrap();
        let live = folder.path().join("live.db");
        let writer = rusqlite::Connection::open(&live).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE last(x); INSERT INTO last VALUES (1);",
            )
            .unwrap();
        fs::copy(&live, &db).unwrap();
        let log = folder.path().join("live.db-wal");
        fs::copy(log, db.with_file_name("engine.db-wal")).unwrap();
    }));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.restored.as_ref().map(|r| r.database), Some(true));
    let aside = fs::read_dir(home.layout.engine_db.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("engine.db.failed-update-")
        })
        .unwrap();
    let last: i64 = rusqlite::Connection::open(aside)
        .unwrap()
        .query_row("SELECT x FROM last", [], |row| row.get(0))
        .unwrap();
    assert_eq!(last, 1);
}

#[tokio::test]
async fn a_failing_restore_copy_leaves_the_migrated_database_in_place() {
    let home = Home::new();
    let key = signing_key();
    let bytes = archive("0.2.0");
    let mut ops = fake(bytes.clone(), sign(&key, &bytes, &trusted("0.2.0", TARGET)));
    let db = home.layout.engine_db.clone();
    ops.on_restart = Some(Box::new(move || {
        // A backup that cannot be copied: a folder where the file should be.
        fs::create_dir(db.with_file_name("engine.db.pre-migration-31-to-32.db")).unwrap();
        fs::write(&db, "schema 32").unwrap();
    }));

    let status = apply(
        &plan("0.2.0"),
        &home.layout,
        &public_key(&key),
        "0.1.0",
        &mut ops,
    )
    .await;

    assert_eq!(status.restored.as_ref().map(|r| r.database), Some(false));
    assert_eq!(
        fs::read_to_string(&home.layout.engine_db).unwrap(),
        "schema 32"
    );
    assert!(
        !home
            .layout
            .engine_db
            .with_file_name("engine.db.restoring")
            .exists()
    );
    let aside = fs::read_dir(home.layout.engine_db.parent().unwrap())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".failed-update-")
        })
        .count();
    assert_eq!(aside, 0, "nothing moved aside when the copy failed");
}

#[test]
fn a_plain_http_download_is_refused_outside_the_loopback_fixture() {
    assert_eq!(
        crate::update::check::check_url("http://github.com/a.tar.gz"),
        Err("http://github.com/a.tar.gz is not HTTPS: refused".to_owned())
    );
    assert_eq!(
        crate::update::check::check_url("https://github.com/a.tar.gz"),
        Ok(())
    );
}

// Given a release that installs, one that never answers, and one whose signature is wrong
// When the helper applies each
// Then the journal gets one line, with both versions, the reason and what runs now
#[tokio::test]
async fn the_end_of_an_update_is_one_line_of_the_journal() {
    let key = signing_key();
    let bytes = archive("0.2.0");
    let signed = sign(&key, &bytes, &trusted("0.2.0", TARGET));
    let said = async |healthy: &[&str], signature: Vec<u8>| {
        let home = Home::new();
        let mut ops = fake(bytes.clone(), signature);
        ops.healthy_dirs = healthy
            .iter()
            .map(|release| home.layout.bin_dir.join(release))
            .collect();
        apply(
            &plan("0.2.0"),
            &home.layout,
            &public_key(&key),
            "0.1.0",
            &mut ops,
        )
        .await;
        ops.said
    };
    assert_eq!(
        said(&["0.2.0"], signed.clone()).await,
        ["update from 0.1.0 to 0.2.0 done"]
    );
    assert_eq!(
        said(&["0.1.0"], signed.clone()).await,
        [
            "update from 0.1.0 to 0.2.0 failed at health: the new release did not answer its \
             health check within 60 s; 0.1.0 runs again"
        ]
    );
    assert_eq!(
        said(&[], signed).await,
        [
            "update from 0.1.0 to 0.2.0 failed at health: the new release did not answer its \
             health check within 60 s; 0.1.0 does not answer"
        ]
    );
    let refused = said(&[], sign(&signing_key(), &bytes, &trusted("0.2.0", TARGET))).await;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(
        refused[0]
            .starts_with("update from 0.1.0 to 0.2.0 failed at signature: signature refused:")
            && refused[0].ends_with("; 0.1.0 was left as it is")
            && !refused[0].contains('\n'),
        "{refused:?}"
    );
}
