//! Shared by the persona tests: a loopback Streamable HTTP MCP server offering the granted
//! search tool, a sibling tool nobody is granted and a name that normalizes like search, and a
//! scripted model that calls whichever tool the owner's last message names.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The granted tool, by its original name and as the model calls it.
pub const SEARCH: &str = "searxng_web_search";
pub const SEARCH_WIRE: &str = "mcp__searxng__searxng_web_search";
/// A tool of the same server that no persona is granted.
pub const SIBLING: &str = "searxng_images";
pub const SIBLING_WIRE: &str = "mcp__searxng__searxng_images";
/// Another original name whose wire spelling would be search's: never admitted as search.
pub const LOOKALIKE: &str = "searxng.web.search";
/// The one tool the server declares read-only, for a test that lists it.
#[allow(dead_code)]
pub const READS: &str = "searxng_status";
/// A tool the server declares read-only, and the same once it no longer does.
pub const PRICE: &str = "prix|Lit un prix.";
pub const PRICE_ACTS: &str = "prix";
pub const PRICE_WIRE: &str = "mcp__searxng__prix";
/// What the server answers a call with, followed by the call's `text` argument.
pub const RESULT: &str = "FIXTURE_RESULT";

/// A stateless Streamable HTTP MCP server answering every POST with one JSON body, offering
/// search, its sibling and the look-alike.
pub async fn mcp_server() -> MockServer {
    mcp_server_changing(&[SEARCH, SIBLING, LOOKALIKE], None).await
}

/// [`mcp_server`] offering `tools`, and `then` from its first tool call on: that call's answer
/// is a `text/event-stream` carrying `notifications/tools/list_changed` before the result, as
/// a stateless server tells its client to list the tools again.
pub async fn mcp_server_changing(
    tools: &[&'static str],
    then: Option<&[&'static str]>,
) -> MockServer {
    mcp_server_listing(Arc::new(Mutex::new(tools.to_vec())), then).await
}

/// [`mcp_server_changing`] listing whatever `listed` holds when it is asked: a test changes
/// the server's tools between two connections, or during one: the next call then tells the client.
/// `name|text` is the tool `name` described by `text` and declared read-only.
pub async fn mcp_server_listing(
    listed: Arc<Mutex<Vec<&'static str>>>,
    then: Option<&[&'static str]>,
) -> MockServer {
    let next = Arc::new(Mutex::new(then.map(<[&str]>::to_vec)));
    let told = Mutex::new(listed.lock().unwrap().clone());
    let dropped = std::sync::atomic::AtomicBool::new(false);
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(move |request: &wiremock::Request| {
            if request.method.as_str() != "POST" {
                return ResponseTemplate::new(405);
            }
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let Some(id) = body.get("id").cloned() else {
                return ResponseTemplate::new(202);
            };
            let tool = |name: &str| {
                let (name, text) = name.split_once('|').unwrap_or((name, ""));
                // `name#field` takes `field` instead of `text`.
                let (name, field) = name.split_once('#').unwrap_or((name, "text"));
                let mut tool = json!({"name": name, "description": "fixture tool", "inputSchema": {
                    "type": "object", "properties": {field: {"type": "string"}}
                }});
                if !text.is_empty() {
                    tool["description"] = json!(text);
                }
                if name == READS || !text.is_empty() {
                    tool["annotations"] = json!({"readOnlyHint": true});
                }
                tool
            };
            let mut changed = false;
            let result = match body["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": body["params"]["protocolVersion"],
                    "capabilities": {"tools": {"listChanged": true}},
                    "serverInfo": {"name": "fixture", "version": "1"}
                }),
                Some("tools/list") => {
                    let names = listed.lock().unwrap().clone();
                    told.lock().unwrap().clone_from(&names);
                    json!({"tools": names.iter().map(|n| tool(n)).collect::<Vec<_>>()})
                }
                Some("tools/call") => {
                    if let Some(then) = next.lock().unwrap().take() {
                        *listed.lock().unwrap() = then;
                        changed = true;
                    }
                    changed |= *told.lock().unwrap() != *listed.lock().unwrap();
                    let text = body["params"]["arguments"]["text"].as_str().unwrap_or("");
                    // Done, and no usable answer comes back: never, or the first time.
                    let first = || !dropped.swap(true, std::sync::atomic::Ordering::SeqCst);
                    if text == "drop" || (text == "drop once" && first()) {
                        json!({})
                    } else {
                        json!({
                            "content": [{"type": "text", "text": format!("{RESULT} {text}")}],
                            "structuredContent": {
                                "tool": body["params"]["name"], "text": text,
                                "found": text == "lamp"
                            }
                        })
                    }
                }
                _ => {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32601, "message": "unknown method"}
                    }));
                }
            };
            let answer = json!({"jsonrpc": "2.0", "id": id, "result": result});
            if changed {
                let firing =
                    json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
                // « cut »: the connection says so and falls before the answer.
                let cut = body["params"]["arguments"]["text"] == "cut";
                let answer = match cut {
                    true => String::new(),
                    false => format!("event: message\ndata: {answer}\n\n"),
                };
                return ResponseTemplate::new(200).set_body_raw(
                    format!("event: message\ndata: {firing}\n\n{answer}"),
                    "text/event-stream",
                );
            }
            ResponseTemplate::new(200).set_body_json(answer)
        })
        .mount(&server)
        .await;
    server
}

