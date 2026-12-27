//! What the bar's badges read, and what Bosco remembers of them.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use assistant_api::apps::AppsSeen;
use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;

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
        ("extension.toml".to_owned(), toml),
        (PROGRAM.to_owned(), program),
        (
            "schema.sql".to_owned(),
            "-- step 1\nCREATE TABLE t(n INTEGER);\n".to_owned(),
        ),
    ])
}

// Given a view that reads a site and names nothing as new
// When the bar asks for its badges, before and after the page was read
// Then the site is not asked for them
#[tokio::test]
async fn a_view_that_names_nothing_new_is_never_run_for_a_badge() {
    let (site, origin) = site().await;
    let home = Home::new();
    home.approve(watching(&origin, "")).await;
    assert!(home.extensions.news().await.unwrap().is_empty());
    assert_eq!(site.asked(), 0);
    home.page().await;
    home.press("add", json!({}), "a").await.unwrap();
    assert!(home.extensions.news().await.unwrap().is_empty());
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
    assert!(home.extensions.news().await.unwrap().is_empty());
    assert_eq!(site.asked(), 0, "not known to name anything yet");
    home.page().await;
    home.press("add", json!({}), "a").await.unwrap();
    let (one, two) = tokio::join!(home.extensions.news(), home.extensions.news());
    assert_eq!(site.asked(), 2);
    assert_eq!(one.unwrap(), two.unwrap());
    site.down.store(true, Ordering::SeqCst);
    for call in ["b", "c"] {
        home.press("add", json!({}), call).await.unwrap();
        let news = home.extensions.news().await.unwrap();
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

// Given keys he has seen of an extension's page
// When the extension is removed, its data erased or set aside, at once or after a stop
// Then nothing of it is seen any more
#[tokio::test]
async fn a_removed_extension_leaves_nothing_seen() {
    for option in [APPROVE_ERASE, APPROVE] {
        let home = Home::new();
        home.approve(garden()).await;
        let data = &home.dirs.data_dir;
        for page in ["garden/page", "other/page"] {
            let opened = AppsSeen {
                page: page.to_owned(),
                keys: vec!["a".to_owned()],
                version: 1,
            };
            crate::apps::mark_seen(data, &opened, Default::default).unwrap();
        }
        let id = home.extensions.propose_removal("garden").await.unwrap();
        let proposal = home.proposal(&id).await;
        home.answer(&proposal, option).await.unwrap();
        let seen: Vec<_> = crate::apps::seen(data).into_keys().collect();
        assert_eq!(seen, ["other/page"], "{option}");
    }
}

// Given a device that showed a page before its extension was removed
// When it says what it saw, late, after the removal or after another installation
// Then nothing is written: only the version in service is believed
#[tokio::test]
async fn keys_seen_before_a_removal_never_come_back() {
    let home = Home::new();
    home.approve(garden()).await;
    let shown = |version: u64| AppsSeen {
        page: "garden/page".to_owned(),
        keys: vec!["a".to_owned()],
        version,
    };
    let late = shown(home.page().await.version);
    let seen = || crate::apps::seen(&home.dirs.data_dir).len();
    assert!(home.extensions.seen(&late, Default::default).await.unwrap());
    assert_eq!(seen(), 1);
    let id = home.extensions.propose_removal("garden").await.unwrap();
    let proposal = home.proposal(&id).await;
    home.answer(&proposal, APPROVE_ERASE).await.unwrap();
    assert!(home.extensions.seen(&late, Default::default).await.unwrap());
    assert_eq!(seen(), 0);
    home.approve(garden()).await;
    assert!(home.extensions.seen(&late, Default::default).await.unwrap());
    assert_eq!(seen(), 0);
    let now = shown(home.page().await.version);
    assert!(home.extensions.seen(&now, Default::default).await.unwrap());
    assert_eq!(seen(), 1);
}
