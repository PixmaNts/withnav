//! Explicit owner setup for the fixed invoice workflow.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{InvoiceDefinition, OwnerGrant, definition, mandate};
use crate::domain::{self, DomainStore, Error, Workflow, WorkflowVersion};

const ID: &str = "invoice-tracking";
const PROPOSAL: &str = "invoice-tracking-v1-two-day";

fn permissions() -> Vec<String> {
    mandate::Effect::ALL
        .iter()
        .map(|e| e.permission().to_owned())
        .collect()
}

/// The exact capabilities and fixed definition that will be granted by setup.
pub(crate) fn review() -> Value {
    json!({"proposal": PROPOSAL, "workflow_id": ID, "persona_id": "budget", "remind_before_days": 2,
        "version_permissions": permissions(), "standing_mandate": permissions(), "payment_execution": false,
        "mail_scope": "All previously admitted mail and future mail are eligible."})
}

/// Creates the immutable version, typed mandate, owner grant and active pointer atomically.
pub(crate) fn activate(
    store: &mut DomainStore,
    owner: &OwnerGrant,
    proposal: &str,
    version_permissions: &[String],
    standing_mandate: &[String],
    now: i64,
) -> domain::Result<Workflow> {
    let requested: BTreeSet<_> = version_permissions.iter().cloned().collect();
    let requested_mandate: BTreeSet<_> = standing_mandate.iter().cloned().collect();
    let allowed = permissions();
    if proposal != PROPOSAL
        || requested.len() != version_permissions.len()
        || requested_mandate.len() != standing_mandate.len()
        || requested != allowed.iter().cloned().collect()
        || requested_mandate != requested
    {
        return Err(Error::Invalid(
            "confirm the exact displayed invoice permissions".into(),
        ));
    }
    store.transact(|tx| {
        if domain::get::<Workflow>(tx, "workflow", ID)?.is_some() {
            return Err(Error::Stale("invoice workflow already exists".into()));
        }
        crate::ask::ensure_persona(tx, crate::personas::Persona::Budget, now)?;
        let workflow = Workflow { id: ID.into(), name: "Invoice tracking".into(),
            persona_id: "budget".into(), status: "active".into(), current_version: None, problem: None };
        domain::insert(tx, "workflow", ID, None, &workflow, now)?;
        let text = "runtime = \"invoice-tracking\"\nschema = 1\nremind_before_ms = 172800000\nsteps = [\"extract\", \"create_item\", \"attach_evidence\", \"schedule_reminder\", \"wait_paid\"]\n";
        let version = WorkflowVersion { id: ulid::Ulid::generate().to_string(), workflow_id: ID.into(), version: 1,
            definition: json!({"runtime":definition::RUNTIME_ID,"schema":1,"remind_before_ms":172800000,"steps":definition::SUPPORTED_STEPS}),
            definition_text: Some(text.into()), diff: "Initial invoice workflow".into(), test_cases: json!([]),
            permission_delta: allowed.clone(), permissions: Some(allowed.clone()), granted: true, created_at: now };
        InvoiceDefinition::parse(&version).map_err(|_| Error::Invalid("invalid invoice definition".into()))?;
        domain::insert(tx, "workflow_version", &version.id, Some(ID), &version, now)?;
        let mandate = mandate::StandingMandate { persona_id: "budget".into(), effects: mandate::Effect::ALL.into_iter().collect() };
        // Do not replace an existing mandate: its owner may have deliberately restricted it.
        if domain::get::<mandate::MandateRecord>(tx, mandate::MANDATE_KIND, "budget")?.is_some() {
            return Err(Error::Stale("Budget already has a mandate; review it before setup".into()));
        }
        mandate::set_mandate_in(tx, owner, &mandate, now)?;
        mandate::grant_version_in(tx, owner, ID, 1, requested, now)?;
        let (mut active, rev): (Workflow, _) = domain::get_required(tx, "workflow", ID)?;
        active.current_version = Some(1);
        domain::update(tx, "workflow", ID, rev, &active, "workflow.activated", now)?;
        Ok(active)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{InvoiceRuntime, SystemClock, api::NoExtraction};

    #[test]
    fn approved_setup_persists_exact_authority_and_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.db");
        let mut store = DomainStore::open(&path).unwrap();
        let owner = OwnerGrant::authenticated("web").unwrap();
        let effects = permissions();
        assert!(activate(&mut store, &owner, PROPOSAL, &effects, &[], 1).is_err());
        assert!(store.workflows().unwrap().is_empty());
        activate(&mut store, &owner, PROPOSAL, &effects, &effects, 2).unwrap();
        drop(store);
        let mut runtime = InvoiceRuntime::open(&path, ID, SystemClock, NoExtraction).unwrap();
        assert!(runtime.admission().unwrap().is_ok());
        assert!(activate(runtime.store_mut(), &owner, PROPOSAL, &effects, &effects, 3).is_err());
        assert!(runtime.admission().unwrap().is_ok());
    }

    #[test]
    fn edited_version_is_the_one_runtime_admits_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.db");
        let mut store = DomainStore::open(&path).unwrap();
        let owner = OwnerGrant::authenticated("web").unwrap();
        let effects = permissions();
        activate(&mut store, &owner, PROPOSAL, &effects, &effects, 1).unwrap();
        let edit = super::super::edit::start(&mut store, ID, "remind-before-4", 2).unwrap();
        let edit_id = edit.view()["id"].as_str().unwrap().to_owned();
        super::super::edit::clarify(&mut store, &edit_id, "new-invoices", 3).unwrap();
        super::super::edit::activate(&mut store, &edit_id, &owner, false, 4).unwrap();
        assert_eq!(store.workflows().unwrap()[0].current_version, Some(2));
        drop(store);
        let mut runtime = InvoiceRuntime::open(&path, ID, SystemClock, NoExtraction).unwrap();
        assert!(runtime.admission().unwrap().is_ok());
        let versions = runtime.store().workflow_versions(ID).unwrap();
        assert!(
            mandate::version_granted(
                runtime.store().connection(),
                ID,
                2,
                versions[1].permissions.as_ref().unwrap()
            )
            .unwrap()
        );
    }
}
