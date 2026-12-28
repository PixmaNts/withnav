//! Who names each model: the roles and layers, the workflow decision model, the personas'
//! definitions and the approved workflows.

use std::collections::BTreeMap;

use bosco_core::admin::{Api, Assignments, Catalogue};
use bosco_core::api::admin::AdminModelUsage;
use bosco_core::api::web::Diagnostic;

/// Each list holds `(alias, who names it)`.
pub(super) struct Uses {
    roles: Vec<(String, String)>,
    personas: Vec<(String, String)>,
    workflows: Vec<(String, String)>,
}

impl Uses {
    pub(super) fn new(
        assignments: &Assignments,
        personas: Vec<(String, String)>,
        workflows: Vec<(String, String)>,
    ) -> Self {
        let agents = assignments.agents.iter();
        let layers = assignments.layers.iter();
        let roles = agents
            .map(|(role, assigned)| (&assigned.model, format!("agents.{role}")))
            .chain(layers.map(|(layer, assigned)| (&assigned.model, format!("layers.{layer}"))))
            .chain(
                assignments
                    .workflow_decision
                    .iter()
                    .map(|model| (model, "workflow_decision".to_owned())),
            )
            .map(|(alias, name)| (alias.clone(), name))
            .collect();
        Self {
            roles,
            personas,
            workflows,
        }
    }

    /// Every name of each alias, as the state lists them.
    pub(super) fn by_alias(self) -> BTreeMap<String, Vec<String>> {
        let personas = self.personas.into_iter();
        let workflows = self.workflows.into_iter();
        let all = self
            .roles
            .into_iter()
            .chain(personas.map(|(alias, persona)| (alias, format!("persona {persona}"))))
            .chain(workflows.map(|(alias, workflow)| (alias, format!("workflow {workflow}"))));
        let mut by_alias: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (alias, name) in all {
            by_alias.entry(alias).or_default().push(name);
        }
        by_alias
    }

    pub(super) fn of(&self, alias: &str, conversations: u64) -> AdminModelUsage {
        let naming = |list: &[(String, String)]| {
            let named = list.iter().filter(|(model, _)| model == alias);
            named.map(|(_, name)| name.clone()).collect()
        };
        AdminModelUsage {
            alias: alias.to_owned(),
            roles: naming(&self.roles),
            personas: naming(&self.personas),
            workflows: naming(&self.workflows),
            conversations,
        }
    }

    /// The models this write would make unusable for something that runs on them: a persona's own
    /// model must stay an enabled `chat` model, an approved workflow's decision model an enabled
    /// `systemone` one. Only a model usable now is protected, so a consumer already broken never
    /// blocks the save that repairs it. The roles are covered by the assignments checks.
    pub(super) fn broken_by(&self, before: &Catalogue, after: &Catalogue) -> Vec<Diagnostic> {
        let breaks =
            |alias: &str, api: Api| before.usable_as(alias, api) && !after.usable_as(alias, api);
        let refused = |alias: &str, message: String| {
            Diagnostic::new("model_in_use", &format!("/models/{alias}"), message)
        };
        let personas = self.personas.iter();
        let personas = personas
            .filter(|(alias, _)| breaks(alias, Api::Chat))
            .map(|(alias, persona)| {
                let message = format!(
                    "persona {persona} runs on {alias}, which must stay an enabled chat model: give \
                     the persona another model in its definition first"
                );
                refused(alias, message)
            });
        let workflows = self.workflows.iter();
        let workflows = workflows
            .filter(|(alias, _)| breaks(alias, Api::SystemOne))
            .map(|(alias, workflow)| {
                let message = format!(
                    "workflow {workflow} names {alias} as its decision model, which must stay an \
                     enabled systemone model: propose a new version on another model first"
                );
                refused(alias, message)
            });
        let mut errors: Vec<Diagnostic> = personas.chain(workflows).collect();
        errors.sort_by(|a, b| (&a.path, &a.message).cmp(&(&b.path, &b.message)));
        errors.dedup();
        errors
    }
}
