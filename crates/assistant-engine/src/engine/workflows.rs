//! A workflow definition as the owner reads it: one sentence and a graph, both computed from its
//! nested blocks (technical specification 3, section 2: a sequence of steps whose branches contain
//! their own blocks).

use crate::workers::choose::MAX_ITEMS;
use assistant_api::web::{
    ClockWake, CronWake, Graph, GraphEdge, GraphNode, KindRef, Outages, OutputDeclaration,
    OwnerDoneWake, Page, SeenSet, WorkflowDefinition, WorkflowDetail, WorkflowItem, WorkflowQuery,
};
use assistant_core::display;
use assistant_core::extension::WORKFLOW_SERVER;
use assistant_core::time::instant;
use serde_json::Value;

use super::query::{cursor, limit};
use super::reading::{self, clip, condition, literal, minutes, names, quoted, text_of, title};
use super::{Engine, EngineError};
use crate::source::capitalised;
use crate::store::workflow_views::{WorkflowFilter, WorkflowRow};

impl Engine {
    /// Workflows, newest first, each with the sentence of its active version.
    pub fn workflows(&self, query: &WorkflowQuery) -> Result<Page<WorkflowItem>, EngineError> {
        let mut errors = Vec::new();
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        let page = self.store.workflow_page(WorkflowFilter { after, limit })?;
        let now_ms = self.now_ms();
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|row| workflow(row, now_ms).item)
                .collect(),
            next_cursor: page.next_cursor,
            watermark: page.watermark,
        })
    }

    /// Why the version in service of the workflow `id` cannot run now: the first of its steps
    /// whose extension no longer offers the tool it was written for.
    fn unfit_of(&self, id: &str) -> Result<Option<String>, EngineError> {
        let tools = self.tools.read().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(tools) = tools else {
            return Ok(None);
        };
        let Some(definition) = self.store.active_workflow(id.to_owned())? else {
            return Ok(None);
        };
        Ok(
            assistant_core::definitions::blocks::all(&definition["steps"])
                .into_iter()
                .filter_map(|step| step.get("tool"))
                .find_map(|tool| tools.unfit(tool)),
        )
    }

    /// One workflow with the graph and declared outputs of its active version and its cross-run
    /// memory summary.
    pub fn workflow(&self, id: &str) -> Result<Option<WorkflowDetail>, EngineError> {
        let now_ms = self.now_ms();
        let Some(mut detail) = self
            .store
            .workflow_detail(id.to_owned())?
            .map(|row| workflow(row, now_ms))
        else {
            return Ok(None);
        };
        detail.problem = self.unfit_of(id)?;
        detail.seen = self
            .store
            .seen_summary(id.to_owned())?
            .into_iter()
            .map(|entry| SeenSet {
                set: entry.set,
                count: entry.count,
                last_key: entry.last_key,
            })
            .collect();
        Ok(Some(detail))
    }

    /// One workflow's active version as stored, with its persona: `None` when the workflow is
    /// unknown, has no active version, or its stored record does not read back as the canonical
    /// JSON object its hash names (a malformed or legacy record), so nothing partial is shown.
    pub fn workflow_definition(&self, id: &str) -> Result<Option<WorkflowDefinition>, EngineError> {
        let Some(row) = self.store.workflow_detail(id.to_owned())? else {
            return Ok(None);
        };
        let (Some(version), Some((hash, text))) = (row.active_version, row.definition) else {
            return Ok(None);
        };
        let Ok(definition @ serde_json::Value::Object(_)) =
            serde_json::from_str::<serde_json::Value>(&text)
        else {
            return Ok(None);
        };
        let canonical = crate::store::definitions::StoredDefinition::of(&row.id, &definition).ok();
        if version == 0 || canonical.is_none_or(|stored| stored.hash != hash || stored.text != text)
        {
            return Ok(None);
        }
        let Some(persona) = row
            .persona
            .or_else(|| definition["persona"].as_str().map(str::to_owned))
        else {
            return Ok(None);
        };
        Ok(Some(WorkflowDefinition {
            definition,
            persona,
            version,
        }))
    }

    /// What does not work now: the enabled workflows whose last finished run met an outside
    /// service that did not answer or that reached their runs of the day, and
    /// [`Engine::source_outages`]. The backups are the host's to add.
    pub fn outages(&self) -> Result<Outages, EngineError> {
        Ok(Outages {
            workflows: self.store.workflow_outages()?,
            sources: self.source_outages()?,
            capped: self.store.capped_workflows(self.now_ms())?,
            backup: None,
        })
    }
}

