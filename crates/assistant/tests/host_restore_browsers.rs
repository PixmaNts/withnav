//! A restored home never serves with a browser session or a pending link of its backup, however the
//! restore ended.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use assistant::pairing::{Account, PairingStore, Proof};
use reqwest::{Method, StatusCode};

#[path = "support/serve.rs"]
mod serve_support;
use serve_support::*;

/// Copied after the databases, one by one: long enough to kill the restore meanwhile.
const FILES: usize = 4000;

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn account() -> Account {
    Account {
        email: "owner@example.test".into(),
        hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaA".into(),
    }
}

/// A backup, in `root`, of a home served once: a browser's cookie, a pending link and the password.
fn backed_up(root: &Path) -> (String, String) {
    let source = root.join("source");
    drop(serve(&source, &[]));
    for file in 0..FILES {
        let folder = source.join("personas/coordinator/many");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{file:04}.txt")), "x").unwrap();
    }
    let mut store = PairingStore::open(&source.join("data/browser.db")).unwrap();
    let now = now_ms();
    let code = store.mint_code(now).unwrap();
    let (session, _) = store.exchange(&code, now).unwrap().unwrap();
    store
        .set_account(&session, None, &account(), Proof::Password, now)
        .unwrap();
    let link = store.mint_code(now).unwrap();
    let copied = command(&source)
        .arg("backup")
        .arg(root.join("backup"))
        .output()
        .unwrap();
    assert!(copied.status.success(), "{copied:?}");
    (format!("assistant_session={session}"), link)
}

fn restore(root: &Path, home: &Path) -> std::process::Command {
    let mut restore = command(home);
    restore
        .arg("restore")
        .arg(root.join("backup"))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    restore
}

// Given a restore killed once the databases are in place and before it ends
// When the home it leaves is served
// Then neither the browser of the backup nor its link gets in, and the password account is there
#[tokio::test]
async fn a_home_whose_restore_was_killed_serves_without_the_backups_browsers() {
    let root = tempfile::tempdir().unwrap();
    let (cookie, link) = backed_up(root.path());
    let home = root.path().join("home");
    let mut child = restore(root.path(), &home).spawn().unwrap();
    let many = home.join("personas/coordinator/many");
    let started = Instant::now();
    while !many.join("0000.txt").exists() {
        assert!(started.elapsed() < Duration::from_secs(60));
        std::hint::spin_loop();
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        !many.join(format!("{:04}.txt", FILES - 1)).exists(),
        "the restore ended before it was killed"
    );
    assert!(home.join("data/browser.db").is_file());

    let server = serve(&home, &[]);
    let session = server
        .send(Method::GET, "/api/v1/session", &[("cookie", &cookie)], None)
        .await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);
    let mut store = PairingStore::open(&home.join("data/browser.db")).unwrap();
    assert!(store.exchange(&link, now_ms()).unwrap().is_none());
    assert!(store.account().unwrap() == Some(account()));
    // The home is settled: a browser paired now stays through the next start.
    let origin = server.base.clone();
    let paired = server.pair(&origin).await;
    drop(server);
    let server = serve(&home, &[]);
    let session = server
        .send(Method::GET, "/api/v1/session", &[("cookie", &paired)], None)
        .await;
    assert_eq!(session.status(), StatusCode::OK);
}

// Given a restored home that has not started since
// When a link is asked for, before and after its first start
// Then it is refused until then, because that start cancels the pending links
#[test]
fn a_restored_home_makes_no_link_before_its_first_start() {
    let root = tempfile::tempdir().unwrap();
    backed_up(root.path());
    let home = root.path().join("home");
    assert!(restore(root.path(), &home).status().unwrap().success());
    let pair = || command(&home).arg("pair").output().unwrap();
    let early = pair();
    let said = String::from_utf8_lossy(&early.stderr).into_owned();
    assert!(!early.status.success(), "{early:?}");
    assert!(said.contains("has not finished its first start"), "{said}");
    drop(serve(&home, &[]));
    assert!(pair().status.success());
}

// Given a restored home whose browsers cannot be signed out
// When it is served
// Then the start is refused, says what to do, and doing it is enough
#[test]
fn a_restored_home_that_cannot_sign_its_browsers_out_is_not_served() {
    let root = tempfile::tempdir().unwrap();
    backed_up(root.path());
    let home = root.path().join("home");
    assert!(restore(root.path(), &home).status().unwrap().success());
    let database = home.join("data/browser.db");
    std::fs::write(&database, "cut off while it was copied").unwrap();
    let said = refused(&home, &[]);
    assert!(!said.contains("listening"), "{said}");
    assert!(said.contains("browsers of the backup"), "{said}");
    assert!(said.contains(database.to_str().unwrap()), "{said}");
    assert!(home.join("data/restored.mark").is_file());
    std::fs::remove_file(&database).unwrap();
    serve(&home, &[]);
}
