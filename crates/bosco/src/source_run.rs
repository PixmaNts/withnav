//! The host's one scheduled run of a source: fetch, run the approved N1 program on the fetched
//! body, project its object result onto the declared payload and admit the result as the source's
//! event. The engine checks the source's active generation and writes health with the admission
//! in one transaction; the schedule loop calls this function.

use std::future::Future;
use std::pin::Pin;

use bosco_core::canonical;
use bosco_core::n0::{schema, value};
use bosco_engine::ports::transform::{TransformReply, TransformRequest};
use bosco_engine::{Engine, EngineError, SourceAdmission};
use bosco_n1_worker::protocol::MAX_REQUEST_BYTES;
use bosco_n1_worker::{Limits, Task};
use serde_json::{Value, json};

use crate::source_fetch::{FetchRefusal, Fetched};

/// One fetch attempt the host runs for a source URL: the production transport or a test one.
pub(crate) type FetchBox = Pin<Box<dyn Future<Output = Result<Fetched, FetchRefusal>> + Send>>;

/// What one scheduled run of a source came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SourceRun {
    /// An event was admitted with this id.
    Admitted { admission_id: i64 },
    /// The event id was already admitted for this source; nothing new was stored.
    Duplicate { admission_id: i64 },
    /// The source is not active (never installed, or stopped).
    Stopped,
    /// Another approval advanced the generation while the run was in flight.
    Superseded,
    /// The run failed before admission; health records this short fixed reason.
    Unhealthy { reason: String },
}

