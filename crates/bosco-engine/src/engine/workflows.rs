//! A workflow definition as the owner reads it: one sentence and a graph, both computed from its
//! nested blocks (technical specification 3, section 2: a sequence of steps whose branches contain
//! their own blocks).

use crate::workers::choose::MAX_ITEMS;
use bosco_core::api::web::{
    ClockTrigger, CronTrigger, Graph, GraphEdge, GraphNode, KindRef, Outages, OwnerDoneTrigger,
    Page, SeenSet, WorkflowDefinition, WorkflowDetail, WorkflowItem, WorkflowQuery,
};
use bosco_core::app::WORKFLOW_SERVER;
use bosco_core::definitions::rights::NATIVE_SERVER;
use bosco_core::definitions::validator::{
    AGENT_MCP_TOOL_PREFIX, clock_instant, cron_schedule, owner_done_binding, webhook_binding,
};
use bosco_core::definitions::workflow::{
    Agent, Ask, Call, Schedule, SeenMode, Step, StepKind, Task, Tool, Workflow,
};
use bosco_core::display;
use bosco_core::time::instant;
use serde_json::Value;

use super::query::{cursor, limit};
use super::reading::{self, clip, condition, literal, minutes, names, quoted, text_of, title};
use super::{Engine, EngineError};
use crate::ports::tools::first_unfit;
use crate::source::capitalised;
use crate::store::definitions::callable::outputs;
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
    /// whose app no longer offers the tool it was written for.
    fn unfit_of(&self, id: &str) -> Result<Option<String>, EngineError> {
        let tools = self.tools.read().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(tools) = tools else {
            return Ok(None);
        };
        let Some(definition) = self.store.active_workflow(id.to_owned())? else {
            return Ok(None);
        };
        Ok(Workflow::read(&definition)
            .ok()
            .and_then(|workflow| first_unfit(tools.as_ref(), &workflow.steps)))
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

/// A workflow row as the API shows it, at `now_ms`; a definition that does not read shows no
/// sentence or graph.
fn workflow(row: WorkflowRow, now_ms: i64) -> WorkflowDetail {
    let parsed = row.definition.as_ref().and_then(|(hash, text)| {
        let definition = serde_json::from_str::<Value>(text).ok()?;
        let workflow = Workflow::read(&definition).ok()?;
        Some((hash.clone(), definition, workflow))
    });
    let cron = parsed
        .as_ref()
        .and_then(|(_, definition, _)| cron_wake(&row, definition, now_ms));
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
                .map(|(_, definition, workflow)| sentence(definition, workflow, &subscriptions)),
            subscriptions: subscriptions.clone(),
            failure_streak: row.failure_streak,
            persona: row.persona,
            clock: parsed
                .as_ref()
                .and_then(|(_, definition, _)| clock_instant(definition))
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
                    ClockTrigger {
                        at,
                        state: state.into(),
                        run_id,
                        run_state,
                    }
                }),
            cron,
            owner_done: parsed
                .as_ref()
                .and_then(|(_, definition, _)| owner_done_binding(definition))
                .map(|(task_id, revision)| {
                    let (run_id, run_state) = row.owner_done_run.clone().unzip();
                    let state = match (&run_id, row.owner_done_pending) {
                        (Some(_), _) => "started",
                        (None, Some(true)) => "pending",
                        (None, _) => "stale",
                    };
                    OwnerDoneTrigger {
                        task_id,
                        revision,
                        state: state.into(),
                        run_id,
                        run_state,
                    }
                }),
        },
        definition_hash: parsed.as_ref().map(|(hash, ..)| hash.clone()),
        graph: parsed
            .as_ref()
            .map(|(_, definition, workflow)| graph(definition, workflow, &subscriptions)),
        outputs: parsed
            .as_ref()
            .map(|(.., workflow)| outputs(workflow))
            .unwrap_or_default(),
        seen: Vec::new(),
    }
}

