//! Durable review and owner-only activation for the fixed invoice runtime.

mod replay;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{InvoiceDefinition, OwnerGrant, authoring, mandate};
use crate::domain::{
    DomainStore, Error, Result, Workflow, WorkflowVersion, get_required, insert, list, timeline,
    update,
};

const EDIT: &str = "workflow_edit";
pub(super) const DAY: i64 = 86_400_000;
const EFFECT: &str =
    "Existing bills and reminders stay unchanged. New invoice runs use this version.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Clarify,
    Review,
    Active,
    Reverted,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Edit {
    id: String,
    base: Workflow,
    request: String,
    phase: Phase,
    messages: Vec<Value>,
    proposal: Option<Value>,
    done: Option<Value>,
    candidate: Option<WorkflowVersion>,
    lead_ms: Option<i64>,
    closed: bool,
}

impl Edit {
    pub(crate) fn view(&self) -> Value {
        json!({"id":self.id,"workflow_id":self.base.id,"request":self.request,"phase":self.phase,
            "messages":self.messages,"proposal":self.proposal,"done":self.done})
    }
}

fn owner_message(text: &str) -> Value {
    json!({"actor":{"kind":"owner"},"text":text})
}
fn coordinator(text: &str) -> Value {
    json!({"actor":{"kind":"persona","id":"coord"},"text":text})
}

pub(super) fn workflow(conn: &Connection, id: &str) -> Result<Workflow> {
    get_required::<Workflow>(conn, "workflow", id).map(|(w, _)| w)
}

pub(super) fn active_version<'a>(
    workflow: &Workflow,
    versions: &'a [WorkflowVersion],
) -> Option<&'a WorkflowVersion> {
    versions
        .iter()
        .find(|v| Some(v.version) == workflow.current_version)
}

fn base_version<'a>(
    workflow: &Workflow,
    versions: &'a [WorkflowVersion],
) -> Result<(&'a WorkflowVersion, InvoiceDefinition)> {
    let version = active_version(workflow, versions)
        .filter(|_| workflow.status == "active")
        .ok_or_else(|| Error::Invalid("only an active invoice workflow can be edited".into()))?;
    let (definition, _) = InvoiceDefinition::parse(version)
        .map_err(|_| Error::Invalid("only the fixed invoice definition can be edited".into()))?;
    Ok((version, definition))
}

fn versions(conn: &Connection, id: &str) -> Result<Vec<WorkflowVersion>> {
    list(conn, "workflow_version", Some(id))
}

pub(crate) fn suggestions(store: &DomainStore, id: &str) -> Result<Value> {
    let w = workflow(store.connection(), id)?;
    let versions = versions(store.connection(), id)?;
    let Ok((_, definition)) = base_version(&w, &versions) else {
        return Ok(
            json!({"lead":"This workflow is not editable. Only the active invoice runtime supports drafting.","items":[]}),
        );
    };
    let items: Vec<_> = [1, 2, 4, 7].into_iter().map(|days| json!({
        "id":format!("remind-before-{days}"),"label":format!("Remind me {days} {} before the due date", if days == 1 {"day"} else {"days"}),
        "active":definition.remind_before_ms == days * DAY
    })).collect();
    Ok(json!({"lead":"Change when the invoice reminder is scheduled:","items":items}))
}

fn latest(conn: &Connection, id: &str) -> Result<Option<Edit>> {
    // Row order, not wall clock order, is stable even across restarts/clock corrections.
    let body: Option<String> = conn.query_row(
        "SELECT body FROM assistant_domain_entities WHERE kind=?1 AND parent_id=?2 ORDER BY rowid DESC LIMIT 1",
        (EDIT, id), |row| row.get(0),
    ).optional()?;
    Ok(body
        .map(|body| serde_json::from_str::<Edit>(&body))
        .transpose()?
        .filter(|e| !e.closed))
}

pub(crate) fn current(store: &DomainStore, id: &str) -> Result<Option<Edit>> {
    workflow(store.connection(), id)?;
    latest(store.connection(), id)
}

fn checked_days(days: i64) -> Option<i64> {
    (0..=60).contains(&days).then(|| days * DAY)
}

