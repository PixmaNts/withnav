//! Local, isolated data for exercising the assistant without a mailbox or model.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use crate::AssistantDirs;
use crate::domain::{
    Activity, Decision, DecisionStatus, DomainStore, Evidence, Handoff, Persona, Reminder,
    ReminderStatus, Suggestion, SuggestionStatus, WorkItem, Workflow, WorkflowRun, WorkflowVersion,
};
use crate::store::WorkStore;
use anyhow::{Context, bail};
use serde_json::json;
use time::OffsetDateTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dataset {
    Demo,
    WorstCase,
    Empty,
}

/// Attach a late receipt and record its arrival without changing the item's status.
pub fn late_receipt(dirs: &AssistantDirs, item_id: &str, now: i64) -> anyhow::Result<String> {
    dirs.check_apart_from_withnav()?;
    let db = dirs.work_db();
    anyhow::ensure!(db.is_file(), "run seed or serve first");
    let mut store = DomainStore::open(&db)?;
    let item = store.item(item_id)?.context("fixture item not found")?;
    let id = format!("receipt-{}", ulid::Ulid::generate());
    store.add_evidence(
        &Evidence {
            id: id.clone(),
            item_id: item.id.clone(),
            kind: "receipt".into(),
            label: "Receipt".into(),
            reference: "fixture:late-receipt".into(),
            at: now,
        },
        now,
    )?;
    store.add_activity(
        &Activity {
            id: ulid::Ulid::generate().to_string(),
            item_id: Some(item.id),
            persona_id: Some(item.persona_id),
            description: "Receipt arrived and was attached; the item stays done".into(),
            routine: false,
            at: now,
        },
        now,
    )?;
    Ok(id)
}

/// Seed only a fresh assistant home. Failed attempts leave their files in place and cannot be
/// retried over: this prevents a partial seed from overwriting anything subsequently added.
pub fn seed(dirs: &AssistantDirs, dataset: Dataset, now: i64) -> anyhow::Result<()> {
    dirs.check_apart_from_withnav()?;
    let home = dirs
        .data_dir
        .parent()
        .context("data directory has no parent")?;
    if dirs.data_dir != home.join("data")
        || dirs.config_dir != home.join("config")
        || dirs.workspace != dirs.data_dir.join("workspace")
    {
        bail!("fixture requires an isolated assistant home");
    }
    let expiry = now.checked_add(3 * 86_400_000).context("time overflow")?;
    let at = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now) * 1_000_000)?;
    let prior = OffsetDateTime::from_unix_timestamp_nanos(
        i128::from(now.saturating_sub(3_600_000)) * 1_000_000,
    )?;
    let config = dirs.config_dir.join(crate::settings::FILE);
    let db = dirs.work_db();
    // Refuse any pre-existing contents, not just the two known files: a fixture must not point
    // at a real mailbox, or coexist with other assistant configuration or state.
    empty_home(home, &dirs.config_dir, &dirs.data_dir)?;
    empty_dir(&dirs.config_dir, None)?;
    empty_dir(&dirs.data_dir, Some(&dirs.workspace))?;
    empty_dir(&dirs.workspace, None)?;
    dirs.create()?;
    dirs.check_apart_from_withnav()?;
    empty_dir(&dirs.config_dir, None)?;
    empty_dir(&dirs.data_dir, Some(&dirs.workspace))?;
    empty_dir(&dirs.workspace, None)?;

    // Both files are exclusively reserved before SQLite can open either path.
    let mut config_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&config)
        .with_context(|| format!("refusing existing config {}", config.display()))?;
    let db_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&db)
        .with_context(|| format!("refusing existing database {}", db.display()))?;
    drop(db_file);
    let mailbox = dirs.data_dir.join("fixture-mailbox");
    fs::create_dir(&mailbox)?;
    serde_json::to_writer_pretty(
        &mut config_file,
        &json!({
            "mailbox": {"name": "fixture", "dir": mailbox},
            "digest": {"at": "07:30", "utc_offset": "+00:00"},
            "outbox": dirs.data_dir.join("outbox")
        }),
    )?;
    config_file.write_all(b"\n")?;
    drop(config_file);

    let mut work = WorkStore::open(&db)?;
    if dataset == Dataset::Empty {
        return Ok(());
    }
    work.admit("fixture", &[], at)?;
    let family_source = if dataset == Dataset::WorstCase {
        "famille.wisniewska-oberhauser@messagerie-familiale.example"
    } else {
        "family-mailbox"
    };
    work.admit(family_source, &[], prior)?;
    work.source_failed(family_source, "Fixture source unavailable", at)?;
    let mut store = DomainStore::open(&db)?;
    populate(&mut store, dataset == Dataset::WorstCase, now, expiry)?;
    Ok(())
}

