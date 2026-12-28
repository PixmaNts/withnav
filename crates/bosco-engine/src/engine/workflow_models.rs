//! The models approved workflows run on: which workflows name one, and new versions of them on
//! another. The catalogue and the roles are the host's; the engine asks it only for the decision
//! model of a new version.

use bosco_core::api::admin::ReplacementExclusion;
use bosco_core::definitions::{DEFAULT_DECISION_MODEL, set_decide_models};

use super::{Engine, EngineError, Proposal};

impl Engine {
    /// The model a new workflow version's `decide` step without one runs on.
    pub(crate) fn workflow_decision_model(&self) -> String {
        self.models()
            .and_then(|models| models.decision_model())
            .unwrap_or_else(|| DEFAULT_DECISION_MODEL.to_owned())
    }

    /// Every model a version that may still run names, as `(workflow, alias)`.
    pub fn workflow_models(&self) -> Result<Vec<(String, String)>, EngineError> {
        Ok(self.store.workflows_needing_models()?)
    }

    /// The workflows that would be proposed anew without `from`, and those left on it, with why.
    pub fn workflows_to_replace(
        &self,
        from: &str,
    ) -> Result<(Vec<String>, Vec<ReplacementExclusion>), EngineError> {
        let now = self.now_ms();
        // A version of the replacement would take the place of what waits, and lose it unsaid.
        let waiting: Vec<String> = self
            .store
            .open_proposals()?
            .into_iter()
            .filter(|proposal| proposal.kind == "workflow")
            .filter_map(|proposal| proposal.target)
            .collect();
        let mut uses = self.store.workflow_model_uses()?;
        uses.retain(|(_, model, _)| model == from);
        uses.dedup_by(|a, b| a.0 == b.0);
        let mut replaceable = Vec::new();
        let mut kept = Vec::new();
        for (workflow, _, instant) in uses {
            let reason = if instant.is_some_and(|instant| instant <= now) {
                "one_shot_past"
            } else if waiting.contains(&workflow) {
                "proposal_waiting"
            } else {
                replaceable.push(workflow);
                continue;
            };
            kept.push(ReplacementExclusion { workflow, reason });
        }
        Ok((replaceable, kept))
    }

    /// Proposes a version of each of `workflows` deciding on `to` instead of `from`. Returns the
    /// proposals made and the workflows whose version was refused.
    pub async fn replace_workflow_model(
        &self,
        from: &str,
        to: &str,
        workflows: &[String],
    ) -> Result<(Vec<String>, Vec<String>), EngineError> {
        let mut proposed = Vec::new();
        let mut refused = Vec::new();
        for id in workflows {
            let Some(mut workflow) = self.workflow_definition(id)? else {
                continue;
            };
            set_decide_models(&mut workflow.definition, |model| {
                (model == from).then(|| to.to_owned())
            });
            let bytes = workflow.definition.to_string().into_bytes();
            match self
                .propose_workflow_replacement(bytes, id.clone(), workflow.version)
                .await
            {
                Ok(Proposal::Proposed { proposal, .. }) => proposed.push(proposal),
                other => {
                    tracing::warn!(
                        workflow = id,
                        failed = other.is_err(),
                        "replacement proposal was not created"
                    );
                    refused.push(id.clone());
                }
            }
        }
        Ok((proposed, refused))
    }
}