/// Only full, unambiguous requests in the supported grammar. Never infer a permission or
/// quietly accept the reminder clause of a larger request.
fn request_lead(text: &str, current: i64) -> Option<i64> {
    let text = text.trim_end_matches('.').to_ascii_lowercase();
    if let Some(days) = text.strip_prefix("remind-before-") {
        return checked_days(days.parse().ok()?);
    }
    let words: Vec<_> = text.split_whitespace().collect();
    match words.as_slice() {
        ["remind", "me", days, unit @ ("day" | "days"), rest @ ..] => {
            let days = match *days {
                "one" => 1,
                "two" => 2,
                "three" => 3,
                "four" => 4,
                "seven" => 7,
                other => other.parse().ok()?,
            };
            if (days == 1) != (*unit == "day") {
                return None;
            }
            let lead = checked_days(days)?;
            match rest {
                ["before", "the", "due", "date"] => Some(lead),
                ["earlier"] if current + lead <= 60 * DAY => Some(current + lead),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn start(store: &mut DomainStore, id: &str, request: &str, now: i64) -> Result<Edit> {
    let request = request.trim();
    if request.is_empty() || request.len() > 1024 || request.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "edit request must be 1–1024 bytes of text".into(),
        ));
    }
    store.transact(|tx| {
        let base = workflow(tx, id)?;
        let versions = versions(tx, id)?;
        let (version, definition) = base_version(&base, &versions)?;
        let lead_ms = request_lead(request, definition.remind_before_ms).filter(|lead| *lead != definition.remind_before_ms);
        let mut response = if let Some(lead) = lead_ms {
            let mut message = coordinator(&format!("Use a reminder lead of {} for every new invoice in this workflow? {EFFECT}", lead_label(lead)));
            message["options"] = json!([{"id":"new-invoices","label":"Every new invoice","sub":"Keep already-open work and pending reminders as they are"}]);
            message
        } else {
            coordinator("I can only change the reminder lead for new invoices in this workflow (0–60 whole days). Try: “Remind me 4 days before the due date.” I haven’t drafted or activated a change.")
        };
        let shown = lead_ms.and_then(|_| request.strip_prefix("remind-before-")).map_or_else(|| request.to_owned(), |d| format!("Remind me {d} {} before the due date", if d == "1" { "day" } else { "days" }));
        if lead_ms.is_none() && request_lead(request, definition.remind_before_ms) == Some(definition.remind_before_ms) {
            response = coordinator("This workflow already has that reminder lead. Nothing was changed.");
        }
        // A new owner request may replace an unanswered clarification, but cannot silently
        // overwrite a draft already shown for review.
        if let Some(previous) = latest(tx, id)? {
            if previous.phase == Phase::Review && previous.base == base && previous.candidate.as_ref().is_some_and(|v| v.version > version.version) {
                return Err(Error::Stale("discard the current review before drafting another edit".into()));
            }
            close_in(tx, previous, now)?;
        }
        let edit = Edit { id: ulid::Ulid::generate().to_string(), base: base.clone(), request: shown.clone(), phase: Phase::Clarify,
            messages: vec![owner_message(&shown), response], proposal: None, done: None, candidate: None, lead_ms, closed: false };
        insert(tx, EDIT, &edit.id, Some(id), &edit, now)?;
        Ok(edit)
    })
}

fn lead_label(ms: i64) -> String {
    if ms % DAY != 0 {
        return format!("{ms} ms");
    }
    let days = ms / DAY;
    format!("{days} {}", if days == 1 { "day" } else { "days" })
}

fn close_in(tx: &Transaction<'_>, mut edit: Edit, now: i64) -> Result<()> {
    let (_, rev) = get_required::<Edit>(tx, EDIT, &edit.id)?;
    edit.closed = true;
    update(tx, EDIT, &edit.id, rev, &edit, "workflow_edit.closed", now)
}

pub(crate) fn discard(store: &mut DomainStore, id: &str, now: i64) -> Result<()> {
    store.transact(|tx| {
        let (edit, _) = get_required::<Edit>(tx, EDIT, id)?;
        if edit.closed {
            return Ok(());
        }
        close_in(tx, edit, now)
    })
}

fn edit_in(tx: &Transaction<'_>, id: &str, phase: Phase) -> Result<(Edit, i64)> {
    let (edit, rev) = get_required::<Edit>(tx, EDIT, id)?;
    if edit.closed || edit.phase != phase || workflow(tx, &edit.base.id)? != edit.base {
        return Err(Error::Stale("the edit or its base workflow changed".into()));
    }
    Ok((edit, rev))
}

pub(crate) fn clarify(
    store: &mut DomainStore,
    id: &str,
    option_id: &str,
    now: i64,
) -> Result<Edit> {
    if option_id != "new-invoices" {
        return Err(Error::Invalid("unknown clarification option".into()));
    }
    store.transact(|tx| {
        let (mut edit, rev) = edit_in(tx, id, Phase::Clarify)?;
        let lead = edit.lead_ms.ok_or_else(|| {
            Error::Invalid("this request has no supported change to clarify".into())
        })?;
        let versions = versions(tx, &edit.base.id)?;
        let (base, _) = base_version(&edit.base, &versions)?;
        let mut value = base.definition.clone();
        value["remind_before_ms"] = json!(lead);
        let text = toml::to_string(&value)
            .map_err(|_| Error::Invalid("could not serialize invoice definition".into()))?;
        review(tx, &mut edit, base, &versions, &text, now)?;
        update(tx, EDIT, id, rev, &edit, "workflow_edit.reviewed", now)?;
        Ok(edit)
    })
}

/// Constrained draft ingress for a model, not an owner approval surface.
pub(crate) fn draft_toml(
    store: &mut DomainStore,
    id: &str,
    request: &str,
    text: &str,
    now: i64,
) -> Result<Edit> {
    if request.trim().is_empty() || request.len() > 1024 || request.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "draft rationale must be 1–1024 bytes of text".into(),
        ));
    }
    store.transact(|tx| {
        let base = workflow(tx, id)?;
        if latest(tx, id)?.is_some() {
            return Err(Error::Stale(
                "close the current edit before drafting another".into(),
            ));
        }
        let versions = versions(tx, id)?;
        let (version, _) = base_version(&base, &versions)?;
        let mut edit = Edit {
            id: ulid::Ulid::generate().to_string(),
            base: base.clone(),
            request: request.into(),
            phase: Phase::Clarify,
            messages: vec![coordinator(request)],
            proposal: None,
            done: None,
            candidate: None,
            lead_ms: None,
            closed: false,
        };
        review(tx, &mut edit, version, &versions, text, now)?;
        insert(tx, EDIT, &edit.id, Some(id), &edit, now)?;
        Ok(edit)
    })
}

