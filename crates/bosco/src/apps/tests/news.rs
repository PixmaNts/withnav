//! What the bar's badges read, and what Bosco remembers of them.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
use bosco_core::api::bar::BarSeen;

use super::*;
use crate::source_fetch::serve_loopback;

#[derive(Default)]
struct Site {
    asked: AtomicUsize,
    down: AtomicBool,
}

impl Site {
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

async fn site() -> (Arc<Site>, String) {
    let site = Arc::new(Site::default());
    let told = Arc::clone(&site);
    let route = get(move || async move {
        told.asked.fetch_add(1, Ordering::SeqCst);
        if told.down.load(Ordering::SeqCst) {
            return (StatusCode::INTERNAL_SERVER_ERROR, "[]");
        }
        // Long enough for two readings asked together to overlap.
        tokio::time::sleep(Duration::from_millis(200)).await;
        (StatusCode::OK, "[\"a\", \"b\"]")
    });
    let origin = format!(
        "http://{}",
        serve_loopback(Router::new().route("/", route)).await
    );
    (site, origin)
}

/// A page that reads `origin` at every rhythm, with `new` in what it returns.
fn watching(origin: &str, new: &str) -> Files {
    let toml = format!(
        "id = \"garden\"\ntitle = \"Veille\"\napi = 1\n[reach]\nfetch = [\"{origin}\"]\n[views.page]\nplace = \"bar\"\nevery = \"5m\"\n[tools.add]\nlabel = \"Ajouter\"\ndescription = \"Une ligne.\"\n"
    );
    let program = format!(
        "def page():\n    keys = fetch(\"{origin}/\")\n    return {{{new}\"title\": \"Veille\", \"summary\": \"s\", \"blocks\": []}}\n\ndef add():\n    sql(\"INSERT INTO t VALUES (1)\")\n    return \"ok\"\n"
    );
    Files::from([
        ("app.toml".to_owned(), toml),
        (PROGRAM.to_owned(), program),
        (
            "schema.sql".to_owned(),
            "-- step 1\nCREATE TABLE t(n INTEGER);\n".to_owned(),
        ),
    ])
}

#[test]
fn workflow_writes_hold_views_when_any_outside_read_is_declared() {
    let files = watching("https://example.org", "");
    let mut manifest = bosco_core::app::read("garden", &files).unwrap();
    manifest.tools[0].workflow = Some(bosco_core::app::Access::Write);
    assert!(super::super::shown::held(&manifest));
    manifest.reach.fetch.clear();
    assert!(!super::super::shown::held(&manifest));
    manifest.reach.read.push("server__read".to_owned());
    assert!(super::super::shown::held(&manifest));
    manifest.tools[0].workflow = Some(bosco_core::app::Access::Read);
    assert!(!super::super::shown::held(&manifest));
}

// Given a view that reads a site and names nothing as new
// When the bar asks for its badges, before and after the page was read
// Then the site is not asked for them
#[tokio::test]
async fn a_view_that_names_nothing_new_is_never_run_for_a_badge() {
    let (site, origin) = site().await;
    let home = Home::new();
    home.approve(watching(&origin, "")).await;
    assert!(home.apps.news().await.unwrap().is_empty());
    assert_eq!(site.asked(), 0);
    home.page().await;
    home.press("add", json!({}), "a").await.unwrap();
    assert!(home.apps.news().await.unwrap().is_empty());
    assert_eq!(site.asked(), 1);
}

// Given a view known to name what is new
// When two devices ask for the badges together, then its site fails and the bar goes on asking
// Then one reading serves both, and a failed one is not tried again before the interval
#[tokio::test]
async fn a_badge_is_read_once_for_all_devices_and_waits_after_a_failure() {
    let (site, origin) = site().await;
    let home = Home::new();
    home.approve(watching(&origin, "\"new\": keys, ")).await;
    assert!(home.apps.news().await.unwrap().is_empty());
    assert_eq!(site.asked(), 0, "not known to name anything yet");
    home.page().await;
    home.press("add", json!({}), "a").await.unwrap();
    let (one, two) = tokio::join!(home.apps.news(), home.apps.news());
    assert_eq!(site.asked(), 2);
    assert_eq!(one.unwrap(), two.unwrap());
    site.down.store(true, Ordering::SeqCst);
    for call in ["b", "c"] {
        home.press("add", json!({}), call).await.unwrap();
        let news = home.apps.news().await.unwrap();
        assert_eq!(news["garden/page"], ["a", "b"]);
    }
    assert_eq!(site.asked(), 3);
}

// Given a view with a rhythm whose site does not answer
// When the owner opens it, then opens it again
// Then it is read again at once, unlike by the bar
#[tokio::test]
async fn an_opening_tries_again_at_once_after_a_failure() {
    let (site, origin) = site().await;
    let home = Home::new();
    home.approve(watching(&origin, "")).await;
    site.down.store(true, Ordering::SeqCst);
    assert!(home.page().await.error.is_some());
    home.page().await;
    assert_eq!(site.asked(), 2);
}

// Given keys he has seen of an app's page
// When the app is removed, its data erased or set aside, at once or after a stop
// Then nothing of it is seen any more
#[tokio::test]
async fn a_removed_app_leaves_nothing_seen() {
    for option in [APPROVE_ERASE, APPROVE] {
        let home = Home::new();
        home.approve(garden()).await;
        let data = &home.dirs.data_dir;
        for page in ["garden/page", "other/page"] {
            let opened = BarSeen {
                page: page.to_owned(),
                keys: vec!["a".to_owned()],
                version: 1,
            };
            crate::bar::mark_seen(data, &opened, Default::default).unwrap();
        }
        let id = home.apps.propose_removal("garden").await.unwrap();
        let proposal = home.proposal(&id).await;
        home.answer(&proposal, option).await.unwrap();
        let seen: Vec<_> = crate::bar::seen(data).into_keys().collect();
        assert_eq!(seen, ["other/page"], "{option}");
    }
}

// Given a device that showed a page before its app was removed
// When it says what it saw, late, after the removal or after another installation
// Then nothing is written: only the version in service is believed
#[tokio::test]
async fn keys_seen_before_a_removal_never_come_back() {
    let home = Home::new();
    home.approve(garden()).await;
    let shown = |version: u64| BarSeen {
        page: "garden/page".to_owned(),
        keys: vec!["a".to_owned()],
        version,
    };
    let late = shown(home.page().await.version);
    let seen = || crate::bar::seen(&home.dirs.data_dir).len();
    assert!(home.apps.seen(&late, Default::default).await.unwrap());
    assert_eq!(seen(), 1);
    let id = home.apps.propose_removal("garden").await.unwrap();
    let proposal = home.proposal(&id).await;
    home.answer(&proposal, APPROVE_ERASE).await.unwrap();
    assert!(home.apps.seen(&late, Default::default).await.unwrap());
    assert_eq!(seen(), 0);
    home.approve(garden()).await;
    assert!(home.apps.seen(&late, Default::default).await.unwrap());
    assert_eq!(seen(), 0);
    let now = shown(home.page().await.version);
    assert!(home.apps.seen(&now, Default::default).await.unwrap());
    assert_eq!(seen(), 1);
}
