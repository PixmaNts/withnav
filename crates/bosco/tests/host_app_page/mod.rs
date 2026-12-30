//! The page an app brings: the data it is given, and the one load of its document.

use super::*;

const HTML: &str = "<!doctype html>\n<p id=n></p>\n<script>bosco((d) => { n.textContent = d.data.count })</script>\n";

/// The notes with a page of their own, as `app_write` takes them.
fn with_page() -> Value {
    let toml = TOML.replace("place = \"bar\"", "place = \"bar\"\nhtml = \"page.html\"");
    let program = PROGRAM.replace(
        r#"return {"title": "Notes","#,
        r#"return {"data": {"count": len(rows)}, "title": "Notes","#,
    );
    json!({
        "app.toml": toml,
        "main.py": program,
        "schema.sql": SCHEMA,
        "tests/two.json": TEST,
        "page.html": HTML,
    })
}

async fn mint(server: &Server, view: &str, version: i64) -> (u16, Value) {
    let body = json!({"view": view, "version": version});
    server
        .post("/api/v1/apps/notes/page", body.to_string())
        .await
}

async fn load(server: &Server, address: &str) -> reqwest::Response {
    let at = format!("{}{address}", server.address);
    server.client.get(at).send().await.unwrap()
}

// Given an approved app that brings a page
// When its view is read and its page asked for
// Then the data stands beside the native display, and the document loads once under its own policy
#[tokio::test(flavor = "multi_thread")]
async fn a_page_gets_its_data_and_is_served_once_under_its_own_policy() {
    let (_home, mut talk) = talking_alone().await;
    talk.write_all(with_page()).await;
    talk.approve().await;
    let Talk { bosco: server, .. } = talk;

    let listed = server.get("/api/v1/apps").await;
    assert_eq!(listed["items"][0]["views"][0]["html"], true, "{listed}");
    let view = server.page().await;
    assert_eq!(view["data"], json!({"count": 0}), "{view}");
    assert_eq!(view["display"]["summary"], "0 notes.", "{view}");

    let (status, minted) = mint(&server, "page", 1).await;
    assert_eq!(status, 200, "{minted}");
    let address = minted["address"].as_str().unwrap().to_owned();
    let served = load(&server, &address).await;
    assert_eq!(served.status(), 200);
    let header = |name: &str| served.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(
        header("content-security-policy"),
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'; base-uri 'none'; sandbox allow-scripts"
    );
    assert_eq!(header("cache-control"), "no-store");
    assert_eq!(header("referrer-policy"), "no-referrer");
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert_eq!(header("x-dns-prefetch-control"), "off");
    assert!(header("content-type").starts_with("text/html"));
    let body = served.text().await.unwrap();
    assert!(body.starts_with("<!doctype html>"), "{body}");
    assert!(body.contains("d.data.count"), "{body}");
    assert_eq!(load(&server, &address).await.status(), 404, "once only");

    let shell = load(&server, "/").await;
    let policy = shell.headers()["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("frame-src 'self'"), "{policy}");

    assert_eq!(mint(&server, "page", 7).await.0, 422, "another version");
    assert_eq!(mint(&server, "nothing", 1).await.0, 422);
}

// Given what a view hands to its page
// When a test of the app expects it, or it is too large
// Then neither is accepted: `shows` is about the display, and a page receives 256 KiB at most
#[tokio::test(flavor = "multi_thread")]
async fn the_data_of_a_page_is_bounded_and_is_not_what_is_shown() {
    let (_home, mut talk) = talking_alone().await;
    let written = talk
        .call("app_write", json!({"id": "notes", "files": with_page()}))
        .await;
    assert!(!written.contains("fault(s) to correct"), "{written}");
    let test = TEST.replace(r#""1 notes", "Lait""#, r#""count""#);
    let mut files = with_page();
    files["tests/two.json"] = json!(test);
    let said = talk
        .call("app_write", json!({"id": "notes", "files": files}))
        .await;
    assert!(
        said.contains("does not show") && said.contains("count"),
        "{said}"
    );
    let mut files = with_page();
    let program = files["main.py"]
        .as_str()
        .unwrap()
        .replace(r#"{"count": len(rows)}"#, r#"{"count": "x" * 300000}"#);
    files["main.py"] = json!(program);
    let said = talk
        .call("app_write", json!({"id": "notes", "files": files}))
        .await;
    assert!(
        said.contains("data: a page receives at most 256 KiB"),
        "{said}"
    );
}

// A view without a page keeps the display's own rule: `data` is no part of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_view_without_a_page_still_refuses_data() {
    let (_home, mut talk) = talking_alone().await;
    let program = PROGRAM.replace(
        r#"return {"title": "Notes","#,
        r#"return {"data": 1, "title": "Notes","#,
    );
    let files = json!({
        "app.toml": TOML,
        "main.py": program,
        "schema.sql": SCHEMA,
        "tests/two.json": TEST,
    });
    let said = talk
        .call("app_write", json!({"id": "notes", "files": files}))
        .await;
    assert!(
        said.contains("fault(s) to correct") && said.contains("data"),
        "{said}"
    );
}
