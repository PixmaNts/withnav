//! What a restored home does with the runs that were unfinished when its backup was made, seen
//! through the real store and the real `backup` and `restore` commands: the backup is taken while
//! the source home works, the source then goes on, and the copy is started afterwards.

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use assistant::AssistantDirs;
use assistant_api::web::{CardQuery, RunQuery, TaskQuery};
use assistant_engine::cards::Surface;
use assistant_engine::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use assistant_engine::ports::tools::{
    PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest,
};
use assistant_engine::{CardAnswered, Engine, NoteSubmitted, Permit, Proposal, WebhookEvent};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;

const BIN: &str = env!("CARGO_BIN_EXE_assistant");

/// An outside service with one tool, `mail/send`. It records every message it receives; the one
/// named `slow` is answered only once the gate opens.
struct Outside {
    received: Mutex<Vec<String>>,
    gate: Semaphore,
}

impl Outside {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            received: Mutex::default(),
            gate: Semaphore::new(0),
        })
    }

    fn received(&self) -> Vec<String> {
        let mut received = self.received.lock().unwrap().clone();
        received.sort();
        received
    }
}

impl Actuator for Outside {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    fn perform(
        &self,
        _permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        Box::pin(async move {
            let message = request.arguments["message"].as_str().unwrap().to_owned();
            self.received.lock().unwrap().push(message.clone());
            if message == "slow" {
                self.gate.acquire().await.unwrap().forget();
            }
            EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(json!({"ok": true})),
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Outside {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        ((persona, server, name) == ("budget", "mail", "send")).then(ToolDescription::default)
    }
}

fn send_step(message: &str) -> Value {
    json!({"id": "send", "tool": {"server": "mail", "name": "send",
        "arguments": {"message": message},
        "result": {"ok": {"type": "boolean"}}}})
}

fn workflow(id: &str, subscribe: Value, steps: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [subscribe], "limits": {"allowance_s": 60},
        "outputs": {"sent": {"type": "boolean"}}, "steps": steps
    })
}

fn open(home: &Path, clock: &Arc<HandClock>, outside: &Arc<Outside>) -> Engine {
    let dirs = AssistantDirs::under(home).unwrap();
    dirs.create().unwrap();
    let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
    engine.set_personas(["budget"]);
    engine.set_tools(outside.clone());
    engine
}

async fn approve(engine: &Engine, definition: Value) {
    let proposed = engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap();
    let Proposal::Proposed { card, .. } = proposed else {
        panic!("workflow was refused: {proposed:?}");
    };
    assert!(matches!(
        engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap(),
        CardAnswered::Answered(_)
    ));
}

async fn note(engine: &Engine, workflow: &str, text: &str) -> String {
    let submitted = engine
        .run_owner_note(workflow, text, text, None)
        .await
        .unwrap();
    let NoteSubmitted::Started(run) = submitted else {
        panic!("the note was refused");
    };
    run.state.unwrap()
}

/// Approves the card a run waits on.
async fn answer(engine: &Engine) {
    let cards = engine
        .cards(&CardQuery {
            state: Some("pending".into()),
            ..CardQuery::default()
        })
        .unwrap()
        .items;
    assert_eq!(cards.len(), 1);
    engine
        .answer_card(&cards[0].id, &cards[0].binding, "yes", Surface::Web)
        .await
        .unwrap();
}

/// `(workflow, state)` of every run, sorted.
fn states(engine: &Engine) -> Vec<(String, String)> {
    let mut states: Vec<_> = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|run| (run.workflow_id, run.state))
        .collect();
    states.sort();
    states
}

fn pairs(expected: [(&str, &str); 3]) -> Vec<(String, String)> {
    expected
        .map(|(workflow, state)| (workflow.to_owned(), state.to_owned()))
        .to_vec()
}