/// Run one scheduled fetch and transform of `source_id`: read the active definition and
/// generation, check the optional claim binding `(generation, version)` so a queued run refuses
/// to fetch after a stop or a replacement approval, fetch its URL once, build the N1 request with
/// the transform default limits (refusing it past the worker's whole-request bound), run the
/// worker, project its object result onto the declared payload schema and admit it with the
/// field's value as the event id.
pub(crate) async fn run_source_once(
    engine: &Engine,
    source_id: &str,
    bound: Option<(i64, i64)>,
    fetch: impl FnOnce(String) -> FetchBox,
) -> Result<SourceRun, EngineError> {
    let Some(active) = engine.active_source(source_id)? else {
        return Ok(SourceRun::Stopped);
    };
    if bound.is_some_and(|(generation, version)| {
        active.generation != generation || active.version != version
    }) {
        return Ok(SourceRun::Stopped);
    }
    let definition = &active.definition;
    let url = definition["fetch"]["url"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let fetched = match fetch(url).await {
        Ok(fetched) => fetched,
        Err(refusal) => {
            let reason = format!("fetch:{}", refusal.code());
            return unhealthy(engine, source_id, active.generation, &reason).await;
        }
    };
    let source = json!({
        "body": fetched.body,
        "status": fetched.status,
        "fetched_at": fetched.fetched_at,
    });
    let limits = Limits::default();
    let task = Task {
        source,
        program: definition["program"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        limits,
    };
    let request_len = serde_json::to_vec(&task)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if request_len > MAX_REQUEST_BYTES {
        return unhealthy(engine, source_id, active.generation, "request_too_large").await;
    }
    let Task {
        source,
        program,
        limits,
    } = task;
    let request = TransformRequest {
        source,
        program,
        cpu_ms: limits.cpu_ms,
        memory_bytes: limits.memory_bytes,
        output_bytes: limits.output_bytes,
    };
    let result = match engine.run_transform(request).await {
        TransformReply::Result(result) => result,
        TransformReply::Failed { code, message } => {
            tracing::warn!(
                source = %source_id,
                ?code,
                %message,
                "the source program failed in the N1 worker"
            );
            #[cfg(test)]
            eprintln!("source_run {source_id}: worker failed: {code:?}: {message}");
            return unhealthy(engine, source_id, active.generation, "program_failed").await;
        }
    };
    let Some(payload) = project_payload(&result, &definition["event"]["payload"]) else {
        return unhealthy(engine, source_id, active.generation, "payload_invalid").await;
    };
    let id_field = definition["event"]["id_field"].as_str().unwrap_or_default();
    let Some(event_id) = payload
        .get(id_field)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
    else {
        return unhealthy(engine, source_id, active.generation, "payload_invalid").await;
    };
    Ok(
        match engine
            .admit_source_event(source_id, active.generation, payload, &event_id)
            .await?
        {
            SourceAdmission::Admitted { admission_id } => SourceRun::Admitted { admission_id },
            SourceAdmission::Duplicate { admission_id } => SourceRun::Duplicate { admission_id },
            SourceAdmission::Stopped => SourceRun::Stopped,
            SourceAdmission::Superseded => SourceRun::Superseded,
        },
    )
}

async fn unhealthy(
    engine: &Engine,
    source_id: &str,
    generation: i64,
    reason: &str,
) -> Result<SourceRun, EngineError> {
    engine
        .record_source_unhealthy(source_id, generation, reason)
        .await?;
    Ok(SourceRun::Unhealthy {
        reason: reason.to_owned(),
    })
}

/// Project the program's result onto the declared payload object schema: required fields and
/// declared properties are kept with their declared types, undeclared fields are dropped, and a
/// non-object, missing required field or wrong type fails. So does an integer beyond 2^53, which a
/// reader of JSON such as the page would round.
fn project_payload(result: &Value, payload_schema: &Value) -> Option<Value> {
    let schema_type = schema::from_schema(payload_schema).ok()?;
    let decoded = value::Value::from_json(result, &schema_type).ok()?;
    match decoded {
        value::Value::Object(_) => {
            canonical::parse(decoded.to_json().ok()?.to_string().as_bytes()).ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_fetch::{LoopbackHttp, MAX_BODY_BYTES, fetch_once, serve_loopback};
    use axum::Router;
    use axum::body::Body;
    use axum::http::{StatusCode, header};
    use axum::response::Response as AxumResponse;
    use axum::routing::get;
    use bosco_core::api::web::RunQuery;
    use bosco_engine::ports::transform::TransformRunner;
    use bosco_engine::{Engine, Proposal};
    use serde_json::{Value, json};
    use std::path::Path;
    use std::sync::Arc;

    fn open_engine(path: &Path) -> Engine {
        let engine = Engine::open(path).unwrap();
        engine.set_personas(["bosco", "budget"]);
        let worker = crate::n1::test_worker();
        if let Err(reason) = worker.available() {
            panic!("the N1 worker is unavailable for the source run tests: {reason}");
        }
        engine.set_transform_runner(Arc::new(worker));
        engine
    }

    fn source_definition(id: &str, url: &str, program: &str) -> Value {
        json!({
            "lang": 1, "kind": "source", "id": id,
            "description": "Lit le flux des prix",
            "schedule": {"expression": "0 8 * * *", "timezone": "Europe/Paris"},
            "fetch": {"url": url},
            "program": program,
            "event": {
                "payload": {
                    "type": "object",
                    "properties": {"id": {"type": "string"}, "amount": {"type": "integer"}},
                    "required": ["id", "amount"]
                },
                "id_field": "id"
            }
        })
    }

    async fn approve_source(engine: &Engine, document: &Value) {
        let Proposal::Proposed { proposal, .. } = engine
            .propose_source(serde_json::to_vec(document).unwrap())
            .await
            .unwrap()
        else {
            panic!("the source was refused");
        };
        engine
            .accept_definition(&proposal, Vec::new())
            .await
            .unwrap()
            .unwrap();
    }

    async fn approve_reader(engine: &Engine) {
        let workflow = json!({
            "lang": 1, "kind": "workflow", "id": "reader", "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": "source.prices@1"}],
            "limits": {"allowance_s": 60},
            "outputs": {"amount": {"type": "integer"}},
            "steps": [{"id": "read", "output": {"amount": "event.payload.amount"}}]
        });
        let Proposal::Proposed { proposal, .. } = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap()
        else {
            panic!("the reader workflow was refused");
        };
        engine
            .accept_definition(&proposal, Vec::new())
            .await
            .unwrap()
            .unwrap();
    }

    fn loopback_fetch(addr: std::net::SocketAddr) -> impl FnOnce(String) -> FetchBox {
        move |url| Box::pin(async move { fetch_once(&url, &LoopbackHttp { addr }).await })
    }

    fn json_response(status: StatusCode, body: &Value) -> AxumResponse {
        AxumResponse::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(body).unwrap()))
            .unwrap()
    }

    async fn feed() -> AxumResponse {
        json_response(
            StatusCode::OK,
            &json!({
                "items": [
                    {"id": "a-1", "amount": 2, "extra": "ignored"},
                    {"id": "a-2", "amount": 5}
                ]
            }),
        )
    }

    async fn moved() -> AxumResponse {
        AxumResponse::builder()
            .status(StatusCode::FOUND)
            .header(header::LOCATION, "/feed")
            .body(Body::empty())
            .unwrap()
    }

    async fn huge_feed() -> AxumResponse {
        let body = serde_json::to_vec(&json!({
            "id": "big",
            "data": "x".repeat(1_048_478)
        }))
        .unwrap();
        assert!(body.len() <= MAX_BODY_BYTES);
        assert!(body.len() > MAX_BODY_BYTES - 200);
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap()
    }

    // Given an approved source whose feed returns two items and a subscribed workflow
    // When one source run fetches the feed and runs the N1 program picking the first item
    // Then one event is admitted, the workflow runs with its amount, health is checked, and the
    //   same feed again is a duplicate with no second event or run
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_feed_item_becomes_one_event_and_its_workflow_runs() {
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        let addr = serve_loopback(Router::new().route("/feed", get(feed))).await;
        approve_source(
            &engine,
            &source_definition(
                "prices",
                "https://example.test/feed",
                "source['body']['items'][0]",
            ),
        )
        .await;
        approve_reader(&engine).await;

        let first = run_source_once(&engine, "source.prices", None, loopback_fetch(addr))
            .await
            .unwrap();
        assert_eq!(first, SourceRun::Admitted { admission_id: 1 });
        assert_eq!(engine.drive_source_runs("source.prices").await.unwrap(), 1);
        let detail = engine.run("event:1:reader").unwrap().unwrap();
        assert_eq!(detail.item.state, "succeeded");
        assert_eq!(detail.outputs[0].value, json!(2));
        let sources = engine.sources().unwrap();
        assert_eq!(sources[0].health, "checked");
        assert_eq!(sources[0].last_error, None);
        assert!(sources[0].last_success.is_some());

        let second = run_source_once(&engine, "source.prices", None, loopback_fetch(addr))
            .await
            .unwrap();
        assert_eq!(second, SourceRun::Duplicate { admission_id: 1 });
        assert_eq!(engine.drive_source_runs("source.prices").await.unwrap(), 0);
        assert!(engine.run("event:2:reader").unwrap().is_none());
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 1);
    }

    // Given a source whose program output misses the declared id field or raises
    // When one source run fetches and runs it
    // Then health records payload_invalid or program_failed, and nothing is admitted
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bad_program_result_marks_health_and_admits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        let addr = serve_loopback(Router::new().route("/feed", get(feed))).await;
        approve_source(
            &engine,
            &source_definition(
                "prices",
                "https://example.test/feed",
                "{'amount': source['body']['items'][0]['amount']}",
            ),
        )
        .await;
        approve_reader(&engine).await;
        let run = run_source_once(&engine, "source.prices", None, loopback_fetch(addr))
            .await
            .unwrap();
        assert_eq!(
            run,
            SourceRun::Unhealthy {
                reason: "payload_invalid".into()
            }
        );
        let sources = engine.sources().unwrap();
        assert_eq!(sources[0].health, "could_not_check");
        assert_eq!(sources[0].last_error.as_deref(), Some("payload_invalid"));
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 0);

        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        approve_source(
            &engine,
            &source_definition("prices", "https://example.test/feed", "source['missing']"),
        )
        .await;
        let run = run_source_once(&engine, "source.prices", None, loopback_fetch(addr))
            .await
            .unwrap();
        assert_eq!(
            run,
            SourceRun::Unhealthy {
                reason: "program_failed".into()
            }
        );
        let sources = engine.sources().unwrap();
        assert_eq!(sources[0].health, "could_not_check");
        assert_eq!(sources[0].last_error.as_deref(), Some("program_failed"));
    }

    // Given a source whose program returns an integer JSON readers would round, or an empty id
    // When one source run projects it
    // Then nothing is admitted and health says so, while the largest exact integer is admitted
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_payload_that_would_be_rounded_or_has_no_id_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        let addr = serve_loopback(Router::new().route("/feed", get(feed))).await;
        for (id, program, admitted) in [
            ("exact", "{'id': 'a', 'amount': 9007199254740991}", true),
            ("rounded", "{'id': 'a', 'amount': 9007199254740992}", false),
            ("unnamed", "{'id': '', 'amount': 1}", false),
        ] {
            let url = "https://example.test/feed";
            approve_source(&engine, &source_definition(id, url, program)).await;
            let source = format!("source.{id}");
            let run = run_source_once(&engine, &source, None, loopback_fetch(addr))
                .await
                .unwrap();
            let refused = SourceRun::Unhealthy {
                reason: "payload_invalid".into(),
            };
            assert_eq!(run != refused, admitted, "{id}: {run:?}");
        }
    }

    // Given a feed whose JSON body fits the fetch cap but whose whole worker request does not
    // When one source run fetches it
    // Then the request is refused before the worker as request_too_large and nothing is admitted
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_oversize_request_is_refused_as_request_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        let addr = serve_loopback(Router::new().route("/huge", get(huge_feed))).await;
        approve_source(
            &engine,
            &source_definition("prices", "https://example.test/huge", "source['body']"),
        )
        .await;
        let run = run_source_once(&engine, "source.prices", None, loopback_fetch(addr))
            .await
            .unwrap();
        assert_eq!(
            run,
            SourceRun::Unhealthy {
                reason: "request_too_large".into()
            }
        );
        let sources = engine.sources().unwrap();
        assert_eq!(sources[0].health, "could_not_check");
        assert_eq!(sources[0].last_error.as_deref(), Some("request_too_large"));
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 0);
    }

    // Given a fetch refused by the broker
    // When one source run fetches it
    // Then health records the fixed fetch code and stops without admitting anything
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fetch_refusal_records_health_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        let addr = serve_loopback(Router::new().route("/redirect", get(moved))).await;
        approve_source(
            &engine,
            &source_definition("prices", "https://example.test/redirect", "source['body']"),
        )
        .await;
        let run = run_source_once(&engine, "source.prices", None, loopback_fetch(addr))
            .await
            .unwrap();
        assert_eq!(
            run,
            SourceRun::Unhealthy {
                reason: "fetch:status_302".into()
            }
        );
        let sources = engine.sources().unwrap();
        assert_eq!(sources[0].health, "could_not_check");
        assert_eq!(sources[0].last_error.as_deref(), Some("fetch:status_302"));
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 0);
    }

    // Given a source whose generation moves to a new approved version while the fetch is in flight
    // When the fetched payload reaches admission
    // Then nothing is admitted and the source reports the stale generation as superseded
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_generation_moved_between_fetch_and_admission_admits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        let addr = serve_loopback(Router::new().route("/feed", get(feed))).await;
        approve_source(
            &engine,
            &source_definition(
                "prices",
                "https://example.test/feed",
                "source['body']['items'][0]",
            ),
        )
        .await;
        approve_reader(&engine).await;
        let bumping = engine.clone();
        let fetch = move |url: String| -> FetchBox {
            let engine = bumping.clone();
            Box::pin(async move {
                let fetched = fetch_once(&url, &LoopbackHttp { addr }).await;
                let mut next = source_definition(
                    "prices",
                    "https://example.test/feed",
                    "source['body']['items'][0]",
                );
                next["description"] = json!("Deuxième version");
                let Proposal::Proposed { proposal, .. } = engine
                    .propose_source(serde_json::to_vec(&next).unwrap())
                    .await
                    .unwrap()
                else {
                    panic!("the second version was refused");
                };
                engine
                    .accept_definition(&proposal, Vec::new())
                    .await
                    .unwrap()
                    .unwrap();
                fetched
            })
        };
        let run = run_source_once(&engine, "source.prices", None, fetch)
            .await
            .unwrap();
        assert_eq!(run, SourceRun::Superseded);
        assert!(engine.run("event:1:reader").unwrap().is_none());
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 0);
        let sources = engine.sources().unwrap();
        assert_eq!(sources[0].active_version, 2);
        assert_eq!(sources[0].generation, 2);
    }

    // Given a program result with undeclared fields
    // When it is projected onto the declared payload schema
    // Then the extra fields are dropped and a missing required field or non-object result fails
    #[test]
    fn projection_keeps_declared_fields_and_drops_extra_ones() {
        let schema = json!({
            "type": "object",
            "properties": {"id": {"type": "string"}, "amount": {"type": "integer"}},
            "required": ["id", "amount"]
        });
        assert_eq!(
            project_payload(&json!({"id": "a", "amount": 2, "extra": true}), &schema),
            Some(json!({"id": "a", "amount": 2}))
        );
        assert_eq!(project_payload(&json!({"amount": 2}), &schema), None);
        assert_eq!(project_payload(&json!([1, 2]), &schema), None);
    }

    // Given a source whose owner stops it while the fetch is in flight
    // When the fetched payload reaches admission
    // Then nothing is admitted, the source stays stopped and its health is untouched
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fetch_in_flight_when_the_stop_lands_admits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        let addr = serve_loopback(Router::new().route("/feed", get(feed))).await;
        approve_source(
            &engine,
            &source_definition(
                "prices",
                "https://example.test/feed",
                "source['body']['items'][0]",
            ),
        )
        .await;
        approve_reader(&engine).await;
        let stopping = engine.clone();
        let fetch = move |url: String| -> FetchBox {
            let engine = stopping.clone();
            Box::pin(async move {
                let fetched = fetch_once(&url, &LoopbackHttp { addr }).await;
                let bosco_engine::SourceStop::Stopped(item) =
                    engine.stop_source("source.prices", 1).await.unwrap()
                else {
                    panic!("not stopped");
                };
                assert_eq!(item.state, "stopped");
                fetched
            })
        };
        let run = run_source_once(&engine, "source.prices", None, fetch)
            .await
            .unwrap();
        assert_eq!(run, SourceRun::Stopped);
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 0);
        let sources = engine.sources().unwrap();
        assert_eq!(sources[0].state, "stopped");
        assert_eq!(sources[0].health, "unknown");
    }

    // The workflow-triggers skill documents this source under "Read a public feed: propose a
    // source" (crates/bosco/assets/skills/workflow-triggers/SKILL.md): the two change together.
    // Given the documented source, approved with its URL pointed at a loopback feed through the
    // test transport, and a workflow subscribed to its event
    // When one source run fetches the feed
    // Then the event holds the first item's id, label and amount, the workflow runs with it, and
    //   the item's undeclared field is not kept
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_documented_source_shapes_the_feed_into_one_event() {
        let skill = include_str!("../assets/skills/workflow-triggers/SKILL.md");
        let section = &skill[skill
            .find("## Read a public feed: propose a source")
            .expect("the skill documents sources")..];
        let start = section
            .find("```json\n")
            .expect("the section holds a definition")
            + 8;
        let end = start + section[start..].find("```").expect("the definition ends");
        let documented: Value =
            serde_json::from_str(&section[start..end]).expect("documented JSON parses");
        assert_eq!(documented["kind"], "source");
        let dir = tempfile::tempdir().unwrap();
        let engine = open_engine(&dir.path().join("engine.db"));
        async fn prices() -> AxumResponse {
            json_response(
                StatusCode::OK,
                &json!({"items": [
                    {"id": "p-7", "label": "Lampe", "amount": 12.5, "seller": "private"},
                    {"id": "p-6", "label": "Table", "amount": 40}
                ]}),
            )
        }
        let addr = serve_loopback(Router::new().route("/prix.json", get(prices))).await;
        approve_source(&engine, &documented).await;
        let workflow = json!({
            "lang": 1, "kind": "workflow", "id": "lecteur", "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": "source.prix@1"}],
            "limits": {"allowance_s": 60},
            "outputs": {"label": {"type": "string"}},
            "steps": [{"id": "read", "output": {"label": "event.payload.label"}}]
        });
        let Proposal::Proposed { proposal, .. } = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap()
        else {
            panic!("the subscribed workflow was refused");
        };
        engine
            .accept_definition(&proposal, Vec::new())
            .await
            .unwrap()
            .unwrap();
        let run = run_source_once(&engine, "source.prix", None, loopback_fetch(addr))
            .await
            .unwrap();
        assert!(matches!(run, SourceRun::Admitted { .. }), "{run:?}");
        assert_eq!(engine.drive_source_runs("source.prix").await.unwrap(), 1);
        let runs = engine.runs(&RunQuery::default()).unwrap().items;
        assert_eq!(runs.len(), 1);
        let detail = engine.run(&runs[0].id).unwrap().unwrap();
        assert_eq!(detail.outputs[0].value, json!("Lampe"));
        let stored = serde_json::to_string(&detail).unwrap();
        assert!(!stored.contains("private"), "{stored}");
    }

    // Given a source workflow definition
    // When it is proposed through the workflow entry instead of the source entry
    // Then the workflow entry refuses it as an unsupported kind and stores nothing
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workflow_entry_refuses_a_source() {
        let d = tempfile::tempdir().unwrap();
        let engine = open_engine(&d.path().join("e.db"));
        let doc = source_definition("news", "https://example.org/news", "source['body']");
        match engine
            .propose_workflow(serde_json::to_vec(&doc).unwrap())
            .await
            .unwrap()
        {
            Proposal::Invalid(errors) => assert!(
                errors
                    .iter()
                    .any(|error| error.code == "unsupported_kind" && error.path == "/kind"),
                "{errors:?}"
            ),
            other => panic!("workflow entry accepted a source: {other:?}"),
        }
        assert!(engine.open_proposals().unwrap().is_empty());
    }

    // Given a workflow definition
    // When it is proposed through the source entry instead of the workflow entry
    // Then the source entry refuses it as an unsupported kind and stores nothing
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn source_entry_refuses_a_workflow() {
        let d = tempfile::tempdir().unwrap();
        let engine = open_engine(&d.path().join("e.db"));
        let workflow = json!({
            "lang": 1, "kind": "workflow", "id": "lecteur", "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [], "limits": {"allowance_s": 60},
            "outputs": {"ok": {"type": "boolean"}},
            "steps": [{"id": "mark", "output": {"ok": "True"}}]
        });
        match engine
            .propose_source(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap()
        {
            Proposal::Invalid(errors) => assert!(
                errors
                    .iter()
                    .any(|error| error.code == "unsupported_kind" && error.path == "/kind"),
                "{errors:?}"
            ),
            other => panic!("source entry accepted a workflow: {other:?}"),
        }
        assert!(engine.open_proposals().unwrap().is_empty());
    }

    // Given a program result whose nested object fields include an undeclared property
    // When it is projected onto the declared payload schema
    // Then the nested undeclared field is dropped and a missing required nested field fails
    #[test]
    fn nested_projection_drops_undeclared_fields() {
        let schema = json!({
            "type": "object",
            "properties": {
                "rows": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {"k": {"type": "string"}},
                        "required": ["k"]
                    }
                }
            },
            "required": ["rows"]
        });
        assert_eq!(
            project_payload(&json!({"rows": [{"k": "x", "extra": 1}]}), &schema),
            Some(json!({"rows": [{"k": "x"}]}))
        );
        assert_eq!(project_payload(&json!({"rows": [{}]}), &schema), None);
    }
}
