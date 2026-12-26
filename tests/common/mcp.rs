//! An MCP manager on the fixture server, and what calling its tools needs.

use std::time::Duration;

use serde_json::{Value, json};
use withnav::mcp::McpManager;
use withnav::settings::Settings;
use withnav::tools::ToolContext;

/// A manager of the server `fixture`, which gets `env`; `server` adds to or replaces its
/// settings.
pub fn manager(env: Value, server: Value) -> std::sync::Arc<McpManager> {
    let mut config = json!({
        "command": [super::python(), concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mcp_server.py")],
        "env": env,
        "call_timeout_ms": 2000,
    });
    if let (Some(config), Some(extra)) = (config.as_object_mut(), server.as_object()) {
        config.extend(extra.clone());
    }
    let mut settings = Settings::default();
    settings.set_dotted("mcp", json!({ "fixture": config }));
    McpManager::start(&settings)
}

pub async fn ready(manager: &McpManager) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !manager.statuses().iter().any(|s| s.state == "ready") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("fixture must initialize: {:?}", manager.statuses()));
}

pub fn context() -> ToolContext {
    ToolContext {
        secrets: None,
        binding: None,
        workspace: std::env::temp_dir(),
        writable_roots: vec![],
        readable_roots: vec![],
    }
}
