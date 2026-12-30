//! Replacing one model by another wherever it is named: the roles, the personas' definitions, and
//! new versions of the workflows that decide on it, with an undo for ten minutes.

use std::collections::BTreeMap;

use bosco_core::admin::{AgentAssignment, Assignments};
use bosco_core::api::admin::{ReplacementExclusion, ReplacementPreview};
use bosco_core::api::web::Diagnostic;
use serde::Serialize;

use super::{AdminError, HostAdmin, refuse};
use crate::persona_editor::{ModelBatch, PersonaEdits};

const UNDO_WINDOW_MS: i64 = 600_000;

/// What a replacement did, and the token that undoes it.
#[derive(Serialize)]
pub struct Replaced {
    pub revision: String,
    pub changed: bosco_core::api::admin::AdminModelUsage,
    pub proposals: Vec<String>,
    pub not_changed: Vec<ReplacementExclusion>,
    pub undo_token: String,
}

pub(super) struct Undo {
    expires_ms: i64,
    before: Assignments,
    after: Assignments,
    personas: PersonaEdits,
    proposals: Vec<String>,
}

impl HostAdmin {
    /// Checks the owner's choice and reports where `from` is used, writing nothing.
    pub fn preview_replacement(
        &self,
        from: &str,
        to: &str,
        variant: Option<&str>,
    ) -> Result<ReplacementPreview, AdminError> {
        let documents = self.read()?;
        let invalid = |code: &str, path: &str, message: &str| {
            AdminError::Refused(vec![Diagnostic::new(code, path, message)])
        };
        let catalogue = &documents.catalogue;
        let declared = |alias: &str| catalogue.models.iter().find(|model| model.alias() == alias);
        let source = declared(from).ok_or_else(|| {
            invalid(
                "unknown_model",
                "/alias",
                "the source alias is not declared",
            )
        })?;
        let target = declared(to).ok_or_else(|| {
            invalid(
                "unknown_model",
                "/to",
                "the replacement alias is not declared",
            )
        })?;
        if source.api != target.api {
            let message = "the replacement alias must use the same API kind";
            return Err(invalid("wrong_api", "/to", message));
        }
        if !catalogue.serves(target) {
            let message = "the replacement alias or its connection is disabled";
            return Err(invalid("disabled_model", "/to", message));
        }
        refuse(
            replaced(documents.assignments.clone(), from, to, variant).validate_against(catalogue),
        )?;
        let mut usage = self.usage(from)?;
        let (workflows, not_changed) = self.engine.workflows_to_replace(from)?;
        usage.workflows = workflows;
        Ok(ReplacementPreview { usage, not_changed })
    }

    /// Writes the roles and the persona definitions, then proposes the workflows' new versions.
    pub async fn replace(
        &self,
        from: &str,
        to: &str,
        variant: Option<&str>,
        revision: &str,
    ) -> Result<Replaced, AdminError> {
        let mut undos = self.undos.lock().await;
        if self.read()?.revision() != revision {
            return Err(AdminError::Stale);
        }
        if from == to {
            // Nothing would change, yet an undo token and a round of proposals would still be made.
            let message = "the replacement must be another model";
            let refusal = Diagnostic::new("same_model", "/to", message);
            return Err(AdminError::Refused(vec![refusal]));
        }
        let ReplacementPreview {
            mut usage,
            mut not_changed,
        } = self.preview_replacement(from, to, variant)?;
        let batch = self.persona_edits(from, to, None).await.map_err(|error| {
            let refusal = Diagnostic::new("persona_refused", "/personas", error);
            AdminError::Refused(vec![refusal])
        })?;
        let personas = batch
            .as_ref()
            .map_or_else(PersonaEdits::new, |b| b.files.clone());
        let mut before = Assignments::default();
        let mut after = Assignments::default();
        self.edit(Some(revision), |documents| {
            before = documents.assignments.clone();
            after = replaced(before.clone(), from, to, variant);
            documents.assignments = after.clone();
            Ok(())
        })?;
        publish(batch);
        let (proposals, refused) = self
            .engine
            .replace_workflow_model(from, to, &usage.workflows)
            .await?;
        // Listed once, as not changed: the owner reads `changed` as what was proposed.
        usage.workflows.retain(|id| !refused.contains(id));
        not_changed.extend(refused.into_iter().map(|workflow| ReplacementExclusion {
            workflow,
            reason: "proposal_refused",
        }));
        let undo_token = self.keep_undo(
            &mut undos,
            Undo {
                expires_ms: 0,
                before,
                after,
                personas,
                proposals: proposals.clone(),
            },
        )?;
        Ok(Replaced {
            revision: self.read()?.revision(),
            changed: usage,
            proposals,
            not_changed,
            undo_token,
        })
    }

