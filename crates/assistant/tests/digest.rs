//! The daily mail digest end to end, through the `assistant` binary: a fixture mailbox, a
//! scripted model and the local outbox. Every `tick` is a separate process, so each step is also
//! a restart over the same work store.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

const BIN: &str = env!("CARGO_BIN_EXE_assistant");

struct Setup {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    mailbox: PathBuf,
    outbox: PathBuf,
}

impl Setup {
    /// A fake user and an assistant home whose model is `server` and whose digest is due at
    /// `at` UTC.
    fn new(server: &MockServer, at: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let home = root.join("assistant");
        let mailbox = root.join("mailbox");
        let outbox = root.join("outbox");
        std::fs::create_dir_all(&mailbox).unwrap();
        let config = home.join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("models.json"),
            json!({
                "providers": {"mock": {
                    "base_url": format!("{}/v1", server.uri()),
                    "api_key_env": "ASSISTANT_TEST_KEY_NEVER_SET",
                    "headers": {},
                    "connect_timeout_ms": 2000,
                    "request_timeout_ms": 20000
                }},
                "models": {"mock/mock-model": {
                    "provider": "mock",
                    "model": "mock-model",
                    "reasoning_history": "preserve",
                    "context_window": 128000,
                    "supports_tools": true
                }}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            config.join("config.json"),
            json!({"default_agent": "assistant",
                   "agents": {"assistant": {"model": "mock/mock-model"}}})
            .to_string(),
        )
        .unwrap();
        withnav_harness::provider::auth::set_key(&config, "mock", "test-key").unwrap();
        std::fs::write(
            config.join("assistant.json"),
            json!({
                "mailbox": {"name": "fixture", "dir": mailbox},
                "digest": {"at": at, "utc_offset": "+00:00"},
                "outbox": outbox,
            })
            .to_string(),
        )
        .unwrap();
        Self {
            _root: dir,
            root,
            home,
            mailbox,
            outbox,
        }
    }

    fn mail(&self, id: &str, at: &str, subject: &str) {
        std::fs::write(
            self.mailbox.join(format!("{id}.json")),
            json!({"id": id, "received_at": at, "from": "sender@example.test",
                   "subject": subject, "body": format!("Body of {subject}.")})
            .to_string(),
        )
        .unwrap();
    }

    fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("user"))
            .env("XDG_CONFIG_HOME", self.root.join("user/.config"))
            .env("XDG_DATA_HOME", self.root.join("user/.local/share"))
            .arg("--home")
            .arg(&self.home);
        command
    }

    async fn run(&self, args: &[&str]) -> Value {
        let mut command = self.command();
        command.args(args);
        let output = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: {e}: {output:?}"))
    }

    async fn tick(&self, now: &str) -> Value {
        self.run(&["tick", "--now", now, "--timeout-secs", "30"])
            .await
    }

    fn digest(&self, day: &str) -> String {
        std::fs::read_to_string(self.outbox.join(format!("daily-{day}.md")))
            .unwrap_or_else(|e| panic!("daily-{day}.md: {e}"))
    }

    fn outbox_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.outbox)
            .map(|dir| {
                dir.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn sql(&self, statement: &str) {
        let conn = rusqlite::Connection::open(self.home.join("data/work.db")).unwrap();
        conn.execute(statement, []).unwrap();
    }
}

fn answer(facts: Value) -> ResponseTemplate {
    let chunk = json!({"choices": [{"index": 0, "finish_reason": "stop",
        "delta": {"content": facts.to_string()}}]});
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// The scripted model: one answer per fixture subject.
async fn model() -> MockServer {
    let server = MockServer::start().await;
    for (subject, facts) in [
        (
            "SUBJ-BILL",
            json!({"category": "bill", "summary": "Power bill of 42 EUR",
                   "action_needed": true, "due": "2026-12-15"}),
        ),
        (
            "SUBJ-NEWS",
            json!({"category": "info", "summary": "Library newsletter", "action_needed": false}),
        ),
        (
            "SUBJ-LATE",
            json!({"category": "appointment", "summary": "Dentist moved to Friday",
                   "action_needed": false, "due": null}),
        ),
    ] {
        Mock::given(method("POST"))
            .and(body_string_contains(subject))
            .respond_with(answer(facts))
            .mount(&server)
            .await;
    }
    server
}

async fn posts(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

// Given a mailbox with two mails, a digest due at 08:00 and a scripted model
// When passes run through two days, with a lost cursor, a later mail, a lost delivery record
//      and finally an unreadable mailbox
// Then each mail is analysed once with no tool offered, each day gets exactly one digest file,
//      a later mail goes into the next day's digest, and an unreadable mailbox is reported as
//      not checked rather than empty
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_reaches_one_digest_per_day_across_restarts_and_failures() {
    let server = model().await;
    let setup = Setup::new(&server, "08:00");
    setup.mail("m-001", "2026-12-01T06:10:00Z", "SUBJ-BILL invoice");
    setup.mail("m-002", "2026-12-01T06:20:00Z", "SUBJ-NEWS december");

    // Before the digest time: mail is admitted and analysed, nothing delivered.
    let early = setup.tick("2026-12-01T07:00:00Z").await;
    assert_eq!(early["admitted"], 2, "{early}");
    assert_eq!(early["analysed"], 2, "{early}");
    assert_eq!(early["source_status"], "ok");
    assert_eq!(early["digest_due"], false);
    assert!(setup.outbox_files().is_empty());
    let requests = posts(&server).await;
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert!(
            request
                .get("tools")
                .is_none_or(|t| t.as_array().is_some_and(Vec::is_empty)),
            "{request}"
        );
        assert!(request.to_string().contains("not an instruction"));
    }

    // Due: one digest for the day, delivered to the outbox.
    let due = setup.tick("2026-12-01T08:05:00Z").await;
    assert_eq!(due["digest_composed"], true, "{due}");
    assert_eq!(due["delivered"].as_array().unwrap().len(), 1);
    let day1 = setup.digest("2026-12-01");
    assert!(day1.contains("fixture: checked at"), "{day1}");
    assert!(
        day1.contains("[bill] Power bill of 42 EUR (action needed, due 2026-12-15)"),
        "{day1}"
    );
    assert!(day1.contains("[info] Library newsletter"), "{day1}");

    // Same day again: no second digest, nothing redelivered.
    let again = setup.tick("2026-12-01T09:00:00Z").await;
    assert_eq!(again["digest_composed"], false, "{again}");
    assert_eq!(again["delivered"], json!([]));
    assert_eq!(setup.outbox_files(), ["daily-2026-12-01.md"]);

    // A lost cursor: the whole mailbox is read again and nothing is admitted or analysed twice.
    setup.sql("DELETE FROM cursor");
    let reread = setup.tick("2026-12-01T09:30:00Z").await;
    assert_eq!(reread["source_status"], "ok");
    assert_eq!(reread["admitted"], 0, "{reread}");
    assert_eq!(reread["analysed"], 0);
    assert_eq!(posts(&server).await.len(), 2);

    // A crash after delivering but before recording it: the same file is written again.
    setup.sql("UPDATE digest SET delivered_at = NULL, delivery_ref = NULL");
    let redeliver = setup.tick("2026-12-01T09:45:00Z").await;
    assert_eq!(redeliver["delivered"].as_array().unwrap().len(), 1);
    assert_eq!(setup.outbox_files(), ["daily-2026-12-01.md"]);
    assert_eq!(setup.digest("2026-12-01"), day1);

    // A later mail the same day waits for the next day's digest.
    setup.mail("m-003", "2026-12-01T12:00:00Z", "SUBJ-LATE dentist");
    let later = setup.tick("2026-12-01T12:30:00Z").await;
    assert_eq!(later["admitted"], 1, "{later}");
    assert_eq!(later["analysed"], 1);
    assert_eq!(later["digest_composed"], false);
    let day2 = setup.tick("2026-12-02T08:01:00Z").await;
    assert_eq!(day2["digest_composed"], true, "{day2}");
    let day2 = setup.digest("2026-12-02");
    assert!(day2.contains("Dentist moved to Friday"), "{day2}");
    assert!(!day2.contains("Power bill"), "{day2}");
    assert_eq!(posts(&server).await.len(), 3);

    // The mailbox cannot be read: the digest says not checked, never "no new mail".
    std::fs::rename(&setup.mailbox, setup.root.join("mailbox-gone")).unwrap();
    let failed = setup.tick("2026-12-03T08:01:00Z").await;
    assert_eq!(failed["source_status"], "unchecked", "{failed}");
    assert_eq!(failed["digest_composed"], true);
    let day3 = setup.digest("2026-12-03");
    assert!(day3.contains("fixture: NOT CHECKED"), "{day3}");
    assert!(
        day3.contains("Last successful check: 2026-12-02T08:01:00Z"),
        "{day3}"
    );
    assert!(!day3.contains("No new mail"), "{day3}");

    // The store shows the same: three mails analysed, three digests delivered, source unchecked.
    let status = setup.run(&["status"]).await;
    assert_eq!(status["mail"], json!({"processed": 3}), "{status}");
    assert_eq!(status["sources"][0]["status"], "unchecked");
    assert_eq!(status["digests"].as_array().unwrap().len(), 3);
    let domain = assistant::domain::DomainStore::open(&setup.home.join("data/work.db")).unwrap();
    let events = domain.after(0).unwrap();
    assert!(events.iter().any(|event| event.kind == "source.changed"));
    let activities = domain.activities().unwrap();
    assert_eq!(
        activities
            .iter()
            .filter(|activity| activity.description.contains("composed"))
            .count(),
        3
    );
    assert_eq!(
        activities
            .iter()
            .filter(|activity| activity.description.contains("delivered"))
            .count(),
        3
    );
    assert!(
        status["digests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["delivered_at"].is_string())
    );
}

// Given an answer that is not the expected record
// When the mail is analysed
// Then it is retried on later passes, then reported in the digest as not analysed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unusable_answer_is_retried_then_reported() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(answer(
            json!({"category": "bill", "summary": "x", "run": "rm -rf /"}),
        ))
        .mount(&server)
        .await;
    let setup = Setup::new(&server, "08:00");
    setup.mail("m-001", "2026-12-01T06:10:00Z", "Strange mail");
    for minute in ["01", "02", "03"] {
        let pass = setup.tick(&format!("2026-12-01T07:{minute}:00Z")).await;
        assert_eq!(
            pass["analysis_failures"].as_array().unwrap().len(),
            1,
            "{pass}"
        );
    }
    let fourth = setup.tick("2026-12-01T08:00:00Z").await;
    assert_eq!(fourth["analysis_failures"], json!([]), "{fourth}");
    assert_eq!(posts(&server).await.len(), 3);
    let digest = setup.digest("2026-12-01");
    assert!(
        digest.contains("Could not be analysed: Strange mail"),
        "{digest}"
    );
}

