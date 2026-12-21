use super::*;

pub enum ReplacementWrite {
    Done(Value),
    Admin(AdminWrite),
    Missing,
    Moved(Vec<assistant_api::web::Diagnostic>),
}

pub(in crate::engine) struct ReplacementUndo {
    expires: i64,
    before: Assignments,
    after: Assignments,
    personas: PersonaEdits,
    cards: Vec<String>,
}

fn checked<T>(value: Checked<T>) -> Result<T, EngineError> {
    match value {
        Checked::Ok(value) => Ok(value),
        Checked::Invalid(errors) => Err(EngineError::Invalid(errors)),
    }
}

pub(super) fn replaced(
    mut assignments: Assignments,
    from: &str,
    to: &str,
    variant: Option<&str>,
) -> Assignments {
    for entry in assignments
        .agents
        .values_mut()
        .chain(assignments.layers.values_mut())
    {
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

fn restore_assignments(
    current: &mut Assignments,
    undo: &ReplacementUndo,
) -> Vec<assistant_api::web::Diagnostic> {
    let mut moved = Vec::new();
    for (name, before, after, current) in [
        (
            "agents",
            &undo.before.agents,
            &undo.after.agents,
            &mut current.agents,
        ),
        (
            "layers",
            &undo.before.layers,
            &undo.after.layers,
            &mut current.layers,
        ),
    ] {
        for (key, entry) in before {
            if after.get(key) == Some(entry) {
                continue;
            }
            if current.get(key) == after.get(key) {
                current.insert(key.clone(), entry.clone());
            } else {
                moved.push(diagnostic(
                    "assignment_changed",
                    &format!("/{name}/{key}"),
                    "the assignment changed after replacement",
                ));
            }
        }
    }
    if undo.before.workflow_decision != undo.after.workflow_decision {
        if current.workflow_decision == undo.after.workflow_decision {
            current
                .workflow_decision
                .clone_from(&undo.before.workflow_decision);
        } else {
            moved.push(diagnostic(
                "assignment_changed",
                "/workflow_decision",
                "the assignment changed after replacement",
            ));
        }
    }
    moved
}

fn replace_steps(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::Array(values) => values
            .iter_mut()
            .for_each(|step| replace_steps(step, from, to)),
        Value::Object(object) if object.contains_key("id") => {
            if object.contains_key("decide")
                && object.get("model").and_then(Value::as_str) == Some(from)
            {
                object.insert("model".into(), Value::from(to));
            }
            for key in ["then", "else"] {
                if let Some(block) = object.get_mut(key) {
                    replace_steps(block, from, to);
                }
            }
            for (kind, arm) in [
                ("loop", "do"),
                ("ask", "on_refused"),
                ("find_tasks", "none"),
                ("find_tasks", "one"),
                ("find_tasks", "several"),
            ] {
                if let Some(block) = object.get_mut(kind).and_then(|step| step.get_mut(arm)) {
                    replace_steps(block, from, to);
                }
            }
            for (kind, arm) in [("decide", "answers"), ("ask", "on_answer")] {
                if let Some(branches) = object
                    .get_mut(kind)
                    .and_then(|step| step.get_mut(arm))
                    .and_then(Value::as_object_mut)
                {
                    for block in branches.values_mut() {
                        replace_steps(block, from, to);
                    }
                }
            }
        }
        _ => {}
    }
}

impl Engine {
    pub async fn replace_model(
        &self,
        from: &str,
        to: &str,
        variant: Option<&str>,
        revision: u64,
    ) -> Result<ReplacementWrite, EngineError> {
        let mut undos = self.replacement_undos.lock().await;
        let stored = self.store.read_admin()?;
        if stored.revision != revision {
            return Ok(ReplacementWrite::Admin(AdminWrite::Stale(Box::new(
                self.admin_state()?,
            ))));
        }
        if from == to {
            // Nothing would change, yet a revision, an undo token and a round of proposals would
            // still be made: the owner picked the wrong destination.
            return Err(EngineError::Invalid(vec![diagnostic(
                "same_model",
                "/to",
                "the replacement must be another model",
            )]));
        }
        let Some(environment) = self.admin() else {
            return Ok(ReplacementWrite::Admin(AdminWrite::Unavailable));
        };
        let mut preview = self.preview_model_replacement(from, to, variant)?;
        let catalogue = checked(Catalogue::check(stored.catalogue.unwrap_or(Value::Null)))?;
        let before = stored
            .assignments
            .map(|doc| checked(Assignments::check(doc)))
            .transpose()?
            .unwrap_or_default();
        let after = replaced(before.clone(), from, to, variant);
        let mut proposals = Vec::new();
        for id in &preview.usage.workflows {
            if let Some(mut workflow) = self.workflow_definition(id)? {
                replace_steps(&mut workflow.definition["steps"], from, to);
                proposals.push((
                    id.clone(),
                    workflow.version,
                    workflow.definition.to_string().into_bytes(),
                ));
            }
        }
        let batch = environment
            .prepare_persona_edits(from, to, None)
            .await
            .map_err(|error| {
                EngineError::Invalid(vec![diagnostic("persona_refused", "/personas", error)])
            })?;
        let personas = batch.files().clone();
        let outcome = self
            .commit(
                revision,
                catalogue,
                after.clone(),
                environment.as_ref(),
                false,
                Some(batch),
            )
            .await?;
        let AdminWrite::Applied(state) = outcome else {
            return Ok(ReplacementWrite::Admin(outcome));
        };
        let mut cards = Vec::new();
        let mut owned_cards = Vec::new();
        let mut not_changed = preview.not_changed;
        for (id, version, bytes) in proposals {
            match self
                .propose_workflow_replacement(bytes, id.clone(), version)
                .await
            {
                Ok(crate::engine::Proposal::Proposed { card, reused, .. }) => {
                    if !reused {
                        owned_cards.push(card.id.clone());
                    }
                    cards.push(card.id);
                }
                other => {
                    tracing::warn!(
                        workflow = id,
                        failed = other.is_err(),
                        "replacement proposal was not created"
                    );
                    // Listed once, as not changed: the owner reads `changed` as what was proposed.
                    preview.usage.workflows.retain(|workflow| workflow != &id);
                    not_changed.push(ReplacementExclusion {
                        workflow: id,
                        reason: "proposal_refused",
                    });
                }
            }
        }
        let now = self.now_ms();
        let token = crate::engine::fresh_id("replace", self.clock.now());
        undos.retain(|_, undo| undo.expires > now);
        undos.insert(
            token.clone(),
            ReplacementUndo {
                expires: now.saturating_add(600_000),
                before,
                after,
                personas,
                cards: owned_cards,
            },
        );
        Ok(ReplacementWrite::Done(
            serde_json::json!({"revision": state.revision, "changed": preview.usage, "card_ids": cards, "not_changed": not_changed, "undo_token": token}),
        ))
    }

    pub async fn undo_model_replacement(
        &self,
        token: &str,
    ) -> Result<ReplacementWrite, EngineError> {
        let mut undos = self.replacement_undos.lock().await;
        undos.retain(|_, undo| undo.expires > self.now_ms());
        let Some(undo) = undos.get(token) else {
            return Ok(ReplacementWrite::Missing);
        };
        let Some(environment) = self.admin() else {
            return Ok(ReplacementWrite::Admin(AdminWrite::Unavailable));
        };
        let stored = self.store.read_admin()?;
        let catalogue = checked(Catalogue::check(stored.catalogue.unwrap_or(Value::Null)))?;
        let mut assignments = checked(Assignments::check(
            stored.assignments.unwrap_or(Value::Null),
        ))?;
        let moved = restore_assignments(&mut assignments, undo);
        if !moved.is_empty() {
            return Ok(ReplacementWrite::Moved(moved));
        }
        let errors = assignments.validate_against(&catalogue);
        if !errors.is_empty() {
            return Ok(ReplacementWrite::Admin(AdminWrite::Refused(errors)));
        }
        let batch = match environment
            .prepare_persona_edits("", "", Some(&undo.personas))
            .await
        {
            Ok(batch) => batch,
            Err(error) => {
                return Ok(ReplacementWrite::Moved(vec![diagnostic(
                    "persona_changed",
                    "/personas",
                    error,
                )]));
            }
        };
        let outcome = self
            .commit(
                stored.revision,
                catalogue,
                assignments,
                environment.as_ref(),
                false,
                Some(batch),
            )
            .await?;
        let AdminWrite::Applied(state) = outcome else {
            return Ok(ReplacementWrite::Admin(outcome));
        };
        // Spent as soon as the restore is committed: a second restore would find the assignments
        // already put back and answer a conflict while the cards were still pending.
        let spent = undos.remove(token);
        let mut withdrawn = Vec::new();
        let mut failed = Vec::new();
        for id in spent.map(|undo| undo.cards).unwrap_or_default() {
            // `invalidated`: the replacement that proposed the card was undone, so its proposal no
            // longer stands. The withdrawal table has no reason of its own for this, and adding one
            // would rebuild a table the migrations cannot alter.
            match self
                .store
                .withdraw_card_because(id.clone(), "invalidated")
                .await
            {
                Ok(true) => withdrawn.push(id),
                // Already answered or withdrawn since: left as it is.
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, card = id, "a replacement's card was not withdrawn by its undo");
                    failed.push(id);
                }
            }
        }
        Ok(ReplacementWrite::Done(serde_json::json!({
            "revision": state.revision,
            "withdrawn_card_ids": withdrawn,
            "failed_card_ids": failed,
        })))
    }
}
