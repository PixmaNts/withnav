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
        let mut named = Vec::new();
        let mut kept: Vec<ReplacementExclusion> = Vec::new();
        for (workflow, model, instant) in self.store.workflow_model_uses()? {
            if model != from {
                continue;
            }
            if instant.is_some_and(|instant| instant <= now) {
                kept.push(ReplacementExclusion {
                    workflow: workflow.clone(),
                    reason: "one_shot_past",
                });
            }
            named.push(workflow);
        }
        // A version of the replacement would take the place of what waits, and lose it unsaid.
        for waiting in self.store.open_proposals()? {
            if waiting.kind == "workflow"
                && let Some(workflow) = waiting.target
                && named.contains(&workflow)
            {
                kept.push(ReplacementExclusion {
                    workflow,
                    reason: "proposal_waiting",
                });
            }
        }
        named.dedup();
        kept.dedup_by(|a, b| a.workflow == b.workflow);
        named.retain(|id| kept.iter().all(|kept| &kept.workflow != id));
        Ok((named, kept))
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