fn delta(tx: &Transaction<'_>, base: &WorkflowVersion, proposed: &[String]) -> Result<Vec<String>> {
    let previous = base.permissions.as_deref().unwrap_or_default();
    let authorized = mandate::version_granted(tx, &base.workflow_id, base.version, previous)?;
    Ok(proposed
        .iter()
        .filter(|p| !authorized || !previous.contains(p))
        .cloned()
        .collect())
}

fn permissions() -> Vec<String> {
    super::Effect::ALL
        .into_iter()
        .map(|e| e.permission().into())
        .collect()
}

fn review(
    tx: &Transaction<'_>,
    edit: &mut Edit,
    base: &WorkflowVersion,
    versions: &[WorkflowVersion],
    text: &str,
    now: i64,
) -> Result<()> {
    if text.len() > 4096 {
        return Err(Error::Invalid("invoice TOML exceeds 4096 bytes".into()));
    }
    let permissions = permissions();
    let inspection = authoring::inspect(text, None, &permissions);
    if inspection.contract_state != authoring::State::Passed {
        return Err(Error::Invalid(
            inspection
                .parse_error
                .or(inspection.contract_error)
                .unwrap_or_else(|| "unsupported invoice definition".into()),
        ));
    }
    let definition = inspection
        .definition
        .ok_or_else(|| Error::Invalid("no parsed definition".into()))?;
    let permission_delta = delta(tx, base, &permissions)?;
    if definition == base.definition && permission_delta.is_empty() {
        return Err(Error::Invalid(
            "the proposed reminder lead and permissions are unchanged".into(),
        ));
    }
    let next = next_version(versions)?;
    let diff = review_diff(base, text, &permissions, &permission_delta);
    let mut candidate = WorkflowVersion {
        id: format!("{}-v{next}", edit.base.id),
        workflow_id: edit.base.id.clone(),
        version: next,
        definition,
        definition_text: Some(text.into()),
        diff: diff
            .iter()
            .map(|l| format!("{}{}\n", l.sign, l.text))
            .collect(),
        test_cases: Value::Null,
        permission_delta: permission_delta.clone(),
        permissions: Some(permissions.clone()),
        granted: false,
        created_at: now,
    };
    let tests = replay::run(tx, &edit.base, base, &candidate)?;
    let all_pass = tests.iter().all(|t| t.pass);
    candidate.test_cases = serde_json::to_value(&tests)?;
    let new_permissions = !permission_delta.is_empty();
    edit.phase = Phase::Review;
    edit.messages.push(coordinator(if all_pass {
        "The sandbox checks passed. Nothing is active yet."
    } else {
        "A sandbox check failed. This draft cannot be activated."
    }));
    let mandate = mandate::load_mandate(tx, &edit.base.persona_id)?;
    let can_create = mandate.effects.contains(&super::Effect::CreateItem);
    let banner = if new_permissions {
        "The previous version has no recorded grant for some of these local effects. Granting them here never changes the persona’s standing mandate."
    } else {
        "Same authorized effects. This changes only when a new invoice reminder is scheduled."
    };
    let banner = if can_create {
        banner.into()
    } else {
        format!(
            "{banner} The persona currently lacks the standing mandate to create items, so it cannot track new invoices yet."
        )
    };
    edit.proposal = Some(json!({
        "classification":if new_permissions {"new_permission"} else {"ordinary"},
        "banner_title":if new_permissions {"Permission grant required"} else {"Ordinary change"},"banner_text":banner,
        "from_version":format!("v{}", base.version),"to_version":format!("v{next}"),"file":format!("workflows/{}.toml", edit.base.id),
        "diff":diff,"tests":tests,"effect":EFFECT,"permission_delta":permission_delta,
        "grant_label":new_permissions.then_some("Grant this invoice version the listed local effects"),"irreversible":false
    }));
    edit.candidate = Some(candidate);
    Ok(())
}

