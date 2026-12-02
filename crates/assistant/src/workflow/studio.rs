//! Studio projection of the fixed invoice runtime, not a second executable definition.

use rusqlite::Connection;
use serde_json::{Value, json};

use super::{InvoiceDefinition, Outcome, edit, mandate};
use crate::domain::{DomainStore, Result, Workflow, WorkflowVersion};

pub(crate) fn summary(
    conn: &Connection,
    workflow: &Workflow,
    versions: &[WorkflowVersion],
) -> Result<Value> {
    let Some(version) = edit::active_version(workflow, versions) else {
        return Ok(Value::Null);
    };
    let Ok((definition, _)) = InvoiceDefinition::parse(version) else {
        return Ok(Value::Null);
    };
    let permissions = version.permissions.as_deref().unwrap_or_default();
    let allowed = if mandate::version_granted(conn, &workflow.id, version.version, permissions)? {
        let standing = mandate::load_mandate(conn, &workflow.persona_id)?;
        permissions
            .iter()
            .filter(|p| {
                super::Effect::from_permission(p).is_some_and(|e| standing.effects.contains(&e))
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let lead = definition.remind_before_ms;
    let lead = if lead == 0 {
        "At the due date".into()
    } else if lead % edit::DAY == 0 {
        let days = lead / edit::DAY;
        format!(
            "{days} {} before the due date",
            if days == 1 { "day" } else { "days" }
        )
    } else {
        format!("{lead} ms before the due date")
    };
    Ok(
        json!({"trigger":"Observed mail", "has_graph":true, "allowed":allowed,
        "never":["Pay a bill", "Send or delete mail"],
            "steps":[
                {"kind":"event","title":"Observe mail","sub":"The invoice runtime receives a mail observation"},
                {"kind":"flow","title":"Classify the observation","sub":"Invoice, receipt or unrelated", "link":"decision-flow"},
                {"kind":"create","title":"Track a new bill","sub":"Same payee and reference are checked against existing bills"},
                {"kind":"record","title":"Attach mail evidence","sub":"Matching receipts attach without closing the bill"},
                {"kind":"schedule","title":"Schedule a local reminder when a due date is known","sub":lead},
                {"kind":"wait","title":"Wait for payment to be recorded","sub":"The assistant never pays the bill"}
            ]
        }),
    )
}

pub(crate) fn graph(store: &DomainStore, id: &str) -> Result<Value> {
    let conn = store.connection();
    let workflow = edit::workflow(conn, id)?;
    if summary(conn, &workflow, &store.workflow_versions(id)?)?.is_null() {
        return Ok(Value::Null);
    }

    let node = |id: &str, ty: &str, name: &str, body: &str, x: u32, y: u32, ports: &[&str]| json!({"id":id,"type":ty,"name":name,"body":body,"x":x,"y":y,"ports":ports});
    let nodes = vec![
        node(
            "mail",
            "TRIGGER",
            "Mail observed",
            "Stable source and message identity",
            12,
            135,
            &["next"],
        ),
        node(
            "extract",
            "CHOICE",
            "Extract facts",
            "Validated typed extraction; malformed results are rejected",
            217,
            105,
            &["invoice", "receipt", "unrelated"],
        ),
        node(
            "invoice",
            "ACTION",
            "Track or match invoice",
            "Create a bill, attach to an existing bill, or hold a conflict",
            422,
            14,
            &[],
        ),
        node(
            "receipt",
            "ACTION",
            "Match receipt",
            "Attach a clear match or ask the owner when authorized",
            422,
            149,
            &[],
        ),
        node(
            "ignore",
            "ACTION",
            "No workflow effect",
            "Unrelated mail",
            422,
            284,
            &[],
        ),
    ];
    let wires = json!([
        {"from":"mail","port":0,"to":"extract"},
        {"from":"extract","port":0,"to":"invoice"},
        {"from":"extract","port":1,"to":"receipt"},
        {"from":"extract","port":2,"to":"ignore"}
    ]);
    let mut stmt = conn.prepare(
        "SELECT seq, data FROM assistant_domain_events
        WHERE kind='workflow_observation.created' AND json_extract(data,'$.workflow_id')=?1
        ORDER BY seq DESC LIMIT 10",
    )?;
    let rows = stmt.query_map([id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    #[derive(serde::Deserialize)]
    struct Observation {
        outcome: Outcome,
    }
    let mut samples = Vec::new();
    for row in rows {
        let (seq, body) = row?;
        let observation: Observation = serde_json::from_str(&body)?;
        let (port, target, kind, result, run) = match observation.outcome {
            Outcome::InvoiceTracked {
                run_id,
                version,
                denied,
                ..
            } => (
                0,
                "invoice",
                "Invoice",
                if denied.is_empty() {
                    "Bill tracked"
                } else {
                    "Bill tracked; some effects refused"
                },
                Some((run_id, version)),
            ),
            Outcome::InvoiceRepeated { .. } => (
                0,
                "invoice",
                "Invoice",
                "Evidence attached to existing bill",
                None,
            ),
            Outcome::InvoiceConflict { decision_id, .. } => (
                0,
                "invoice",
                "Invoice",
                if decision_id.is_some() {
                    "Conflict: asked the owner"
                } else {
                    "Conflict: no effect"
                },
                None,
            ),
            Outcome::ReceiptAttached { .. } => (1, "receipt", "Receipt", "Evidence attached", None),
            Outcome::ReceiptAmbiguous { .. } | Outcome::ReceiptHeld { .. } => {
                (1, "receipt", "Receipt", "Asked the owner", None)
            }
            Outcome::ReceiptUnmatched => (1, "receipt", "Receipt", "No matching bill", None),
            Outcome::Ignored => (2, "ignore", "Unrelated", "No workflow effect", None),
            // Neither outcome establishes which extraction branch was taken.
            Outcome::Blocked { .. }
            | Outcome::Unchecked { .. }
            | Outcome::InvoiceReview { .. }
            | Outcome::ReceiptNeedsReview { .. } => {
                continue;
            }
        };
        samples.push(json!({"id":seq.to_string(),"label":format!("{kind} · {result}"),
            "taken":["mail:0>extract",format!("extract:{port}>{target}")],
            "reached":{"mail":"Observed","extract":kind,(target):result},"path":format!("Observed mail › {kind} › {result}"),
            "stats":run.map_or_else(|| "Recorded observation".into(), |(id, version)| format!("Run {id} · v{version}"))
        }));
    }
    Ok(
        json!({"name":"Invoice and receipt routing","intro":"Branches of the fixed invoice runtime. Samples show recorded outcomes, not model scores or a fresh execution.","nodes":nodes,"wires":wires,"samples":samples}),
    )
}