/// The recurring schedule of `row`'s active version and where it stands at `now_ms`. Occurrences
/// wait only while the workflow is disabled or its persona paused; an enabled workflow's are
/// taken by the worker within a minute, so they are never reported as waiting.
fn cron_wake(
    row: &WorkflowRow,
    definition: &serde_json::Value,
    now_ms: i64,
) -> Option<CronTrigger> {
    use bosco_core::time::cron::{MAX_CATCH_UP, occurrence_text, policy_name};
    let schedule = cron_schedule(definition)?;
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
    Some(CronTrigger {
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

/// Calls and waits in a few words.
fn calls(call: &Call) -> String {
    format!("lance le workflow {}", call.workflow)
}

fn waits(schedule: &Schedule) -> String {
    match schedule {
        Schedule::InMinutes(length) => format!("attend {}", minutes(u64::from(*length))),
        Schedule::At(at) => match text_of(at).and_then(|at| dated(&at)) {
            Some(at) => format!("attend jusqu’au {at}"),
            None => "attend jusqu’à une date connue à ce moment-là".to_owned(),
        },
    }
}

/// A tool a step lists as the owner reads it: « tool (server) » for one of an MCP server.
fn agent_tool_words(tool: &str) -> String {
    match tool
        .strip_prefix(AGENT_MCP_TOOL_PREFIX)
        .and_then(|target| target.split_once('/'))
    {
        Some((server, name)) => format!("{name} ({server})"),
        None => tool.to_owned(),
    }
}

/// A step of the graph in a few words: an output step names each value it writes and its
/// expression, a task step its category and the expression of its title.
fn label(step: &Step, persona: &str) -> String {
    match &step.kind {
        StepKind::Agent(agent) => {
            let tools: Vec<String> = agent.tools.iter().map(|t| agent_tool_words(t)).collect();
            let turns = agent.max_turns;
            let capability = if tools.is_empty() && turns == 1 {
                "sans outil".to_owned()
            } else if tools.is_empty() {
                format!("{turns} tours max, sans outil")
            } else {
                format!("{turns} tours max, outils : {}", tools.join(", "))
            };
            format!(
                "persona {persona} : « {} » ({} jetons max, {} s, {capability})",
                agent.goal, agent.max_output_tokens, agent.timeout_s
            )
        }
        StepKind::Tool(tool) if tool.server == NATIVE_SERVER => {
            format!("outil natif {}", tool.name)
        }
        StepKind::Tool(tool) => format!("outil {}/{}", tool.server, tool.name),
        StepKind::Seen(seen) => {
            let mode = match seen.mode {
                SeenMode::Check => "check",
                SeenMode::Add => "add",
            };
            format!("mémoire « {} » ({mode})", seen.set)
        }
        StepKind::Transform(transform) => {
            let line = transform.program.lines().next().unwrap_or("").trim();
            let line: String = line.chars().take(80).collect();
            let arguments: Vec<&str> = transform.arguments.keys().map(String::as_str).collect();
            let arguments = match arguments.is_empty() {
                true => "aucune".to_owned(),
                false => arguments.join(", "),
            };
            format!("transformation N1 « {line} » (données : {arguments})")
        }
        StepKind::If(branch) => format!("si {}", branch.condition),
        StepKind::Loop(repeat) => format!(
            "boucle sur {} (maximum {}, {} étapes)",
            repeat.over,
            repeat.max,
            repeat.body.len()
        ),
        StepKind::Task(Task::Create(create)) => {
            format!("tâche {} ({})", title(&create.title), create.category)
        }
        StepKind::Task(Task::Update(update)) => {
            format!("tâche {} → {}", update.task, update.state)
        }
        StepKind::Call(call) => calls(call),
        StepKind::Schedule(schedule) => waits(schedule),
        StepKind::Output(writes) => writes
            .iter()
            .map(|(name, expression)| format!("{name} = {expression}"))
            .collect::<Vec<_>>()
            .join(", "),
        StepKind::Task(Task::Find(_))
        | StepKind::Decide(_)
        | StepKind::Ask(_)
        | StepKind::FindTasks(_) => format!("{} {}", step.kind.name(), step.id),
    }
}

/// Draw `block` after `ends` (the nodes, with their branch label, that lead into it); return the
/// ends that lead out of it.
fn block(
    steps: &[Step],
    persona: &str,
    mut ends: Vec<(String, Option<String>)>,
    graph: &mut Graph,
) -> Vec<(String, Option<String>)> {
    for step in steps {
        let node = step.id.clone();
        graph.nodes.push(GraphNode {
            id: node.clone(),
            kind: step.kind.name().to_owned(),
            label: label(step, persona),
        });
        for (from, label) in ends.drain(..) {
            graph.edges.push(GraphEdge {
                from,
                to: node.clone(),
                label,
            });
        }
        let arms = step.arms();
        if arms.is_empty() {
            ends.push((node.clone(), None));
        }
        for arm in arms {
            let into = vec![(node.clone(), Some(arm.name.to_owned()))];
            ends.extend(block(arm.steps, persona, into, graph));
        }
    }
    ends
}

/// The graph's trigger node. `event` is a reserved step id, so no step can take it.
const TRIGGER: &str = "event";

/// The definition's one recurring schedule in plain French with its zone, such as "chaque jour
/// à 14:00 (Europe/Paris)".
fn cron(definition: &Value) -> Option<String> {
    cron_schedule(definition).map(|schedule| crate::cron::sentence(&schedule))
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
fn callable_trigger(workflow: &Workflow) -> Option<String> {
    let callable = workflow.callable.as_ref()?;
    let (allow, pin) = (callable.allow.join(", "), callable.pin.join(", "));
    Some(if pin.is_empty() {
        format!("Appelable par {allow}")
    } else {
        format!("Appelable par {allow} (épinglé pour {pin})")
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
fn graph(definition: &Value, workflow: &Workflow, subscriptions: &[KindRef]) -> Graph {
    let kinds = kinds(subscriptions, ", ");
    let label = if let Some((at, _)) = clock_instant(definition) {
        format!("{kinds} : une fois, à {at}")
    } else if let Some(cron) = cron(definition) {
        format!("{kinds} : {cron}")
    } else if let Some((task, revision)) = owner_done_binding(definition) {
        format!("{kinds} : une fois, quand vous terminez la tâche {task} (révision {revision})")
    } else if let Some((source, generation)) = webhook_binding(definition) {
        let trigger = webhook_trigger(&source, generation).to_lowercase();
        format!("{kinds} : {trigger}")
    } else if subscriptions.is_empty() {
        callable_trigger(workflow).unwrap_or_default()
    } else {
        kinds
    };
    let mut graph = Graph {
        nodes: vec![GraphNode {
            id: TRIGGER.into(),
            kind: "trigger".into(),
            label,
        }],
        edges: vec![],
    };
    let into = vec![(TRIGGER.into(), None)];
    block(&workflow.steps, &workflow.persona, into, &mut graph);
    graph
}

/// What a branch does, or nothing when it does nothing.
fn arm(when: &str, body: &[Step]) -> Option<String> {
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

/// The steps of a branch, in order. A step that branches again stands in brackets: without them
/// « si a, si b, x ; sinon, y » does not say whose « sinon » it is, nor where the inner one ends.
fn steps_sentence(block: &[Step]) -> String {
    let steps: Vec<String> = block
        .iter()
        .map(|step| {
            let text = step_sentence(step);
            let acts = step.arms().iter().any(|arm| !arm.steps.is_empty());
            if acts { format!("({text})") } else { text }
        })
        .collect();
    steps.join(", puis ")
}

/// The steps of the workflow itself, as the owner reads them: what happens, never an expression.
/// A step that branches ends its sentence, and the next one says that it always follows.
fn whole_sentence(workflow: &Workflow) -> String {
    let mut out = String::new();
    let mut before: Option<&Step> = None;
    for step in &workflow.steps {
        out.push_str(match before {
            None => "",
            Some(before) if matches!(before.kind, StepKind::Loop(_)) => {
                ". Ensuite, une fois tous les éléments passés, "
            }
            Some(before) if !before.arms().is_empty() => ". Ensuite, dans tous les cas, ",
            Some(_) => ", puis ",
        });
        out.push_str(&step_sentence(step));
        before = Some(step);
    }
    out
}

fn step_sentence(step: &Step) -> String {
    match &step.kind {
        StepKind::Output(writes) => {
            let written: Vec<String> = writes
                .iter()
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
        StepKind::Task(task) => task_sentence(task),
        StepKind::Tool(tool) => tool_sentence(tool),
        StepKind::Agent(agent) => agent_sentence(agent),
        StepKind::Transform(_) => "fait un calcul".to_owned(),
        StepKind::Seen(seen) => match seen.mode {
            SeenMode::Add => "retient ce qu’il a vu",
            SeenMode::Check => "vérifie s’il l’a déjà vu",
        }
        .to_owned(),
        StepKind::Decide(decide) => branches(
            format!("demande à un modèle {}", quoted(&decide.question)),
            decide
                .answers
                .iter()
                .map(|(name, body)| arm(&format!("si {name}"), body)),
        ),
        StepKind::Ask(ask) => ask_sentence(ask),
        StepKind::FindTasks(find) => branches(
            "cherche une tâche".to_owned(),
            [
                arm("si aucune ne correspond", &find.none),
                arm("si une seule correspond", &find.one),
                arm("si plusieurs correspondent", &find.several),
            ],
        ),
        StepKind::Loop(repeat) => branches(
            format!("pour chaque élément ({} au plus)", repeat.max),
            [Some(steps_sentence(&repeat.body))],
        ),
        StepKind::If(branch) => {
            let when = condition(&branch.condition);
            let yes = steps_sentence(&branch.then);
            let no = steps_sentence(&branch.otherwise);
            match no.is_empty() {
                false => format!("{when}, {yes} ; sinon, {no}"),
                true => format!("{when}, {yes}"),
            }
        }
        StepKind::Call(call) => calls(call),
        StepKind::Schedule(schedule) => waits(schedule),
    }
}

fn tool_sentence(tool: &Tool) -> String {
    let (server, name) = (&tool.server, &tool.name);
    if server == NATIVE_SERVER {
        return format!("lit avec l’outil {name}");
    }
    let Some(access) = &tool.access else {
        return format!("appelle l’outil {name} de {server}");
    };
    let what = if access == "write" {
        "écrit dans"
    } else {
        "lit dans"
    };
    let app = server.strip_prefix(WORKFLOW_SERVER).unwrap_or(server);
    format!("{what} l’app {app} (action {name})")
}

fn agent_sentence(agent: &Agent) -> String {
    let mcp: Vec<String> = agent
        .tools
        .iter()
        .filter(|tool| tool.starts_with(AGENT_MCP_TOOL_PREFIX))
        .map(|tool| agent_tool_words(tool))
        .collect();
    let with = match mcp.len() {
        0 => String::new(),
        1 => format!(", avec l’outil {}", mcp[0]),
        _ => format!(", avec les outils {}", names(&mcp, "et")),
    };
    let web = if agent.tools.iter().any(|tool| tool == "fetch") {
        ", qui peut lire n’importe quelle page du web"
    } else {
        ""
    };
    format!(
        "demande à son persona {}{with}{web}",
        quoted(clip(&agent.goal, 160).trim_end_matches('.'))
    )
}

fn ask_sentence(ask: &Ask) -> String {
    if let Some(choose) = &ask.choose {
        return branches(
            format!(
                "vous fait choisir un élément, ou aucun, dans la liste {} ({MAX_ITEMS} au plus)",
                reading::list(&choose.from)
            ),
            [
                ask.on_answer
                    .get("chosen")
                    .and_then(|body| arm("si vous en choisissez un", body)),
                arm(
                    "si vous n’en choisissez aucun, ne répondez pas ou que la liste est vide",
                    &ask.on_refused,
                ),
            ],
        );
    }
    branches(
        format!(
            "vous demande de choisir ({})",
            names(ask.options.as_deref().unwrap_or_default(), "ou")
        ),
        ask.on_answer
            .iter()
            .map(|(name, body)| arm(&format!("si {name}"), body))
            .chain([arm("si vous refusez ou ne répondez pas", &ask.on_refused)]),
    )
}

fn task_sentence(task: &Task) -> String {
    match task {
        Task::Create(create) => {
            let waits = create.waiting_for.as_ref().is_some_and(|w| !w.is_empty());
            let title = title(&create.title) + if waits { ", en attente" } else { "" };
            match create.assignee.strip_prefix("persona:") {
                Some(persona) => format!("confie à {} la tâche {title}", capitalised(persona)),
                None => format!("vous crée la tâche {title}"),
            }
        }
        Task::Update(update) => {
            let state = match update.state.trim_matches('\'') {
                "todo" => "« À faire »",
                "running" => "« En cours »",
                "waiting" => "« En attente »",
                "blocked" => "« Bloquée »",
                "failure" => "« Échouée »",
                "done" => "« Terminée »",
                "cancelled" => "« Annulée »",
                _ => "un autre état",
            };
            format!("passe une tâche à {state}")
        }
        Task::Find(_) => "cherche une tâche".to_owned(),
    }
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
fn trigger(definition: &Value, workflow: &Workflow, subscriptions: &[KindRef]) -> String {
    if let Some((at, _)) = clock_instant(definition) {
        match dated(&at) {
            Some(at) => format!("Une fois, le {at}"),
            None => format!("Une fois, à {at}"),
        }
    } else if let Some(cron) = cron(definition) {
        capitalised(&cron)
    } else if let Some((task, revision)) = owner_done_binding(definition) {
        format!("Une fois, quand vous terminez la tâche {task} (révision {revision})")
    } else if let Some((source, generation)) = webhook_binding(definition) {
        webhook_trigger(&source, generation)
    } else if subscriptions.is_empty() {
        callable_trigger(workflow).unwrap_or_else(|| "Quand un autre workflow l’appelle".to_owned())
    } else {
        format!("Quand un événement {} arrive", kinds(subscriptions, " ou "))
    }
}

/// When the definition starts and what it does, each as a sentence of its question.
pub(super) fn reading(
    definition: &Value,
    workflow: &Workflow,
    subscriptions: &[KindRef],
) -> (String, String) {
    (
        display::visible(&trigger(definition, workflow, subscriptions)),
        display::visible(&format!("{}.", capitalised(&whole_sentence(workflow)))),
    )
}

/// The definition in one sentence: what starts it, then each step in order.
pub(super) fn sentence(
    definition: &Value,
    workflow: &Workflow,
    subscriptions: &[KindRef],
) -> String {
    display::visible(&format!(
        "{} : {}.",
        trigger(definition, workflow, subscriptions),
        whole_sentence(workflow)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A whole definition of `steps`, run by the persona `budget`.
    fn flow(steps: Value) -> Value {
        json!({"lang": 1, "kind": "workflow", "id": "w", "persona": "budget", "mode": "parallel",
            "sensitivity": "private", "inputs": [], "subscribe": [], "limits": {"allowance_s": 1},
            "outputs": {}, "steps": steps})
    }

    fn drawn(definition: &Value, subscriptions: &[KindRef]) -> Graph {
        graph(
            definition,
            &Workflow::read(definition).unwrap(),
            subscriptions,
        )
    }

    fn said(definition: &Value, subscriptions: &[KindRef]) -> String {
        sentence(
            definition,
            &Workflow::read(definition).unwrap(),
            subscriptions,
        )
    }

    fn read(definition: &Value) -> (String, String) {
        reading(definition, &Workflow::read(definition).unwrap(), &[])
    }

    fn create(title: &str) -> Value {
        json!({"assignee": "owner", "title": title, "category": "c", "data": {}})
    }

    fn note(name: &str) -> Value {
        json!({"id": name, "output": {name: "True"}})
    }

    #[test]
    fn the_trigger_lists_every_kind_and_a_call_or_a_wait_says_what_it_does() {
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
        let definition = flow(json!([
            {"id": "c", "call": {"workflow": "tri", "arguments": {}}},
            {"id": "s", "schedule": {"in_minutes": 15}}
        ]));
        let graph = drawn(&definition, &subscriptions);
        assert_eq!(graph.nodes[0].label, "mail.received@1, demo.reading@2");
        let steps: Vec<_> = graph.nodes[1..]
            .iter()
            .map(|node| (node.kind.as_str(), node.label.as_str()))
            .collect();
        assert_eq!(
            steps,
            [
                ("call", "lance le workflow tri"),
                ("schedule", "attend 15 minutes")
            ]
        );
    }

    #[test]
    fn a_task_step_reads_as_the_task_it_creates() {
        let subscriptions = [KindRef {
            kind: "demo.invoice".into(),
            version: 1,
        }];
        let definition = flow(json!([{"id": "invoice_task", "task": {"create": {
            "assignee": "owner", "title": "event.payload.subject", "category": "factures", "data": {}
        }}}]));
        let graph = drawn(&definition, &subscriptions);
        assert_eq!(graph.nodes[1].kind, "task");
        assert_eq!(graph.nodes[1].label, "tâche « [subject] » (factures)");
        assert_eq!(
            said(&definition, &subscriptions),
            "Quand un événement demo.invoice@1 arrive : vous crée la tâche « [subject] »."
        );
    }

    #[test]
    fn a_native_tool_step_reads_as_its_exact_tool() {
        let definition = flow(json!([{"id": "page", "tool": {"native": "read",
            "arguments": {"path": "'notes.md'"},
            "text": {"max_bytes": 10, "too_long": "refuse"}}}]));
        assert_eq!(drawn(&definition, &[]).nodes[1].label, "outil natif read");
        assert_eq!(
            said(&definition, &[]),
            "Quand un autre workflow l’appelle : lit avec l’outil read."
        );
    }

    #[test]
    fn an_if_step_draws_its_two_arms_and_reads_as_both() {
        let definition = flow(json!([
            {"id": "check", "if": "'urgent' in event.payload.text", "then": [
                {"id": "urgent", "output": {"urgent": "True"}}
            ], "else": []},
            {"id": "after", "output": {"done": "True"}}
        ]));
        let graph = drawn(&definition, &[]);
        assert_eq!(graph.nodes[1].kind, "if");
        assert_eq!(graph.nodes[1].label, "si 'urgent' in event.payload.text");
        let edges: Vec<_> = graph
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
            said(&definition, &[]),
            "Quand un autre workflow l’appelle : si text contient « urgent », note urgent : vrai. Ensuite, dans tous les cas, note done : vrai."
        );
    }

    #[test]
    fn nested_branches_draw_one_edge_per_arm_and_join_the_next_step() {
        let definition = flow(json!([
            {"id": "kind", "decide": {"question": "q", "answers": {
                "yes": [{"id": "out1", "output": {"matched": "True"}}],
                "unsure": []
            }}},
            {"id": "after", "output": {"done": "True"}}
        ]));
        let edges: Vec<_> = drawn(&definition, &[])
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
            said(&definition, &[]),
            "Quand un autre workflow l’appelle : demande à un modèle « q » : si yes, note matched : vrai. Ensuite, dans tous les cas, note done : vrai."
        );
    }

    /// Each kind of step, with the words that must be read for it wherever it stands.
    fn kinds_of_step() -> Vec<(Value, &'static str)> {
        let step = |kind: &str, value: Value| json!({"id": "k", kind: value});
        let task = |more: Value| {
            let mut task = create("'Payer'");
            task.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            json!({"id": "k", "task": {"create": task}})
        };
        let tool = |mut tool: Value| {
            tool["arguments"] = json!({});
            json!({"id": "k", "tool": tool})
        };
        let fields = json!({"r": {"type": "string"}});
        let seen = |mode: &str| step("seen", json!({"set": "s", "key": "'k'", "mode": mode}));
        let wait = |schedule: Value| step("schedule", schedule);
        vec![
            (
                step("output", json!({"n": "e.x + 1", "ok": "False"})),
                "note le résultat n et ok : faux",
            ),
            (task(json!({})), "vous crée la tâche « Payer »"),
            (
                task(json!({"assignee": "persona:shopper"})),
                "confie à Shopper la tâche « Payer »",
            ),
            (
                task(json!({"waiting_for": {"ref": "'42'"}})),
                "vous crée la tâche « Payer », en attente",
            ),
            (
                step(
                    "task",
                    json!({"update": "a.task_id", "state": "'done'", "revision": "1"}),
                ),
                "passe une tâche à « Terminée »",
            ),
            (
                step("task", json!({"find": {"category": "'c'"}})),
                "cherche une tâche",
            ),
            (
                tool(json!({"server": "banque", "name": "lire", "result": fields})),
                "appelle l’outil lire de banque",
            ),
            (
                tool(json!({"native": "read", "text": {"max_bytes": 1, "too_long": "refuse"}})),
                "lit avec l’outil read",
            ),
            (
                step(
                    "agent",
                    json!({"goal": "Résume.", "arguments": {}, "tools": [], "max_turns": 1,
                        "max_output_tokens": 100, "timeout_s": 30}),
                ),
                "demande à son persona « Résume »",
            ),
            (
                step(
                    "transform",
                    json!({"program": "1", "arguments": {}, "result": fields}),
                ),
                "fait un calcul",
            ),
            (seen("add"), "retient ce qu’il a vu"),
            (seen("check"), "vérifie s’il l’a déjà vu"),
            (
                step("call", json!({"workflow": "tri", "arguments": {}})),
                "lance le workflow tri",
            ),
            (wait(json!({"in_minutes": 15})), "attend 15 minutes"),
            (
                wait(json!({"in_minutes": 1530})),
                "attend 1 jour, 1 heure et 30 minutes",
            ),
            (
                wait(json!({"at": "'2026-12-22T09:00:00+01:00'"})),
                "attend jusqu’au 22 décembre 2026 à 09:00 (UTC+01:00)",
            ),
            (
                wait(json!({"at": "e.when"})),
                "attend jusqu’à une date connue à ce moment-là",
            ),
            (
                step(
                    "ask",
                    json!({"context": "1", "options": ["oui", "non"],
                        "on_answer": {"oui": [], "non": []}, "on_refused": []}),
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
                step(
                    "find_tasks",
                    json!({"category": "'c'", "none": [], "one": [], "several": []}),
                ),
                "cherche une tâche",
            ),
        ]
    }

    #[test]
    fn every_kind_of_step_reads_in_every_place_and_where_the_place_ends() {
        let end = json!({"id": "end", "output": {"fin": "True"}});
        let ask = |answer: &Value, refused: &Value| {
            json!({"ask": {"context": "1", "options": ["a"], "on_answer": {"a": answer},
                "on_refused": refused}})
        };
        for (step, words) in kinds_of_step() {
            let one = json!([step]);
            for (place, before, after) in [
                (
                    json!({"if": "e.x", "then": one, "else": []}),
                    "Si x est vrai, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"if": "e.x", "then": [note("z")], "else": one}),
                    "Si x est vrai, note z : vrai ; sinon, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"decide": {"question": "q", "answers": {"a": one, "unsure": []}}}),
                    "Demande à un modèle « q » : si a, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    ask(&one, &json!([])),
                    "Vous demande de choisir (a) : si a, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    ask(&json!([]), &one),
                    "Vous demande de choisir (a) : si vous refusez ou ne répondez pas, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"find_tasks": {"category": "'c'", "none": [], "one": [],
                        "several": one}}),
                    "Cherche une tâche : si plusieurs correspondent, ",
                    ". Ensuite, dans tous les cas, note fin : vrai.",
                ),
                (
                    json!({"loop": {"over": "e.l", "max": 20, "as": "item", "do": one}}),
                    "Pour chaque élément (20 au plus) : ",
                    ". Ensuite, une fois tous les éléments passés, note fin : vrai.",
                ),
            ] {
                let mut place = place;
                place["id"] = json!("p");
                let definition = flow(json!([place, end]));
                let (_, does) = read(&definition);
                assert!(does.starts_with(before), "{does}");
                assert!(
                    does[before.len()..]
                        .trim_start_matches('(')
                        .starts_with(words),
                    "{does}"
                );
                assert!(does.ends_with(after), "{does}");
            }
            let mut callable = flow(one);
            callable["callable"] = json!({"description": "d",
                "input": {"type": "object", "properties": {}}, "allow": ["budget"]});
            let (starts, does) = read(&callable);
            assert_eq!(starts, "Appelable par budget");
            assert_eq!(does, format!("{}.", capitalised(words)));
        }
    }

    #[test]
    fn a_branch_inside_a_branch_stands_in_brackets() {
        let inner = json!({"id": "i", "if": "e.y", "then": [note("a")], "else": [note("b")]});
        let definition = flow(json!([
            {"id": "o", "if": "e.x", "then": [inner, note("c")], "else": [note("d")]}, note("fin")]));
        assert_eq!(
            read(&definition).1,
            "Si x est vrai, (si y est vrai, note a : vrai ; sinon, note b : vrai), puis note c : vrai ; \
             sinon, note d : vrai. Ensuite, dans tous les cas, note fin : vrai."
        );
    }

    #[test]
    fn a_choice_that_leads_to_nothing_needs_no_brackets() {
        let pick = |q: &str| json!({"id": q, "decide": {"question": q, "answers": {"oui": [], "unsure": []}}});
        let definition = flow(json!([{"id": "l",
            "loop": {"over": "e.l", "max": 2, "as": "item", "do": [pick("a"), pick("b")]}}]));
        assert_eq!(
            read(&definition).1,
            "Pour chaque élément (2 au plus) : demande à un modèle « a », puis demande à un modèle « b »."
        );
    }

    #[test]
    fn a_character_that_reorders_a_sentence_is_written_out() {
        let title = "'Payer \u{202e}tnatnom\u{200b}'";
        let definition = flow(json!([{"id": "a", "task": {"create": create(title)}}]));
        assert_eq!(
            said(&definition, &[]),
            "Quand un autre workflow l’appelle : vous crée la tâche « Payer ⟨U+202E⟩tnatnom⟨U+200B⟩ »."
        );
    }

    #[test]
    fn a_callable_contract_without_a_subscription_reads_as_its_allowed_and_pinned_personas() {
        let steps = json!([{"id": "s", "output": {"done": "True"}}]);
        let mut definition = flow(steps.clone());
        definition["callable"] = json!({
            "description": "Classe un document",
            "input": {"type": "object", "properties": {}},
            "allow": ["bosco", "budget"],
            "pin": ["bosco"]
        });
        assert_eq!(
            drawn(&definition, &[]).nodes[0].label,
            "Appelable par bosco, budget (épinglé pour bosco)"
        );
        assert_eq!(
            said(&definition, &[]),
            "Appelable par bosco, budget (épinglé pour bosco) : note done : vrai."
        );
        // Without callable, an empty subscription keeps its existing wording.
        assert_eq!(
            said(&flow(steps), &[]),
            "Quand un autre workflow l’appelle : note done : vrai."
        );
    }

    #[test]
    fn a_transform_step_reads_as_its_program_and_projected_data() {
        let definition = flow(json!([{"id": "shape", "transform": {
            "program": "n = len(source['text'].split())\n{'n': n}",
            "arguments": {"text": "event.payload.text"},
            "result": {"n": {"type": "integer"}}
        }}]));
        let graph = drawn(&definition, &[]);
        assert_eq!(graph.nodes[1].kind, "transform");
        assert_eq!(
            graph.nodes[1].label,
            "transformation N1 « n = len(source['text'].split()) » (données : text)"
        );
        assert_eq!(
            said(&definition, &[]),
            "Quand un autre workflow l’appelle : fait un calcul."
        );
        // A program without arguments reads as importing nothing.
        let bare = flow(json!([{"id": "s", "transform": {
            "program": "{'n': 1}", "arguments": {}, "result": {"n": {"type": "integer"}}
        }}]));
        assert_eq!(
            said(&bare, &[]),
            "Quand un autre workflow l’appelle : fait un calcul."
        );
    }
}
