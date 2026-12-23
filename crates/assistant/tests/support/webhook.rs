//! An approved webhook source and the event it admits.
#![allow(dead_code)]

use assistant_engine::{Engine, Proposal, WebhookProvisioned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A source token as the command mints them: 64 lowercase hex digits.
pub const SOURCE_TOKEN: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn verifier(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

pub fn wake_workflow(id: &str, generation: i64) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "webhook.wake@1", "source": "webhook", "generation": generation}],
        "limits": {"allowance_s": 60},
        "outputs": {"woken": {"type": "boolean"}},
        "steps": [{"id": "mark", "output": {"woken": "True"}}]
    })
}

pub fn event(id: &str) -> String {
    json!({"id": id, "kind": "webhook.wake@1", "occurred": "2026-12-12T22:00:00+01:00", "payload": {}})
        .to_string()
}

/// Provision the source for `workflow` with `token`, then propose and approve that workflow.
pub async fn provision_and_approve(engine: &Engine, workflow: &str, token: &str) {
    assert_eq!(
        engine
            .provision_webhook(workflow, &verifier(token), false)
            .await
            .unwrap(),
        WebhookProvisioned::Provisioned { generation: 1 }
    );
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&wake_workflow(workflow, 1)).unwrap())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    assert!(matches!(
        engine
            .answer_card(
                &card.id,
                &card.binding,
                "approve",
                assistant_engine::cards::Surface::Web
            )
            .await
            .unwrap(),
        assistant_engine::CardAnswered::Answered(_)
    ));
}