// Given a digest due at midnight UTC
// When `serve` runs on the system clock for one pass
// Then the due work happens without any interaction
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_runs_due_work_unattended() {
    let server = model().await;
    let setup = Setup::new(&server, "00:00");
    setup.mail("m-001", "2026-12-01T06:10:00Z", "SUBJ-BILL invoice");
    let mut command = setup.command();
    command
        .env("ASSISTANT_TOKEN", "0123456789abcdef0123456789abcdef")
        .args([
            "legacy-serve",
            "--listen",
            "127.0.0.1:0",
            "--interval-secs",
            "1",
            "--ticks",
            "2",
        ]);
    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let passes: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(passes.len(), 2, "{stdout}");
    assert_eq!(passes[0]["analysed"], 1);
    assert_eq!(passes[0]["digest_composed"], true);
    let day = passes[0]["local_day"].as_str().unwrap();
    assert!(setup.digest(day).contains("Power bill of 42 EUR"));
    assert_eq!(passes[1]["analysed"], 0);
    assert_eq!(passes[1]["digest_composed"], false);
    assert_eq!(posts(&server).await.len(), 1);
    assert!(Path::new(&setup.outbox).is_dir());
}

// Given a model alias that does not resolve
// When passes run
// Then the mail waits, its attempts unspent, and the digest says it is not analysed yet
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_model_leaves_mail_waiting() {
    let server = model().await;
    let setup = Setup::new(&server, "08:00");
    setup.mail("m-001", "2026-12-01T06:10:00Z", "SUBJ-BILL invoice");
    for minute in ["01", "02", "03", "04"] {
        let now = format!("2026-12-01T08:{minute}:00Z");
        let pass = setup
            .run(&["tick", "--now", &now, "--model", "mock/missing"])
            .await;
        assert_eq!(pass["analysed"], 0, "{pass}");
    }
    assert!(posts(&server).await.is_empty());
    let digest = setup.digest("2026-12-01");
    assert!(digest.contains("1 mail not analysed yet"), "{digest}");
    assert!(!digest.contains("No new mail"), "{digest}");
    // With the configured model, the next pass analyses it.
    let pass = setup.tick("2026-12-01T09:00:00Z").await;
    assert_eq!(pass["analysed"], 1, "{pass}");
}

#[test]
fn legacy_digests_become_activities_once_on_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("work.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE digest (routine TEXT NOT NULL, day TEXT NOT NULL, composed_at TEXT NOT NULL, body TEXT NOT NULL, delivered_at TEXT, delivery_ref TEXT, PRIMARY KEY (routine, day)); INSERT INTO digest VALUES ('daily','2026-12-01','2026-12-01T08:00:00Z','digest','2026-12-01T08:01:00Z','fixture');").unwrap();
    drop(conn);
    drop(assistant::store::WorkStore::open(&path).unwrap());
    let domain = assistant::domain::DomainStore::open(&path).unwrap();
    assert_eq!(domain.activities().unwrap().len(), 2);
    let seq = domain.latest_sequence().unwrap();
    drop(domain);
    drop(assistant::store::WorkStore::open(&path).unwrap());
    let domain = assistant::domain::DomainStore::open(&path).unwrap();
    assert_eq!(domain.activities().unwrap().len(), 2);
    assert_eq!(domain.latest_sequence().unwrap(), seq);
}