/// A workflow row as the API shows it, at `now_ms`; a definition that does not parse shows no
/// sentence or graph.
fn workflow(row: WorkflowRow, now_ms: i64) -> WorkflowDetail {
    let parsed = row.definition.as_ref().and_then(|(hash, text)| {
        serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .map(|definition| (hash.clone(), definition))
    });
    let cron = parsed
        .as_ref()
        .and_then(|(_, definition)| cron_wake(&row, definition, now_ms));
    let subscriptions: Vec<KindRef> = row
        .subscriptions
        .into_iter()
        .map(|(kind, version)| KindRef { kind, version })
        .collect();
    let retired = row.state == "disabled";
    WorkflowDetail {
        problem: None,
        item: WorkflowItem {
            id: row.id,
            state: row.state,
            mode: row.mode,
            active_version: row.active_version,
            sentence: parsed
                .as_ref()
                .map(|(_, definition)| sentence(definition, &subscriptions)),
            subscriptions: subscriptions.clone(),
            failure_streak: row.failure_streak,
            persona: row.persona,
            clock: parsed
                .as_ref()
                .and_then(|(_, definition)| {
                    assistant_core::definitions::validator::clock_instant(definition)
                })
                .map(|(at, at_ms)| {
                    let (run_id, run_state) = row.clock_run.clone().unzip();
                    // A passed instant never runs once skipped, nor on a retired workflow's
                    // return.
                    let skipped = row.clock_skipped || retired;
                    let state = match (&run_id, at_ms <= now_ms) {
                        (Some(_), _) => "started",
                        (None, true) if skipped => "skipped",
                        (None, true) => "due",
                        (None, false) => "scheduled",
                    };
                    ClockWake {
                        at,
                        state: state.into(),
                        run_id,
                        run_state,
                    }
                }),
            cron,
            owner_done: parsed
                .as_ref()
                .and_then(|(_, definition)| {
                    assistant_core::definitions::validator::owner_done_binding(definition)
                })
                .map(|(task_id, revision)| {
                    let (run_id, run_state) = row.owner_done_run.clone().unzip();
                    let state = match (&run_id, row.owner_done_pending) {
                        (Some(_), _) => "started",
                        (None, Some(true)) => "pending",
                        (None, _) => "stale",
                    };
                    OwnerDoneWake {
                        task_id,
                        revision,
                        state: state.into(),
                        run_id,
                        run_state,
                    }
                }),
        },
        definition_hash: parsed.as_ref().map(|(hash, _)| hash.clone()),
        graph: parsed
            .as_ref()
            .map(|(_, definition)| graph(definition, &subscriptions)),
        outputs: parsed
            .as_ref()
            .map(|(_, definition)| outputs(definition))
            .unwrap_or_default(),
        seen: Vec::new(),
    }
}

/// The recurring schedule of `row`'s active version and where it stands at `now_ms`. Occurrences
/// wait only while the workflow is disabled or its persona paused; an enabled workflow's are
/// taken by the worker within a minute, so they are never reported as waiting.
fn cron_wake(row: &WorkflowRow, definition: &serde_json::Value, now_ms: i64) -> Option<CronWake> {
    use assistant_core::time::cron::{MAX_CATCH_UP, occurrence_text, policy_name};
    let schedule = assistant_core::definitions::validator::cron_schedule(definition)?;
    let version = i64::try_from(row.active_version?).ok()?;
    let now = instant::from_ms(now_ms)?;
    let last = row
        .cron_last_event
        .as_deref()
        .and_then(|id| crate::cron::occurrence_of(id, &row.id, version));
    let since_ms = [
        row.cron_activated_ms,
        last.and_then(instant::to_ms),
        row.cron_skipped_through_ms,
    ]
    .into_iter()
    .flatten()
    .max();
    // Nothing waits for a retired workflow: what passes meanwhile is never caught up.
    let retired = row.state == "disabled";
    let held = !retired && (row.state != "enabled" || row.persona_paused);
    let waiting = match since_ms.and_then(instant::from_ms) {
        Some(since) if held => schedule
            .cron
            .firings_after(since, schedule.zone)
            .map_while(Result::ok)
            .take_while(|occurrence| *occurrence <= now)
            .take(MAX_CATCH_UP + 1)
            .count() as u64,
        _ => 0,
    };
    let (last_run_id, last_run_state) = row.cron_last_run.clone().unzip();
    Some(CronWake {
        expression: schedule.cron.text(),
        timezone: schedule.timezone.into(),
        catch_up: policy_name(schedule.catch_up).into(),
        schedule: crate::cron::describe(&schedule.cron),
        next: schedule
            .cron
            .next_after(now, schedule.zone)
            .ok()
            .flatten()
            .filter(|_| !retired)
            .map(occurrence_text),
        state: if waiting > 0 { "due" } else { "scheduled" }.into(),
        waiting,
        last: last.map(occurrence_text),
        last_run_id,
        last_run_state,
    })
}

/// The graph's trigger node. `event` is a reserved step id, so no step can take it.
const TRIGGER: &str = "event";

/// What a step does: the key naming its executor, never another field of the step. The list is
/// the validator's, so a new executor is drawn instead of becoming `unknown`.
fn executor(step: &Value) -> &'static str {
    assistant_core::definitions::validator::CHECKED_EXECUTORS
        .into_iter()
        .find(|key| step.get(*key).is_some())
        .unwrap_or("unknown")
}

/// A call or a schedule step in a few words, or `None` for another step.
fn waiting_step(step: &Value) -> Option<String> {
    if let Some(workflow) = step["call"]["workflow"].as_str() {
        return Some(format!("lance le workflow {workflow}"));
    }
    if let Some(length) = step["schedule"]["in_minutes"].as_u64() {
        return Some(format!("attend {}", minutes(length)));
    }
    if let Some(at) = step["schedule"].get("at") {
        return Some(match text_of(at).and_then(|at| dated(&at)) {
            Some(at) => format!("attend jusqu’au {at}"),
            None => "attend jusqu’à une date connue à ce moment-là".to_owned(),
        });
    }
    None
}

fn id(step: &Value) -> String {
    step["id"].as_str().unwrap_or_default().to_owned()
}

/// The names a transform step projects into its worker's `source`, joined; "aucune" when none.
fn transform_arguments(step: &Value) -> String {
    step["arguments"]
        .as_object()
        .map(|arguments| arguments.keys().cloned().collect::<Vec<_>>().join(", "))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "aucune".into())
}

/// A step in a few words: an output step names each value it writes and its expression.
/// A task step names its category and the expression of its title.
/// A tool a step lists as the owner reads it: « tool (server) » for one of an MCP server.
fn agent_tool_words(tool: &str) -> String {
    match tool
        .strip_prefix(assistant_core::definitions::validator::AGENT_MCP_TOOL_PREFIX)
        .and_then(|target| target.split_once('/'))
    {
        Some((server, name)) => format!("{name} ({server})"),
        None => tool.to_owned(),
    }
}