fn next_version(versions: &[WorkflowVersion]) -> Result<i64> {
    versions
        .iter()
        .map(|v| v.version)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| Error::Invalid("workflow version limit reached".into()))
}

#[derive(Serialize)]
struct DiffLine<'a> {
    sign: char,
    text: &'a str,
}

fn review_diff<'a>(
    base: &'a WorkflowVersion,
    text: &'a str,
    permissions: &'a [String],
    delta: &[String],
) -> Vec<DiffLine<'a>> {
    let previous = base.definition_text.as_deref().unwrap_or_default();
    let mut old = previous.lines().peekable();
    let mut new = text.lines().peekable();
    let mut diff = Vec::new();
    // Retain shared context; this small fixed TOML does not need a general diff engine.
    while let (Some(a), Some(b)) = (old.peek(), new.peek()) {
        if a == b {
            diff.push(DiffLine {
                sign: ' ',
                text: old.next().unwrap_or_default(),
            });
            new.next();
        } else {
            break;
        }
    }
    let old: Vec<_> = old.collect();
    let new: Vec<_> = new.collect();
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    diff.extend(
        old[..old.len() - suffix]
            .iter()
            .map(|text| DiffLine { sign: '-', text }),
    );
    diff.extend(
        new[..new.len() - suffix]
            .iter()
            .map(|text| DiffLine { sign: '+', text }),
    );
    diff.extend(
        new[new.len() - suffix..]
            .iter()
            .map(|text| DiffLine { sign: ' ', text }),
    );
    if !delta.is_empty() {
        diff.push(DiffLine {
            sign: ' ',
            text: "# Version grants (stored separately from runtime TOML)",
        });
        diff.extend(permissions.iter().map(|text| DiffLine {
            sign: if delta.contains(text) { '+' } else { ' ' },
            text,
        }));
    }
    diff
}