fn run_bin(command: &mut Command) -> String {
    let output = command.env_remove("ASSISTANT_HOME").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

// Given a home at work, with one run in the middle of an external call, one admitted and still queued and
//   one waiting for the owner's answer, backed up at that moment; the source home then finishes
//   the three, so the outside service received each message once
// When the backup is restored and the copy starts
// Then `restore` counted the three; the call in progress is never sent again (its run stops with
//   an incident); the queued run is run again and ITS CALL IS SENT A SECOND TIME, with nothing
//   asked; the waiting one stays waiting, and its call is sent a second time only once the owner
//   answers the question again
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_home_continues_the_runs_unfinished_in_its_backup() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(HandClock::new(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_800_000),
    ));
    let outside = Outside::new();
    let source_home = root.path().join("source");
    let source = open(&source_home, &clock, &outside);
    let note_event = json!({"event": "owner.note@1"});
    let text = "event.payload.text";
    let output = json!({"id": "out", "output": {"sent": "send.ok"}});
    let direct = json!([send_step(text), output]);
    approve(&source, workflow("direct", note_event.clone(), direct)).await;
    let ask = json!([{"id": "sure", "ask": {
        "context": text, "options": ["yes", "no"],
        "on_answer": {
            "yes": [send_step(text), {"id": "said", "output": {"sent": "send.ok"}}],
            "no": [{"id": "kept", "output": {"sent": "False"}}]
        },
        "on_refused": [{"id": "refused", "output": {"sent": "False"}}]
    }}]);
    approve(&source, workflow("asked", note_event, ask)).await;
    let verifier = "a".repeat(64);
    source
        .provision_webhook("signal", &verifier, false)
        .await
        .unwrap();
    let signal = json!({"event": "webhook.wake@1", "source": "webhook", "generation": 1});
    let steps = json!([send_step("'behind'"), output]);
    approve(&source, workflow("signal", signal, steps)).await;

    assert_eq!(note(&source, "asked", "after the answer").await, "waiting");
    let slow = tokio::spawn({
        let source = source.clone();
        async move { note(&source, "direct", "slow").await }
    });
    while outside.received().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let event = json!({"id": "e-1", "kind": "webhook.wake@1",
        "occurred": "2026-12-12T22:00:00+01:00", "payload": {}});
    let admitted = source
        .admit_webhook(&verifier, event.to_string().as_bytes())
        .await
        .unwrap();
    assert!(matches!(admitted, WebhookEvent::Admitted { .. }));
    let unfinished = pairs([
        ("asked", "waiting"),
        ("direct", "running"),
        ("signal", "queued"),
    ]);
    assert_eq!(states(&source), unfinished);

    let backup = root.path().join("backup");
    run_bin(
        Command::new(BIN)
            .arg("--home")
            .arg(&source_home)
            .arg("backup")
            .arg(&backup),
    );
    outside.gate.add_permits(1);
    slow.await.unwrap();
    source.drain_runs().await.unwrap();
    answer(&source).await;
    source.drain_runs().await.unwrap();
    assert_eq!(
        states(&source),
        pairs([
            ("asked", "succeeded"),
            ("direct", "succeeded"),
            ("signal", "succeeded")
        ])
    );
    assert_eq!(outside.received(), ["after the answer", "behind", "slow"]);
    source.close();

    let restored_home = root.path().join("restored");
    let printed = run_bin(
        Command::new(BIN)
            .arg("restore")
            .arg(&backup)
            .arg("--home")
            .arg(&restored_home),
    );
    let next = printed.split_once("next:").expect("the next steps").1;
    assert!(
        next.contains("3 unfinished workflow run(s)") && next.contains("may continue"),
        "{printed}"
    );

    clock.advance(Duration::from_secs(120));
    let restored = open(&restored_home, &clock, &outside);
    assert_eq!(states(&restored), unfinished);
    restored.drain_at_startup().await.unwrap();
    assert_eq!(
        states(&restored),
        pairs([
            ("asked", "waiting"),
            ("direct", "stopped"),
            ("signal", "succeeded")
        ])
    );
    assert_eq!(
        outside.received(),
        ["after the answer", "behind", "behind", "slow"]
    );
    let incidents = restored
        .tasks(&TaskQuery {
            category: Some("effect_recovery".into()),
            ..TaskQuery::default()
        })
        .unwrap();
    assert_eq!(incidents.items.len(), 1);

    answer(&restored).await;
    restored.drain_runs().await.unwrap();
    assert_eq!(
        outside.received(),
        [
            "after the answer",
            "after the answer",
            "behind",
            "behind",
            "slow"
        ]
    );
    restored.close();
}