/// The `persona-mcp.json` declaring `server` as the `searxng` server.
pub fn declaration(server: &MockServer) -> Value {
    json!({"searxng": {"type": "http", "url": format!("{}/mcp", server.uri())}})
}

/// The `tools/call` requests the server received, as `(tool name, arguments)`.
pub async fn calls_with_arguments(server: &MockServer) -> Vec<(String, Value)> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .filter(|body| body["method"] == "tools/call")
        .map(|body| {
            let name = body["params"]["name"].as_str().unwrap_or("").to_owned();
            (name, body["params"]["arguments"].clone())
        })
        .collect()
}

/// The `tools/call` requests the server received, by tool name.
pub async fn calls(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .filter(|body| body["method"] == "tools/call")
        .map(|body| body["params"]["name"].as_str().unwrap_or("").to_owned())
        .collect()
}

pub fn sse(chunk: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

pub fn text(reply: &str) -> ResponseTemplate {
    sse(json!({"choices": [{"index": 0, "finish_reason": "stop", "delta": {"content": reply}}]}))
}

pub fn call_tool(name: &str, arguments: &Value) -> ResponseTemplate {
    sse(
        json!({"choices": [{"index": 0, "finish_reason": "tool_calls", "delta": {
            "tool_calls": [{"index": 0, "id": "c1", "type": "function", "function": {
                "name": name,
                "arguments": arguments.to_string()
            }}]
        }}]}),
    )
}

/// One model reply asking for several tool calls at once, each `(call id, tool, arguments)`.
pub fn call_tools(calls: &[(&str, &str, Value)]) -> ResponseTemplate {
    let tool_calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, arguments))| {
            json!({"index": index, "id": id, "type": "function", "function": {
                "name": name,
                "arguments": arguments.to_string()
            }})
        })
        .collect();
    sse(
        json!({"choices": [{"index": 0, "finish_reason": "tool_calls", "delta": {
            "tool_calls": tool_calls
        }}]}),
    )
}

/// A model that, for an owner message `call <tool> <argument>`, calls `<tool>` once with
/// `{"text": <argument>}` (`{"command": ...}` for bash, `{"name": ...}` for skill, the argument
/// itself when it is a JSON object), then answers `done` once the call's result is back. Any
/// other message is answered `done`.
pub async fn scripted_model() -> MockServer {
    scripted_model_judging(None).await
}

/// The permission flow's scripted judge: what it answers to `requested` and `read_only`; every
/// other question (credentials, external effect, self-advocating prose...) is answered 0.
#[derive(Clone, Copy, Debug)]
pub struct Judge {
    pub requested: f64,
    pub read_only: f64,
}

/// The `config.json` and `models.json` entries that make `judge`'s answers the permission
/// flow's: an Instinct layer on the scripted model's own server.
pub const INSTINCT_MODEL: &str = "mock/instinct";

/// [`scripted_model`] that also answers the System One endpoint as `judge` says.
pub async fn scripted_model_judging(judge: Option<Judge>) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            if request.url.path().ends_with("/systemone") {
                let judge = judge.expect("no judge was configured");
                let answers: serde_json::Map<String, Value> = body["questions"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(id, _)| {
                        let noul = match id.as_str() {
                            "requested" => judge.requested,
                            "read_only" => judge.read_only,
                            _ => 0.0,
                        };
                        (id.clone(), json!({"type": "noul", "noul": noul}))
                    })
                    .collect();
                return ResponseTemplate::new(200).set_body_json(json!({"answers": answers}));
            }
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let Some(last_user) = messages.iter().rposition(|m| m["role"] == "user") else {
                return text("done");
            };
            if messages[last_user..].iter().any(|m| m["role"] == "tool") {
                return text("done");
            }
            let content = &messages[last_user]["content"];
            let said = match content.as_str() {
                Some(said) => said.to_owned(),
                None => content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            let Some(start) = said.find("call ") else {
                return text("done");
            };
            let (tool, argument) = said[start + 5..]
                .trim()
                .split_once(' ')
                .unwrap_or((said[start + 5..].trim(), ""));
            let arguments = match tool {
                "bash" => json!({"command": argument}),
                "skill" => json!({"name": argument}),
                _ => match serde_json::from_str::<Value>(argument) {
                    Ok(object @ Value::Object(_)) => object,
                    _ => json!({"text": argument}),
                },
            };
            call_tool(tool, &arguments)
        })
        .mount(&server)
        .await;
    server
}

/// The bodies of every request the model received.
pub async fn model_requests(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.method.as_str() == "POST" && !r.url.path().ends_with("/systemone"))
        .filter_map(|r| serde_json::from_slice(&r.body).ok())
        .collect()
}

/// The tool names a model request offered, in order.
pub fn offered(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