pub(crate) fn activate(
    store: &mut DomainStore,
    id: &str,
    owner: &OwnerGrant,
    grant: bool,
    now: i64,
) -> Result<Edit> {
    store.transact(|tx| {
        let (mut edit, rev) = edit_in(tx, id, Phase::Review)?;
        let versions = versions(tx, &edit.base.id)?;
        let (base, _) = base_version(&edit.base, &versions)?;
        let mut candidate = edit
            .candidate
            .clone()
            .ok_or_else(|| Error::Invalid("no reviewed definition".into()))?;
        InvoiceDefinition::parse(&candidate)
            .map_err(|_| Error::Invalid("the reviewed definition is invalid".into()))?;
        if candidate.version != next_version(&versions)? {
            return Err(Error::Stale(
                "a workflow version was added after review".into(),
            ));
        }
        let permissions = permissions();
        if candidate.permissions.as_ref() != Some(&permissions)
            || delta(tx, base, &permissions)? != candidate.permission_delta
        {
            return Err(Error::Stale("the reviewed permission delta changed".into()));
        }
        if !candidate.permission_delta.is_empty() && !grant {
            return Err(Error::Invalid("explicit permission grant required".into()));
        }
        let tests: Vec<replay::Case> = serde_json::from_value(candidate.test_cases.clone())?;
        if tests.is_empty() || tests.iter().any(|t| !t.pass) {
            return Err(Error::Invalid("all replay cases must pass first".into()));
        }

        // The owner-surface command supplies authority. Insert the immutable version and the
        // exact durable grant before switching the pointer, all in one transaction.
        candidate.granted = true;
        candidate.created_at = now;
        let version = candidate.version;
        insert(
            tx,
            "workflow_version",
            &candidate.id,
            Some(&edit.base.id),
            &candidate,
            now,
        )?;
        mandate::grant_version_in(
            tx,
            owner,
            &edit.base.id,
            version,
            BTreeSet::from_iter(permissions),
            now,
        )?;
        let (mut workflow, wrev) = get_required::<Workflow>(tx, "workflow", &edit.base.id)?;
        workflow.current_version = Some(version);
        update(
            tx,
            "workflow",
            &workflow.id,
            wrev,
            &workflow,
            "workflow.activated",
            now,
        )?;
        edit.candidate = Some(candidate);
        edit.phase = Phase::Active;
        edit.proposal = None;
        edit.done =
            Some(json!({"title":format!("{} v{version} is active", workflow.name),"text":EFFECT}));
        update(tx, EDIT, id, rev, &edit, "workflow_edit.activated", now)?;
        timeline(
            tx,
            None,
            None,
            &format!("Owner activated {} v{version}", workflow.name),
            false,
            now,
        )?;
        Ok(edit)
    })
}

pub(crate) fn revert(
    store: &mut DomainStore,
    id: &str,
    _owner: &OwnerGrant,
    now: i64,
) -> Result<Edit> {
    store.transact(|tx| {
        let (mut edit, rev) = get_required::<Edit>(tx, EDIT, id)?;
        let (mut current, wrev) = get_required::<Workflow>(tx, "workflow", &edit.base.id)?;
        let mut expected = edit.base.clone();
        expected.current_version = edit.candidate.as_ref().map(|v| v.version);
        if edit.closed || edit.phase != Phase::Active || current != expected {
            return Err(Error::Stale(
                "this edit is no longer the active change".into(),
            ));
        }
        let versions = versions(tx, &current.id)?;
        let (base, _) = base_version(&edit.base, &versions)?;
        current.current_version = Some(base.version);
        update(
            tx,
            "workflow",
            &current.id,
            wrev,
            &current,
            "workflow.reverted",
            now,
        )?;
        edit.phase = Phase::Reverted;
        let description = format!(
            "Owner restored {} v{}. Already-admitted runs keep their pinned versions.",
            current.name, base.version
        );
        let mut text = "Already-admitted runs keep their pinned versions.".to_owned();
        if !mandate::version_granted(
            tx,
            &current.id,
            base.version,
            base.permissions.as_deref().unwrap_or_default(),
        )? {
            text.push_str(
                " The restored version has no durable owner grant; its effects remain blocked.",
            );
        }
        edit.done = Some(json!({"title":format!("Restored v{}", base.version),"text":text}));
        edit.messages
            .push(coordinator(&format!("Restored v{}. {text}", base.version)));
        update(tx, EDIT, id, rev, &edit, "workflow_edit.reverted", now)?;
        timeline(tx, None, None, &description, false, now)?;
        Ok(edit)
    })
}