    /// Keeps `undo` for ten minutes under a new token.
    fn keep_undo(
        &self,
        undos: &mut BTreeMap<String, Undo>,
        mut undo: Undo,
    ) -> Result<String, AdminError> {
        let mut token = [0u8; 16];
        getrandom::getrandom(&mut token).map_err(|error| error.to_string())?;
        let token = hex::encode(token);
        let now = self.engine.clock_now_ms()?;
        undos.retain(|_, kept| kept.expires_ms > now);
        undo.expires_ms = now.saturating_add(UNDO_WINDOW_MS);
        undos.insert(token.clone(), undo);
        Ok(token)
    }

    /// Puts back what a replacement changed and withdraws its proposals that still wait. Returns
    /// the revision. The token is spent once the restore is written.
    pub async fn undo_replacement(&self, token: &str) -> Result<String, AdminError> {
        let mut undos = self.undos.lock().await;
        let now = self.engine.clock_now_ms()?;
        undos.retain(|_, undo| undo.expires_ms > now);
        let undo = undos.get(token).ok_or(AdminError::Missing)?;
        let batch = self
            .persona_edits("", "", Some(&undo.personas))
            .await
            .map_err(|error| {
                let refusal = Diagnostic::new("persona_changed", "/personas", error);
                AdminError::Moved(vec![refusal])
            })?;
        self.edit(None, |documents| {
            let moved = restore(&mut documents.assignments, undo);
            if !moved.is_empty() {
                return Err(AdminError::Moved(moved));
            }
            refuse(documents.assignments.validate_against(&documents.catalogue))
        })?;
        publish(batch);
        let spent = undos.remove(token);
        for id in spent.map(|undo| undo.proposals).unwrap_or_default() {
            self.engine.settle_proposal(&id, "withdrawn").await?;
        }
        Ok(self.read()?.revision())
    }
}

/// The documents are written by now: a persona file that could not be is logged, not undone.
fn publish(batch: Option<ModelBatch>) {
    if let Some(Err(error)) = batch.map(ModelBatch::publish) {
        tracing::error!(%error, "saved, but the persona files could not all be written");
    }
}

fn replaced(
    mut assignments: Assignments,
    from: &str,
    to: &str,
    variant: Option<&str>,
) -> Assignments {
    let agents = assignments.agents.values_mut();
    for entry in agents.chain(assignments.layers.values_mut()) {
        if entry.model == from {
            entry.model = to.to_owned();
            entry.variant = variant.map(str::to_owned);
        }
    }
    if assignments.workflow_decision.as_deref() == Some(from) {
        assignments.workflow_decision = Some(to.to_owned());
    }
    assignments
}

/// Puts `current` back where the replacement changed it; returns what was changed again since.
fn restore(current: &mut Assignments, undo: &Undo) -> Vec<Diagnostic> {
    let changed = |path: String| {
        let message = "the assignment changed after replacement";
        Diagnostic::new("assignment_changed", &path, message)
    };
    let mut moved = Vec::new();
    let mut restore_map =
        |name: &str,
         before: &BTreeMap<String, AgentAssignment>,
         after: &BTreeMap<String, AgentAssignment>,
         current: &mut BTreeMap<String, AgentAssignment>| {
            for (key, entry) in before {
                if after.get(key) == Some(entry) {
                    continue;
                }
                if current.get(key) == after.get(key) {
                    current.insert(key.clone(), entry.clone());
                } else {
                    moved.push(changed(format!("/{name}/{key}")));
                }
            }
        };
    let (before, after) = (&undo.before, &undo.after);
    restore_map("agents", &before.agents, &after.agents, &mut current.agents);
    restore_map("layers", &before.layers, &after.layers, &mut current.layers);
    if before.workflow_decision != after.workflow_decision {
        if current.workflow_decision == after.workflow_decision {
            current
                .workflow_decision
                .clone_from(&before.workflow_decision);
        } else {
            moved.push(changed("/workflow_decision".to_owned()));
        }
    }
    moved
}