fn label(step: &Value, persona: &str) -> String {
    if let Some(agent) = step.get("agent") {
        let tools = agent["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(agent_tool_words)
            .collect::<Vec<_>>();
        let turns = agent["max_turns"].as_u64().unwrap_or(1);
        let capability = if tools.is_empty() && turns == 1 {
            "sans outil".to_owned()
        } else if tools.is_empty() {
            format!("{turns} tours max, sans outil")
        } else {
            format!("{turns} tours max, outils : {}", tools.join(", "))
        };
        return format!(
            "persona {persona} : « {} » ({} jetons max, {} s, {capability})",
            agent["goal"].as_str().unwrap_or("?"),
            agent["max_output_tokens"],
            agent["timeout_s"]
        );
    }
    if let Some(name) = step.pointer("/tool/native").and_then(Value::as_str) {
        return format!("outil natif {name}");
    }
    if let Some(tool) = step.get("tool") {
        return format!(
            "outil {}/{}",
            tool["server"].as_str().unwrap_or("?"),
            tool["name"].as_str().unwrap_or("?")
        );
    }
    if let Some(seen) = step.get("seen") {
        return format!(
            "mémoire « {} » ({})",
            seen["set"].as_str().unwrap_or("?"),
            seen["mode"].as_str().unwrap_or("?")
        );
    }
    if let Some(transform) = step.get("transform") {
        let program = transform["program"].as_str().unwrap_or("?");
        let line = program.lines().next().unwrap_or("").trim();
        let line: String = line.chars().take(80).collect();
        return format!(
            "transformation N1 « {} » (données : {})",
            line,
            transform_arguments(transform)
        );
    }
    if let Some(condition) = step.get("if") {
        return format!("si {}", condition.as_str().unwrap_or("?"));
    }
    if let Some(loop_def) = step.get("loop") {
        return format!(
            "boucle sur {} (maximum {}, {} étapes)",
            loop_def["over"].as_str().unwrap_or("?"),
            loop_def["max"],
            loop_def["do"].as_array().map_or(0, Vec::len)
        );
    }
    if let Some(create) = step.pointer("/task/create") {
        return format!(
            "tâche {} ({})",
            title(&create["title"]),
            create["category"].as_str().unwrap_or("?")
        );
    }
    if let Some(update) = step.pointer("/task/update") {
        return format!(
            "tâche {} → {}",
            update.as_str().unwrap_or("?"),
            step.pointer("/task/state")
                .and_then(Value::as_str)
                .unwrap_or("?")
        );
    }
    if let Some(phrase) = waiting_step(step) {
        return phrase;
    }
    match step.get("output").and_then(Value::as_object) {
        Some(writes) => writes
            .iter()
            .map(|(name, expression)| format!("{name} = {}", expression.as_str().unwrap_or("?")))
            .collect::<Vec<_>>()
            .join(", "),
        None => format!("{} {}", executor(step), id(step)),
    }
}

/// The blocks a step branches into, with the name of each branch.
fn named(value: &Value) -> Vec<(String, &Value)> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, block)| (name.clone(), block))
        .collect()
}

fn arms(step: &Value) -> Vec<(String, &Value)> {
    match executor(step) {
        "if" => vec![
            ("then".into(), &step["then"]),
            ("else".into(), &step["else"]),
        ],
        "loop" => vec![("do".into(), &step["loop"]["do"])],
        "decide" => named(&step["decide"]["answers"]),
        "ask" => {
            let mut arms = named(&step["ask"]["on_answer"]);
            arms.push(("on_refused".into(), &step["ask"]["on_refused"]));
            arms
        }
        "find_tasks" => ["none", "one", "several"]
            .into_iter()
            .map(|name| (name.to_owned(), &step["find_tasks"][name]))
            .collect(),
        _ => vec![],
    }
}

/// Draw `block` after `ends` (the nodes, with their branch label, that lead into it); return the
/// ends that lead out of it.
fn block(
    steps: &Value,
    persona: &str,
    mut ends: Vec<(String, Option<String>)>,
    graph: &mut Graph,
) -> Vec<(String, Option<String>)> {
    for step in steps.as_array().into_iter().flatten() {
        let node = id(step);
        graph.nodes.push(GraphNode {
            id: node.clone(),
            kind: executor(step).to_owned(),
            label: label(step, persona),
        });
        for (from, label) in ends.drain(..) {
            graph.edges.push(GraphEdge {
                from,
                to: node.clone(),
                label,
            });
        }
        let arms = arms(step);
        if arms.is_empty() {
            ends.push((node.clone(), None));
        }
        for (name, body) in arms {
            ends.extend(block(
                body,
                persona,
                vec![(node.clone(), Some(name))],
                graph,
            ));
        }
    }
    ends
}

/// The instant of the definition's one clock subscription, as written.
fn clock(definition: &Value) -> Option<String> {
    assistant_core::definitions::validator::clock_instant(definition).map(|(at, _)| at)
}

/// The definition's one recurring schedule in plain French with its zone, such as "chaque jour
/// à 14:00 (Europe/Paris)".
fn cron(definition: &Value) -> Option<String> {
    assistant_core::definitions::validator::cron_schedule(definition)
        .map(|schedule| crate::cron::sentence(&schedule))
}

/// The task and revision of the definition's one owner-completion subscription.
fn owner_done(definition: &Value) -> Option<(String, u64)> {
    assistant_core::definitions::validator::owner_done_binding(definition)
}

/// The source and generation of the definition's one webhook subscription.
fn webhook(definition: &Value) -> Option<(String, i64)> {
    assistant_core::definitions::validator::webhook_binding(definition)
}

/// How a webhook workflow starts, for its question and its graph: the source, its generation, that
/// it may start many times, and that the signal carries no data.
fn webhook_trigger(source: &str, generation: i64) -> String {
    format!(
        "À chaque signal de la source {source} (génération {generation}), sans données ; peut démarrer plusieurs fois"
    )
}