fn empty_home(home: &Path, config: &Path, data: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(home) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {
            bail!("not a plain home: {}", home.display())
        }
        Ok(_) => {}
    }
    for entry in fs::read_dir(home)? {
        let path = entry?.path();
        if path != config && path != data {
            bail!("fixture home is not empty: {}", path.display());
        }
    }
    Ok(())
}

fn empty_dir(path: &Path, allowed: Option<&Path>) -> anyhow::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {
            bail!("not a plain directory: {}", path.display());
        }
        Ok(_) => {}
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if allowed != Some(entry.path().as_path()) {
            bail!("fixture home is not empty: {}", entry.path().display());
        }
    }
    Ok(())
}

fn populate(store: &mut DomainStore, worst: bool, now: i64, expiry: i64) -> anyhow::Result<()> {
    let earlier = now.saturating_sub(86_400_000);
    for (id, name, role, topic, may, ask) in [
        (
            "coordinator",
            "Coordinator",
            "Coordinates life admin",
            "General",
            "Organize work",
            "Change permissions",
        ),
        (
            "budget",
            "Budget",
            "Keeps track of bills",
            "Budget",
            "Track invoices",
            "Pay a bill",
        ),
        (
            "ops",
            "Ops",
            "Keeps services healthy",
            "Tech",
            "Check services",
            "Repair a service",
        ),
        (
            "shopper",
            "Shopper",
            "Watches prices",
            "Shopping",
            "Compare offers",
            "Purchase an item",
        ),
    ] {
        store.insert_persona(
            &Persona {
                id: id.into(),
                name: name.into(),
                role: role.into(),
                topic: topic.into(),
                may: vec![may.into()],
                asks_first: vec![ask.into()],
            },
            earlier,
        )?;
    }
    store.insert_workflow(
        &Workflow {
            id: "bill-workflow".into(),
            name: "Track bills".into(),
            persona_id: "budget".into(),
            status: "active".into(),
            current_version: None,
            problem: None,
        },
        earlier,
    )?;
    store.activate_workflow_version(
        &WorkflowVersion {
            id: "bill-workflow-v1".into(),
            workflow_id: "bill-workflow".into(),
            version: 1,
            definition: json!({"trigger":"invoice", "steps":["create", "schedule", "wait"]}),
            definition_text: Some(
                "trigger = \"invoice\"\nsteps = [\"create\", \"schedule\", \"wait\"]".into(),
            ),
            diff: "Initial workflow".into(),
            test_cases: json!([{"input":"invoice", "expected":"create item"}]),
            permission_delta: vec![],
            permissions: Some(vec![]),
            granted: false,
            created_at: earlier,
        },
        earlier,
    )?;
    let bill_title = if worst {
        "Pay the exceptionally long extracurricular school invoice for the Jean-Jaurès elementary school family account"
    } else {
        "Pay the school bill"
    };
    let next_actor = if worst {
        "Mutuelle d'Assurance des Instituteurs et Professeurs de France (insurer)"
    } else {
        "ops"
    };
    let items = [
        WorkItem { id: "bill".into(), title: bill_title.into(), kind: Some("bill".into()), status: "open".into(), persona_id: "budget".into(), next_actor: "owner".into(), waiting_for: "Payment".into(), why: "The invoice is due soon".into(), due_at: Some(expiry), facts: json!({"amount": if worst { 1249.50 } else { 82.50 }, "currency":"EUR", "payee":"School", "reference":"FAC-2026-11"}), workflow_id: Some("bill-workflow".into()), created_at: earlier },
        WorkItem { id: "incident".into(), title: "Photo sync needs attention".into(), kind: Some("incident".into()), status: "open".into(), persona_id: "ops".into(), next_actor: next_actor.into(), waiting_for: "Repair approval".into(), why: "Photo sync has stopped".into(), due_at: None, facts: json!({"service":"photo sync", "impact":"new photos are not syncing", "repair":"restart service", "risk":"brief interruption"}), workflow_id: None, created_at: earlier },
        WorkItem { id: "watch".into(), title: if worst { "Watch the exceptionally long titanium touring bicycle model with an extraordinarily long manufacturer name" } else { "Watch for a bike offer" }.into(), kind: Some("watch".into()), status: "watching".into(), persona_id: "shopper".into(), next_actor: "shopper".into(), waiting_for: "Price checks".into(), why: "Watch continues after offers expire".into(), due_at: None, facts: json!({"target_price": 500, "currency":"EUR", "shops":["Example Bikes"], "checks":[{"price": 475, "at": now}]}), workflow_id: None, created_at: earlier },
        WorkItem { id: "closed".into(), title: "Book swimming lessons".into(), kind: Some("appointment".into()), status: "open".into(), persona_id: "coordinator".into(), next_actor: "coordinator".into(), waiting_for: "Confirmation".into(), why: "Lessons were requested".into(), due_at: None, facts: json!({"confirmed": true}), workflow_id: None, created_at: earlier },
    ];
    for item in &items {
        store.insert_item(item, earlier)?;
    }
    store.complete_item("closed", "done", now.saturating_sub(60_000))?;
    for (id, item, kind, label, reference) in [
        (
            "invoice",
            "bill",
            "pdf",
            "Invoice",
            if worst {
                "Facture_Periscolaire_Novembre_2026_FAC-2026-11-PERI-000412_JEAN-JAURES_ELEMENTAIRE_definitif(1).pdf"
            } else {
                "school-invoice.pdf"
            },
        ),
        (
            "diagnostics",
            "incident",
            "log",
            "Service diagnostics",
            "fixture:photo-sync",
        ),
        (
            "offer",
            "watch",
            "product",
            "Bike offer",
            "fixture:bike-offer",
        ),
    ] {
        store.add_evidence(
            &Evidence {
                id: id.into(),
                item_id: item.into(),
                kind: kind.into(),
                label: label.into(),
                reference: reference.into(),
                at: earlier,
            },
            earlier,
        )?;
    }
    for (id, item, persona, kind, title, context, evidence, options) in [
        (
            "pay-bill",
            "bill",
            "budget",
            "question",
            bill_title,
            "Review the invoice before paying.",
            "invoice",
            vec!["Review", "Not now"],
        ),
        (
            "repair",
            "incident",
            "ops",
            "approval",
            "Approve the photo sync repair?",
            "Restarting the service may briefly interrupt sync.",
            "diagnostics",
            vec!["Approve", "Not now"],
        ),
    ] {
        store.insert_decision(
            &Decision {
                id: id.into(),
                item_id: item.into(),
                persona_id: persona.into(),
                kind: kind.into(),
                title: title.into(),
                context: context.into(),
                evidence_refs: vec![evidence.into()],
                options: options.into_iter().map(String::from).collect(),
                status: DecisionStatus::Pending,
                answer: None,
                answered_via: None,
                answered_at: None,
                withdrawn_reason: None,
                withdrawn_at: None,
                closed_at: None,
                created_at: earlier,
            },
            earlier,
        )?;
    }
    store.insert_suggestion(
        &Suggestion {
            id: "bike-offer".into(),
            item_id: "watch".into(),
            title: "A bike is below your target price".into(),
            context: "The watch continues if this offer expires.".into(),
            expires_at: expiry,
            status: SuggestionStatus::Active,
            closed_at: None,
            created_at: now,
        },
        now,
    )?;
    store.insert_reminder(
        &Reminder {
            id: "bill-reminder".into(),
            item_id: "bill".into(),
            due_at: expiry,
            status: ReminderStatus::Pending,
            message: "School bill is due".into(),
            fired_at: None,
        },
        now,
    )?;
    store.add_handoff(
        &Handoff {
            id: "bill-handoff".into(),
            item_id: "bill".into(),
            actor: "budget".into(),
            description: "Reviewed the invoice and asked the owner".into(),
            at: earlier,
        },
        earlier,
    )?;
    store.insert_run(
        &WorkflowRun {
            id: "bill-run".into(),
            workflow_id: "bill-workflow".into(),
            version: 1,
            status: "waiting".into(),
            path: json!(["invoice", "create", "schedule", "wait"]),
            item_id: Some("bill".into()),
            created_item_id: Some("bill".into()),
            changed_item_id: None,
            started_at: earlier,
            finished_at: None,
        },
        earlier,
    )?;
    for (id, item, persona, description, routine) in [
        (
            "invoice-activity",
            Some("bill"),
            Some("budget"),
            "Invoice reviewed",
            false,
        ),
        (
            "backup-check",
            None,
            Some("ops"),
            "Backup check passed",
            true,
        ),
    ] {
        store.add_activity(
            &Activity {
                id: id.into(),
                item_id: item.map(String::from),
                persona_id: persona.map(String::from),
                description: description.into(),
                routine,
                at: now,
            },
            now,
        )?;
    }
    Ok(())
}
