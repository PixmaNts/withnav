//! What a home that was never used starts with, through the real program: the Coordinator alone,
//! the three other built-in personas offered, and nothing of that changed by a restart, a start cut
//! short, a backup or a restore. A home already used keeps what it had.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_bosco");

/// A home with authentication off, so that the test asks as the owner.
fn home(root: &Path, name: &str) -> PathBuf {
    let home = root.join(name);
    std::fs::create_dir_all(home.join("config")).unwrap();
    let off = json!({"authentication": "off-anyone-can-take-control"});
    std::fs::write(home.join("config/bosco.json"), off.to_string()).unwrap();
    home
}

fn bosco(home: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg("--home")
        .arg(home)
        .env_remove("BOSCO_HOME")
        .env_remove("BOSCO_LOG")
        .env_remove(assistant::vault::KEY_FILE_ENV)
        .env_remove(assistant::vault::CREDENTIALS_ENV)
        .env("XDG_CONFIG_HOME", home.join("xdg-config"))
        .env("BOSCO_TOKEN", "0123456789abcdef0123456789abcdef");
    command
}

struct Server {
    child: Child,
    address: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(home: &Path) -> Self {
        let mut child = bosco(home)
            .args(["serve", "--listen", "127.0.0.1:0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let address = lines
            .by_ref()
            .map_while(Result::ok)
            .find_map(|line| line.strip_prefix("Bosco listening on ").map(str::to_owned))
            .expect("the server starts");
        std::thread::spawn(move || lines.for_each(drop));
        Self { child, address }
    }

    async fn get(&self, path: &str) -> Value {
        let answer = reqwest::Client::new()
            .get(format!("{}{path}", self.address))
            .header("x-assistant-request", "1")
            .send()
            .await
            .unwrap();
        assert!(answer.status().is_success(), "{path}: {}", answer.status());
        answer.json().await.unwrap()
    }

    async fn personas(&self) -> Vec<String> {
        let list = self.get("/api/v1/personas").await;
        let ids = list["personas"].as_array().unwrap().iter();
        ids.map(|p| p["id"].as_str().unwrap().to_owned()).collect()
    }

    /// Each persona that waits for something, with its state.
    async fn changes(&self) -> Vec<(String, String)> {
        let body = self.get("/api/v1/persona-changes").await;
        let all = body["changes"].as_array().unwrap().iter();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        all.map(|c| (text(&c["persona"]), text(&c["state"])))
            .collect()
    }

    async fn add(&self, persona: &str) -> u16 {
        reqwest::Client::new()
            .post(format!(
                "{}/api/v1/personas/{persona}/restore",
                self.address
            ))
            .header("origin", &self.address)
            .header("x-assistant-request", "1")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }
}

fn offered() -> Vec<(String, String)> {
    ["budget", "ops", "shopper"]
        .map(|id| (id.to_owned(), "available".to_owned()))
        .to_vec()
}

const FOUR: [&str; 4] = ["coordinator", "budget", "ops", "shopper"];

#[tokio::test]
async fn a_new_home_has_the_coordinator_alone_and_offers_the_others() {
    let root = tempfile::tempdir().unwrap();
    let first = home(root.path(), "home");
    for _ in 0..2 {
        let server = Server::start(&first);
        assert_eq!(server.personas().await, ["coordinator"]);
        assert_eq!(server.changes().await, offered());
    }
    for id in &FOUR[1..] {
        assert!(!first.join("personas").join(id).exists(), "{id}");
    }

    let backup = root.path().join("backup");
    let done = bosco(&first).arg("backup").arg(&backup).output().unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let copy = root.path().join("copy");
    let done = bosco(&copy).arg("restore").arg(&backup).output().unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let server = Server::start(&copy);
    assert_eq!(server.personas().await, ["coordinator"]);
    assert_eq!(server.changes().await, offered());
    drop(server);

    let server = Server::start(&first);
    assert_eq!(server.add("budget").await, 200);
    drop(server);
    let server = Server::start(&first);
    assert_eq!(server.personas().await, ["coordinator", "budget"]);
    assert_eq!(server.changes().await, offered()[1..]);
}

// A first start stopped after one persona was set apart: no engine yet, so it is still new. The
// definitions another command wrote before it (install-service reads them) are Bosco's own, and one
// the owner wrote himself is his to keep.
#[tokio::test]
async fn a_first_start_cut_short_is_finished_and_a_persona_he_wrote_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let home = home(root.path(), "home");
    let personas = home.join("config/personas");
    std::fs::create_dir_all(&personas).unwrap();
    let marker = json!({"stage": "erased", "never": true, "folder": null, "root": null});
    std::fs::write(personas.join("budget.deleted"), marker.to_string()).unwrap();
    let shopper = include_str!("../assets/personas/shopper.md");
    std::fs::write(personas.join("shopper.md"), shopper).unwrap();
    let ops = format!("{}\nMine.\n", include_str!("../assets/personas/ops.md"));
    std::fs::write(personas.join("ops.md"), &ops).unwrap();
    let server = Server::start(&home);
    assert_eq!(server.personas().await, ["coordinator", "ops"]);
    let mut apart = offered();
    apart.remove(1);
    assert_eq!(server.changes().await, apart);
    assert_eq!(
        std::fs::read_to_string(personas.join("ops.md")).unwrap(),
        ops
    );
}

// Bosco 0.13.0 wrote its definitions in English (install-service writes them before the first
// start): that text is still Bosco's own, not the owner's, and stays on disk as it is.
#[tokio::test]
async fn the_english_definitions_of_an_earlier_version_are_not_taken_for_his() {
    let root = tempfile::tempdir().unwrap();
    let home = home(root.path(), "home");
    let personas = home.join("config/personas");
    std::fs::create_dir_all(&personas).unwrap();
    let header =
        "tools:\n  read: true\n  grep: true\n  glob: true\n  write: true\n  edit: true\n---\n";
    let budget = format!(
        "---\ndescription: Reasons about budgets from supplied facts\n{header}Help the owner reason about budgets using supplied facts; distinguish estimates from verified amounts. Ask before consequential action.\n"
    );
    let ops = format!(
        "---\ndescription: Plans operational work\n{header}Help plan operational work from supplied context. Do not execute changes or claim services were contacted.\n"
    );
    let shopper = format!(
        "---\ndescription: Compares shopping choices\nmcp:\n  - server: searxng\n    tool: searxng_web_search\n{header}Help compare shopping choices using available information; do not purchase, order, or claim to contact a seller.\n"
    );
    let written = [("budget", budget), ("ops", ops), ("shopper", shopper)];
    for (id, text) in &written {
        std::fs::write(personas.join(format!("{id}.md")), text).unwrap();
    }
    let server = Server::start(&home);
    assert_eq!(server.personas().await, ["coordinator"]);
    assert_eq!(server.changes().await, offered());
    for (id, text) in &written {
        let file = personas.join(format!("{id}.md"));
        assert_eq!(&std::fs::read_to_string(file).unwrap(), text);
    }
}

#[tokio::test]
async fn a_home_already_used_keeps_its_personas() {
    let root = tempfile::tempdir().unwrap();
    let home = home(root.path(), "home");
    std::fs::create_dir_all(home.join("data")).unwrap();
    assistant_engine::Engine::open(home.join("data/engine.db"))
        .unwrap()
        .close();
    let server = Server::start(&home);
    assert_eq!(server.personas().await, FOUR);
    assert_eq!(server.changes().await, []);
}

// A webhook provisioned before the first start opened the engine: the home then passed for one
// already used and served three personas nobody had added (found by reading on 2026-12-24).
#[tokio::test]
async fn a_webhook_provisioned_first_leaves_the_home_new() {
    let root = tempfile::tempdir().unwrap();
    let home = home(root.path(), "home");
    let done = bosco(&home)
        .args(["webhook", "provision", "--workflow", "wake", "--token-file"])
        .arg(root.path().join("token"))
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let server = Server::start(&home);
    assert_eq!(server.personas().await, ["coordinator"]);
    assert_eq!(server.changes().await, offered());
}

// Bosco refuses to start with more than sixteen personas, the four it comes with counted even when
// they are not added: a thirteenth of the owner's own was accepted, and Bosco no longer started.
#[tokio::test]
async fn a_thirteenth_persona_of_his_own_is_refused_before_it_is_written() {
    let root = tempfile::tempdir().unwrap();
    let home = home(root.path(), "home");
    let personas = home.join("config/personas");
    std::fs::create_dir_all(&personas).unwrap();
    let text = include_str!("../assets/personas/ops.md");
    for n in 0..11 {
        std::fs::write(personas.join(format!("mine{n}.md")), text).unwrap();
    }
    let server = Server::start(&home);
    assert_eq!(server.personas().await.len(), 12);
    let client = reqwest::Client::new();
    let view: Value = client
        .get(format!(
            "{}/api/v1/personas/mine0/definition",
            server.address
        ))
        .header("origin", &server.address)
        .header("x-assistant-request", "1")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tools: Vec<Value> = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| json!({"group": group["id"], "whole": false, "granted": []}))
        .collect();
    let body = json!({
        "revision": "new", "description": "Mine.", "role": "Helps.", "model": null,
        "access": view["access"], "root": null, "tools": tools, "mcp": [],
    });
    let create = async |id: &str| {
        let answer = client
            .put(format!(
                "{}/api/v1/personas/{id}/definition",
                server.address
            ))
            .header("origin", &server.address)
            .header("x-assistant-request", "1")
            .json(&body)
            .send()
            .await
            .unwrap();
        (answer.status().as_u16(), answer.text().await.unwrap())
    };
    let (status, said) = create("twelfth").await;
    assert!((200..300).contains(&status), "{status} {said}");
    let (status, said) = create("thirteenth").await;
    assert_eq!(status, 422, "{said}");
    assert!(said.contains("12 personas of your own"), "{said}");
    assert!(!personas.join("thirteenth.md").exists());
    drop(server);
    let server = Server::start(&home);
    assert_eq!(server.personas().await.len(), 13);
}