/// How a callable workflow with no event subscription starts, for its sentence and graph: the
/// personas allowed to execute it and the separate pinned subset. A pin is never a right.
fn callable_trigger(definition: &Value) -> Option<String> {
    let allow = definition.get("callable")?.get("allow")?.as_array()?;
    let allow: Vec<&str> = allow.iter().filter_map(Value::as_str).collect();
    if allow.is_empty() {
        return None;
    }
    let pin: Vec<&str> = definition["callable"]["pin"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    Some(if pin.is_empty() {
        format!("Appelable par {}", allow.join(", "))
    } else {
        format!(
            "Appelable par {} (épinglé pour {})",
            allow.join(", "),
            pin.join(", ")
        )
    })
}

/// The subscribed kinds as `kind@version`, joined by `separator`.
fn kinds(subscriptions: &[KindRef], separator: &str) -> String {
    subscriptions
        .iter()
        .map(|s| format!("{}@{}", s.kind, s.version))
        .collect::<Vec<_>>()
        .join(separator)
}

/// The definition as a graph: the trigger, then every step, each edge labelled with its branch.
pub(super) fn graph(definition: &Value, subscriptions: &[KindRef]) -> Graph {
    let label = match clock(definition) {
        Some(at) => format!("{} : une fois, à {at}", kinds(subscriptions, ", ")),
        None if cron(definition).is_some() => format!(
            "{} : {}",
            kinds(subscriptions, ", "),
            cron(definition).unwrap_or_default()
        ),
        None => match owner_done(definition) {
            Some((task, revision)) => format!(
                "{} : une fois, quand vous terminez la tâche {task} (révision {revision})",
                kinds(subscriptions, ", ")
            ),
            None => match webhook(definition) {
                Some((source, generation)) => format!(
                    "{} : {}",
                    kinds(subscriptions, ", "),
                    webhook_trigger(&source, generation).to_lowercase()
                ),
                None if subscriptions.is_empty() => {
                    callable_trigger(definition).unwrap_or_default()
                }
                None => kinds(subscriptions, ", "),
            },
        },
    };
    let mut graph = Graph {
        nodes: vec![GraphNode {
            id: TRIGGER.into(),
            kind: "trigger".into(),
            label,
        }],
        edges: vec![],
    };
    block(
        &definition["steps"],
        definition["persona"].as_str().unwrap_or("?"),
        vec![(TRIGGER.into(), None)],
        &mut graph,
    );
    graph
}

/// What a branch does, or nothing when it does nothing.
fn arm(when: &str, body: &Value) -> Option<String> {
    let text = steps_sentence(body);
    (!text.is_empty()).then(|| format!("{when}, {text}"))
}

/// `head`, then each branch that does something.
fn branches(head: String, arms: impl IntoIterator<Item = Option<String>>) -> String {
    let arms: Vec<String> = arms.into_iter().flatten().collect();
    if arms.is_empty() {
        head
    } else {
        format!("{head} : {}", arms.join(" ; "))
    }
}

/// Whether what `step` does depends on a choice or a list, so that its reading has an end to tell.
fn branching(step: &Value) -> bool {
    matches!(
        executor(step),
        "if" | "loop" | "decide" | "ask" | "find_tasks"
    )
}

/// The steps of a branch, in order. A step that branches again stands in brackets: without them
/// « si a, si b, x ; sinon, y » does not say whose « sinon » it is, nor where the inner one ends.
fn steps_sentence(block: &Value) -> String {
    let steps: Vec<String> = block
        .as_array()
        .into_iter()
        .flatten()
        .map(|step| {
            let text = step_sentence(step);
            let acts = arms(step)
                .iter()
                .any(|(_, body)| body.as_array().is_some_and(|steps| !steps.is_empty()));
            if acts { format!("({text})") } else { text }
        })
        .collect();
    steps.join(", puis ")
}

/// The steps of the workflow itself, as the owner reads them: what happens, never an expression.
/// A step that branches ends its sentence, and the next one says that it always follows.
fn whole_sentence(definition: &Value) -> String {
    let mut out = String::new();
    let mut before: Option<&Value> = None;
    for step in definition["steps"].as_array().into_iter().flatten() {
        out.push_str(match before {
            None => "",
            Some(before) if executor(before) == "loop" => {
                ". Ensuite, une fois tous les éléments passés, "
            }
            Some(before) if branching(before) => ". Ensuite, dans tous les cas, ",
            Some(_) => ", puis ",
        });
        out.push_str(&step_sentence(step));
        before = Some(step);
    }
    out
}

fn step_sentence(step: &Value) -> String {
    match executor(step) {
        "output" => {
            let written: Vec<String> = step["output"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, expression)| match literal(expression) {
                    Some(value) => format!("{name} : {value}"),
                    None => format!("le résultat {name}"),
                })
                .collect();
            if written.len() > 4 {
                return format!("note {} résultats", written.len());
            }
            format!("note {}", names(&written, "et"))
        }
        "task" => task_sentence(&step["task"]),
        "tool" => match step["tool"]["native"].as_str() {
            Some(name) => format!("lit avec l’outil {name}"),
            None if step["tool"]["access"].is_string() => {
                let server = step["tool"]["server"].as_str().unwrap_or_default();
                format!(
                    "{} l’extension {} (action {})",
                    if step["tool"]["access"] == "write" {
                        "écrit dans"
                    } else {
                        "lit dans"
                    },
                    server.strip_prefix(WORKFLOW_SERVER).unwrap_or(server),
                    step["tool"]["name"].as_str().unwrap_or("?")
                )
            }
            None => format!(
                "appelle l’outil {} de {}",
                step["tool"]["name"].as_str().unwrap_or("?"),
                step["tool"]["server"].as_str().unwrap_or("?")
            ),
        },
        "agent" => {
            let mcp: Vec<String> = step["agent"]["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|tool| {
                    tool.starts_with(assistant_core::definitions::validator::AGENT_MCP_TOOL_PREFIX)
                })
                .map(agent_tool_words)
                .collect();
            let with = match mcp.len() {
                0 => String::new(),
                1 => format!(", avec l’outil {}", mcp[0]),
                _ => format!(", avec les outils {}", names(&mcp, "et")),
            };
            let web = step["agent"]["tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|tool| tool == "fetch"));
            let web = if web {
                ", qui peut lire n’importe quelle page du web"
            } else {
                ""
            };
            format!(
                "demande à son persona {}{with}{web}",
                quoted(
                    clip(step["agent"]["goal"].as_str().unwrap_or("?"), 160).trim_end_matches('.')
                )
            )
        }
        "transform" => "fait un calcul".to_owned(),
        "seen" => if step["seen"]["mode"] == "add" {
            "retient ce qu’il a vu"
        } else {
            "vérifie s’il l’a déjà vu"
        }
        .to_owned(),
        "decide" => branches(
            format!(
                "demande à un modèle {}",
                quoted(step["decide"]["question"].as_str().unwrap_or("?"))
            ),
            named(&step["decide"]["answers"])
                .into_iter()
                .map(|(name, body)| arm(&format!("si {name}"), body)),
        ),
        "ask" if step["ask"]["choose"].is_object() => branches(
            format!(
                "vous fait choisir un élément, ou aucun, dans la liste {} ({MAX_ITEMS} au plus)",
                reading::list(&step["ask"]["choose"]["from"])
            ),
            [
                arm(
                    "si vous en choisissez un",
                    &step["ask"]["on_answer"]["chosen"],
                ),
                arm(
                    "si vous n’en choisissez aucun, ne répondez pas ou que la liste est vide",
                    &step["ask"]["on_refused"],
                ),
            ],
        ),
        "ask" => {
            let options: Vec<String> = step["ask"]["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|option| option.as_str().map(str::to_owned))
                .collect();
            branches(
                format!("vous demande de choisir ({})", names(&options, "ou")),
                named(&step["ask"]["on_answer"])
                    .into_iter()
                    .map(|(name, body)| arm(&format!("si {name}"), body))
                    .chain([arm(
                        "si vous refusez ou ne répondez pas",
                        &step["ask"]["on_refused"],
                    )]),
            )
        }
        "find_tasks" => branches(
            "cherche une tâche".to_owned(),
            [
                arm("si aucune ne correspond", &step["find_tasks"]["none"]),
                arm("si une seule correspond", &step["find_tasks"]["one"]),
                arm("si plusieurs correspondent", &step["find_tasks"]["several"]),
            ],
        ),
        "loop" => branches(
            format!("pour chaque élément ({} au plus)", step["loop"]["max"]),
            [Some(steps_sentence(&step["loop"]["do"]))],
        ),
        "if" => {
            let when = condition(&step["if"]);
            let (yes, no) = (steps_sentence(&step["then"]), steps_sentence(&step["else"]));
            match (yes.is_empty(), no.is_empty()) {
                (false, false) => format!("{when}, {yes} ; sinon, {no}"),
                (false, true) => format!("{when}, {yes}"),
                (true, false) => format!("{when}, rien ; sinon, {no}"),
                (true, true) => format!("{when}, rien"),
            }
        }
        _ => waiting_step(step).unwrap_or_else(|| format!("étape {}", id(step))),
    }
}

fn task_sentence(task: &Value) -> String {
    if let Some(create) = task.get("create") {
        let waits = create["waiting_for"]
            .as_object()
            .is_some_and(|keys| !keys.is_empty());
        let title = title(&create["title"]) + if waits { ", en attente" } else { "" };
        return match create["assignee"]
            .as_str()
            .and_then(|a| a.strip_prefix("persona:"))
        {
            Some(persona) => format!("confie à {} la tâche {title}", capitalised(persona)),
            None => format!("vous crée la tâche {title}"),
        };
    }
    if task.get("update").is_some() {
        let state = task["state"]
            .as_str()
            .unwrap_or_default()
            .trim_matches('\'');
        let state = match state {
            "todo" => "« À faire »",
            "running" => "« En cours »",
            "waiting" => "« En attente »",
            "blocked" => "« Bloquée »",
            "failure" => "« Échouée »",
            "done" => "« Terminée »",
            "cancelled" => "« Annulée »",
            _ => "un autre état",
        };
        return format!("passe une tâche à {state}");
    }
    "cherche une tâche".to_owned()
}

/// An instant as written, on its own clock: « 22 décembre 2026 à 09:00 (UTC+01:00) ».
fn dated(at: &str) -> Option<String> {
    let instant =
        ::time::OffsetDateTime::parse(at, &::time::format_description::well_known::Rfc3339).ok()?;
    let zone = match instant.offset().whole_minutes() {
        0 => String::new(),
        minutes => format!(
            "{}{:02}:{:02}",
            if minutes < 0 { '-' } else { '+' },
            minutes.abs() / 60,
            minutes.abs() % 60
        ),
    };
    Some(format!("{} (UTC{zone})", display::instant(instant)))
}

/// What starts the definition, in one sentence without its full stop.
fn trigger(definition: &Value, subscriptions: &[KindRef]) -> String {
    if let Some(at) = clock(definition) {
        match dated(&at) {
            Some(at) => format!("Une fois, le {at}"),
            None => format!("Une fois, à {at}"),
        }
    } else if let Some(schedule) = cron(definition) {
        capitalised(&schedule)
    } else if let Some((task, revision)) = owner_done(definition) {
        format!("Une fois, quand vous terminez la tâche {task} (révision {revision})")
    } else if let Some((source, generation)) = webhook(definition) {
        webhook_trigger(&source, generation)
    } else if subscriptions.is_empty() {
        callable_trigger(definition)
            .unwrap_or_else(|| "Quand un autre workflow l’appelle".to_owned())
    } else {
        format!("Quand un événement {} arrive", kinds(subscriptions, " ou "))
    }
}

/// When the definition starts and what it does, each as a sentence of its question.
pub(super) fn reading(definition: &Value, subscriptions: &[KindRef]) -> (String, String) {
    (
        display::visible(&trigger(definition, subscriptions)),
        display::visible(&format!("{}.", capitalised(&whole_sentence(definition)))),
    )
}

/// The definition in one sentence: what starts it, then each step in order.
pub(super) fn sentence(definition: &Value, subscriptions: &[KindRef]) -> String {
    display::visible(&format!(
        "{} : {}.",
        trigger(definition, subscriptions),
        whole_sentence(definition)
    ))
}

/// The outputs the definition declares, by name.
pub(super) fn outputs(definition: &Value) -> Vec<OutputDeclaration> {
    definition["outputs"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, schema)| OutputDeclaration {
            name: name.clone(),
            kind: schema["type"].as_str().unwrap_or("unknown").to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_trigger_lists_every_kind_and_a_step_is_named_by_its_executor_key() {
        let subscriptions = [
            KindRef {
                kind: "mail.received".into(),
                version: 1,
            },
            KindRef {
                kind: "demo.reading".into(),
                version: 2,
            },
        ];
        // `comment` sorts before `id` and `output`: it must not be taken for the executor.
        let definition = json!({"steps": [{"comment": "x", "id": "s", "output": {"a": "True"}}]});
        let drawn = graph(&definition, &subscriptions);
        assert_eq!(drawn.nodes[0].label, "mail.received@1, demo.reading@2");
        assert_eq!(drawn.nodes[1].kind, "output");
        assert_eq!(drawn.nodes[1].label, "a = True");
        assert_eq!(
            executor(&json!({"id": "s", "note": {}})),
            "unknown",
            "a step without a known executor"
        );
    }

    // Every executor the validator accepts has a shape the canvas knows: none is drawn as an
    // unknown step, and a call or a wait says what it does.
    #[test]
    fn every_executor_the_validator_checks_is_drawn_with_its_words() {
        let steps = [
            ("output", json!({"id": "k", "output": {"n": "True"}})),
            (
                "task",
                json!({"id": "k", "task": {"create": {"assignee": "owner", "title": "'Payer'", "category": "c", "data": {}}}}),
            ),
            (
                "if",
                json!({"id": "k", "if": "e.x", "then": [], "else": []}),
            ),
            (
                "tool",
                json!({"id": "k", "tool": {"server": "banque", "name": "lire"}}),
            ),
            (
                "agent",
                json!({"id": "k", "agent": {"goal": "Résume.", "max_output_tokens": 100, "timeout_s": 30}}),
            ),
            (
                "loop",
                json!({"id": "k", "loop": {"over": "e.x", "max": 2, "do": []}}),
            ),
            (
                "decide",
                json!({"id": "k", "decide": {"question": "q", "model": "m", "answers": {"oui": [], "unsure": []}}}),
            ),
            (
                "transform",
                json!({"id": "k", "transform": {"program": "1", "arguments": {}, "result": {}}}),
            ),
            (
                "ask",
                json!({"id": "k", "ask": {"options": ["a"], "on_answer": {"a": []}, "on_refused": []}}),
            ),
            (
                "find_tasks",
                json!({"id": "k", "find_tasks": {"none": [], "one": [], "several": []}}),
            ),
            (
                "seen",
                json!({"id": "k", "seen": {"set": "s", "mode": "add"}}),
            ),
            ("call", json!({"id": "k", "call": {"workflow": "tri"}})),
            (
                "schedule",
                json!({"id": "k", "schedule": {"in_minutes": 15}}),
            ),
        ];
        let tried: std::collections::BTreeSet<_> = steps.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            tried,
            assistant_core::definitions::validator::CHECKED_EXECUTORS
                .into_iter()
                .collect(),
            "a new executor needs its step here"
        );
        for (kind, step) in steps {
            let drawn = graph(&json!({"steps": [step]}), &[]);
            assert_eq!(drawn.nodes[1].kind, kind, "{drawn:?}");
            assert!(
                !drawn.nodes[1].label.is_empty() && !drawn.nodes[1].label.contains("unknown"),
                "{kind}: {drawn:?}"
            );
        }
        let call = graph(
            &json!({"steps": [{"id": "k", "call": {"workflow": "tri"}}]}),
            &[],
        );
        assert_eq!(call.nodes[1].label, "lance le workflow tri");
        let wait = graph(
            &json!({"steps": [{"id": "k", "schedule": {"in_minutes": 15}}]}),
            &[],
        );
        assert_eq!(wait.nodes[1].label, "attend 15 minutes");
    }

    #[test]
    fn a_task_step_reads_as_the_task_it_creates() {
        let subscriptions = [KindRef {
            kind: "demo.invoice".into(),
            version: 1,
        }];
        let definition = json!({"steps": [{"id": "invoice_task", "task": {"create": {
            "assignee": "owner", "title": "event.payload.subject", "category": "factures", "data": {}
        }}}]});
        let drawn = graph(&definition, &subscriptions);
        assert_eq!(drawn.nodes[1].kind, "task");
        assert_eq!(drawn.nodes[1].label, "tâche « [subject] » (factures)");
        assert_eq!(
            sentence(&definition, &subscriptions),
            "Quand un événement demo.invoice@1 arrive : vous crée la tâche « [subject] »."
        );
    }

    #[test]
    fn a_native_tool_step_reads_as_its_exact_tool() {
        let definition = json!({"steps": [{"id": "page", "tool": {"native": "read",
            "arguments": {"path": "'notes.md'"},
            "text": {"max_bytes": 10, "too_long": "refuse"}}}]});
        assert_eq!(graph(&definition, &[]).nodes[1].label, "outil natif read");
        assert_eq!(
            sentence(&definition, &[]),
            "Quand un autre workflow l’appelle : lit avec l’outil read."
        );
    }

    #[test]
    fn an_if_step_draws_its_two_arms_and_reads_as_both() {
        let definition = json!({"steps": [
            {"id": "check", "if": "'urgent' in event.payload.text", "then": [
                {"id": "urgent", "output": {"urgent": "True"}}
            ], "else": []},
            {"id": "after", "output": {"done": "True"}}
        ]});
        let drawn = graph(&definition, &[]);
        assert_eq!(drawn.nodes[1].kind, "if");
        assert_eq!(drawn.nodes[1].label, "si 'urgent' in event.payload.text");
        let edges: Vec<_> = drawn
            .edges
            .into_iter()
            .map(|e| (e.from, e.to, e.label))
            .collect();
        let edge = |from: &str, to: &str, label: Option<&str>| {
            (from.to_owned(), to.to_owned(), label.map(str::to_owned))
        };
        assert_eq!(
            edges,
            [
                edge("event", "check", None),
                edge("check", "urgent", Some("then")),
                edge("urgent", "after", None),
                // An empty arm leads straight to the step after the branch.
                edge("check", "after", Some("else")),
            ]
        );
        assert_eq!(
            sentence(&definition, &[]),
            "Quand un autre workflow l’appelle : si text contient « urgent », note urgent : vrai. Ensuite, dans tous les cas, note done : vrai."
        );
    }

    #[test]
    fn nested_branches_draw_one_edge_per_arm_and_join_the_next_step() {
        let definition = json!({"steps": [
            {"id": "kind", "decide": {"model": "m", "question": "q", "answers": {
                "yes": [{"id": "out1", "output": {"matched": "True"}}],
                "unsure": []
            }}},
            {"id": "after", "output": {"done": "True"}}
        ]});
        let edges: Vec<_> = graph(&definition, &[])
            .edges
            .into_iter()
            .map(|e| (e.from, e.to, e.label))
            .collect();
        let edge = |from: &str, to: &str, label: Option<&str>| {
            (from.to_owned(), to.to_owned(), label.map(str::to_owned))
        };
        assert_eq!(
            edges,
            [
                edge("event", "kind", None),
                edge("kind", "out1", Some("yes")),
                // Arms are drawn in name order; each arm's end leads to the next step.
                edge("kind", "after", Some("unsure")),
                edge("out1", "after", None),
            ]
        );
        assert_eq!(
            sentence(&definition, &[]),
            "Quand un autre workflow l’appelle : demande à un modèle « q » : si yes, note matched : vrai. Ensuite, dans tous les cas, note done : vrai."
        );
    }

    /// Each kind of step, with the words that must be read for it wherever it stands.
    fn kinds_of_step() -> Vec<(Value, &'static str)> {
        let create = |more: Value| {
            let mut create =
                json!({"assignee": "owner", "title": "'Payer'", "category": "c", "data": {}});
            create
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            json!({"id": "k", "task": {"create": create}})
        };
        let step = |kind: &str, value: Value| json!({"id": "k", kind: value});
        vec![
            (
                step("output", json!({"n": "e.x + 1", "ok": "False"})),
                "note le résultat n et ok : faux",
            ),
            (create(json!({})), "vous crée la tâche « Payer »"),
            (
                create(json!({"assignee": "persona:shopper"})),
                "confie à Shopper la tâche « Payer »",
            ),
            (
                create(json!({"waiting_for": {"ref": "'42'"}})),
                "vous crée la tâche « Payer », en attente",
            ),
            (
                step("task", json!({"update": "a.task_id", "state": "'done'"})),
                "passe une tâche à « Terminée »",
            ),
            (step("task", json!({"find": {}})), "cherche une tâche"),
            (
                step("tool", json!({"server": "banque", "name": "lire"})),
                "appelle l’outil lire de banque",
            ),
            (
                step("tool", json!({"native": "read"})),
                "lit avec l’outil read",
            ),
            (
                step("agent", json!({"goal": "Résume."})),
                "demande à son persona « Résume »",
            ),
            (step("transform", json!({})), "fait un calcul"),
            (
                step("seen", json!({"mode": "add"})),
                "retient ce qu’il a vu",
            ),
            (
                step("seen", json!({"mode": "check"})),
                "vérifie s’il l’a déjà vu",
            ),
            (
                step("call", json!({"workflow": "tri"})),
                "lance le workflow tri",
            ),
            (
                step("schedule", json!({"in_minutes": 15})),
                "attend 15 minutes",
            ),
            (
                step("schedule", json!({"in_minutes": 1530})),
                "attend 1 jour, 1 heure et 30 minutes",
            ),
            (
                step("schedule", json!({"at": "'2026-12-22T09:00:00+01:00'"})),
                "attend jusqu’au 22 décembre 2026 à 09:00 (UTC+01:00)",
            ),
            (
                step("schedule", json!({"at": "e.when"})),
                "attend jusqu’à une date connue à ce moment-là",
            ),
            (
                step(
                    "ask",
                    json!({"options": ["oui", "non"], "on_answer": {"oui": [], "non": []}, "on_refused": []}),
                ),
                "vous demande de choisir (oui ou non)",
            ),
            (
                step(
                    "decide",
                    json!({"question": "Urgent ?", "answers": {"oui": [], "unsure": []}}),
                ),
                "demande à un modèle « Urgent ? »",
            ),
            (
                step("find_tasks", json!({"none": [], "one": [], "several": []})),
                "cherche une tâche",
            ),
        ]
    }

    #[test]
    fn every_kind_of_step_reads_in_every_place_and_where_the_place_ends() {
        let end = json!({"id": "end", "output": {"fin": "True"}});
        for (step, words) in kinds_of_step() {
            let one = json!([step]);
            for (place, before, after) in [
                (
                    json!({"if": "e.x", "then": one, "else": []}),
                    "Si x est vrai, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"if": "e.x", "then": [], "else": one}),
                    "Si x est vrai, rien ; sinon, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"decide": {"question": "q", "answers": {"a": one, "unsure": []}}}),
                    "Demande à un modèle « q » : si a, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"ask": {"options": ["a"], "on_answer": {"a": one}, "on_refused": []}}),
                    "Vous demande de choisir (a) : si a, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"ask": {"options": ["a"], "on_answer": {"a": []}, "on_refused": one}}),
                    "Vous demande de choisir (a) : si vous refusez ou ne répondez pas, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"find_tasks": {"none": [], "one": [], "several": one}}),
                    "Cherche une tâche : si plusieurs correspondent, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"loop": {"max": 20, "do": one}}),
                    "Pour chaque élément (20 au plus) : ",
                    ". Ensuite, une fois tous les éléments passés, note fin : vrai.",
                ),
            ] {
                let definition = json!({"steps": [place, end]});
                let (_, does) = reading(&definition, &[]);
                assert!(does.starts_with(before), "{does}");
                assert!(
                    does[before.len()..]
                        .trim_start_matches('(')
                        .starts_with(words),
                    "{does}"
                );
                assert!(does.ends_with(after), "{does}");
            }
            let callable = json!({"callable": {"allow": ["budget"]}, "steps": one});
            let (starts, does) = reading(&callable, &[]);
            assert_eq!(starts, "Appelable par budget");
            assert_eq!(does, format!("{}.", capitalised(words)));
        }
    }

    #[test]
    fn a_branch_inside_a_branch_stands_in_brackets() {
        let note = |name: &str| json!({"id": name, "output": {name: "True"}});
        let inner = json!({"id": "i", "if": "e.y", "then": [note("a")], "else": [note("b")]});
        let definition = json!({"steps": [
            {"id": "o", "if": "e.x", "then": [inner, note("c")], "else": [note("d")]}, note("fin")]});
        assert_eq!(
            reading(&definition, &[]).1,
            "Si x est vrai, (si y est vrai, note a : vrai ; sinon, note b : vrai), puis note c : vrai ; \
             sinon, note d : vrai. Ensuite, dans tous les cas, note fin : vrai."
        );
    }

    #[test]
    fn a_choice_that_leads_to_nothing_needs_no_brackets() {
        let pick = |q: &str| json!({"id": q, "decide": {"question": q, "answers": {"oui": [], "unsure": []}}});
        let definition =
            json!({"steps": [{"id": "l", "loop": {"max": 2, "do": [pick("a"), pick("b")]}}]});
        assert_eq!(
            reading(&definition, &[]).1,
            "Pour chaque élément (2 au plus) : demande à un modèle « a », puis demande à un modèle « b »."
        );
    }

    #[test]
    fn a_character_that_reorders_a_sentence_is_written_out() {
        let definition = json!({"steps": [{"id": "a", "task": {"create": {
            "assignee": "owner", "title": "'Payer \u{202e}tnatnom\u{200b}'"}}}]});
        assert_eq!(
            sentence(&definition, &[]),
            "Quand un autre workflow l’appelle : vous crée la tâche « Payer ⟨U+202E⟩tnatnom⟨U+200B⟩ »."
        );
    }

    #[test]
    fn a_callable_contract_without_a_subscription_reads_as_its_allowed_and_pinned_personas() {
        let definition = json!({
            "persona": "budget",
            "callable": {
                "description": "Classe un document",
                "input": {"type": "object", "properties": {}},
                "allow": ["coordinator", "budget"],
                "pin": ["coordinator"]
            },
            "steps": [{"id": "s", "output": {"done": "True"}}]
        });
        let drawn = graph(&definition, &[]);
        assert_eq!(
            drawn.nodes[0].label,
            "Appelable par coordinator, budget (épinglé pour coordinator)"
        );
        assert_eq!(
            sentence(&definition, &[]),
            "Appelable par coordinator, budget (épinglé pour coordinator) : note done : vrai."
        );
        // Without callable, an empty subscription keeps its existing wording.
        let plain = json!({"steps": [{"id": "s", "output": {"done": "True"}}]});
        assert_eq!(
            sentence(&plain, &[]),
            "Quand un autre workflow l’appelle : note done : vrai."
        );
    }

    #[test]
    fn a_transform_step_reads_as_its_program_and_projected_data() {
        let definition = json!({"steps": [{"id": "shape", "transform": {
            "program": "n = len(source['text'].split())\n{'n': n}",
            "arguments": {"text": "event.payload.text"},
            "result": {"n": {"type": "integer"}}
        }}]});
        let drawn = graph(&definition, &[]);
        assert_eq!(drawn.nodes[1].kind, "transform");
        assert_eq!(
            drawn.nodes[1].label,
            "transformation N1 « n = len(source['text'].split()) » (données : text)"
        );
        assert_eq!(
            sentence(&definition, &[]),
            "Quand un autre workflow l’appelle : fait un calcul."
        );
        // A program without arguments reads as importing nothing.
        let bare = json!({"steps": [{"id": "s", "transform": {
            "program": "{'n': 1}", "arguments": {}, "result": {"n": {"type": "integer"}}
        }}]});
        assert_eq!(
            sentence(&bare, &[]),
            "Quand un autre workflow l’appelle : fait un calcul."
        );
    }
}
