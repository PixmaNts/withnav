//! PROTOTYPE workflow engine for `assistant-poc`: the workflow format, its validation before
//! approval, and the run of one event through the active workflow with N0 conditions and
//! arguments, simulated tools (`notify`, `create_task`, `complete_task`) and a step-by-step trace.
//!
//! The engine knows nothing of HTTP, mail or persistence: the server hands it a [`State`], and
//! saves and serves what the run left in it.

use std::collections::BTreeMap;

use assistant_core::n0::{
    check::{Scope, check, check_condition},
    eval::{Env, Limits, evaluate},
    schema::{Type, from_schema},
    syntax::{Limits as ParseLimits, parse},
    value::Value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub schema: JsonValue,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub when: Option<String>,
    pub tool: String,
    pub args: JsonValue,
}

/// What a run reads and changes: the active workflows (one per event kind), the simulated
/// notifications and tasks, which accumulate across runs, and the trace of the last run only.
#[derive(Clone, Debug, Default, Serialize)]
pub struct State {
    pub workflows: Vec<Workflow>,
    pub outbox: Vec<JsonValue>,
    pub tasks: Vec<JsonValue>,
    pub trace: Vec<JsonValue>,
}

/// The owner marks the task `id` done (`done`) or open again, outside any workflow run: no
/// trace entry, no notification. `None` when no task has that id; otherwise whether its status
/// changed, so that asking for the status it already has is a no-op the caller does not log.
pub fn set_task_done(state: &mut State, id: &str, done: bool) -> Option<bool> {
    let task = state.tasks.iter_mut().find(|t| t["id"] == id)?;
    let status = if done { "done" } else { "open" };
    if task["status"] == status {
        return Some(false);
    }
    task["status"] = json!(status);
    Some(true)
}

/// The bundled invoice and receipt workflows.
#[cfg(any(test, feature = "test-support"))]
pub fn examples() -> Vec<Workflow> {
    [
        include_str!("../workflows/invoice.json"),
        include_str!("../workflows/receipt.json"),
    ]
    .into_iter()
    .map(|text| serde_json::from_str(text).expect("bundled workflow JSON is valid"))
    .collect()
}

// Check every step before approval, including steps whose condition might be false at runtime.
pub fn validate(workflow: &Workflow) -> Vec<String> {
    let mut errors = Vec::new();
    if !["mail", "invoice", "receipt"].contains(&workflow.kind.as_str()) {
        errors.push("kind invalide : types autorisés : mail, invoice, receipt".into());
    }
    if workflow.id.trim().is_empty()
        || workflow.name.trim().is_empty()
        || workflow.kind.trim().is_empty()
    {
        errors.push("id, name et kind doivent être renseignés".into());
    }
    if workflow.steps.is_empty() {
        errors.push("le workflow doit contenir au moins une action".into());
    }
    let ty = match from_schema(&workflow.schema) {
        Ok(ty @ Type::Object(_)) => ty,
        Ok(_) => {
            errors.push("le schéma de l'événement doit être un objet".into());
            return errors;
        }
        Err(e) => {
            errors.push(format!("schéma : {e}"));
            return errors;
        }
    };
    let scope = Scope::new(BTreeMap::from([("fields".into(), ty)]))
        .expect("fields is not a reserved N0 name");
    for step in &workflow.steps {
        if step.id.trim().is_empty() {
            errors.push("une action n'a pas d'identifiant".into());
        }
        if let Some(condition) = &step.when {
            let checked = parse(condition, &ParseLimits::default())
                .and_then(|expr| check_condition(&expr, &scope));
            if let Err(e) = checked {
                errors.push(format!("action {} condition : {e}", step.id));
            }
        }
        let expected: &[(&str, bool, bool)] = match step.tool.as_str() {
            "notify" => &[("owner", false, true), ("text", false, true)],
            "create_task" => &[
                ("title", false, true),
                ("amount", true, false),
                ("vendor", false, false),
            ],
            "complete_task" => &[("task_id", false, true)],
            _ => {
                errors.push(format!("action {} : outil inconnu {}", step.id, step.tool));
                continue;
            }
        };
        let Some(args) = step.args.as_object() else {
            errors.push(format!("action {} : args doit être un objet", step.id));
            continue;
        };
        for (name, numeric, required) in expected {
            let Some(arg) = args.get(*name) else {
                if *required {
                    errors.push(format!("action {} : argument {name} manquant", step.id));
                }
                continue;
            };
            let valid = if let Some(expr) = arg
                .as_object()
                .filter(|o| o.len() == 1 && o.contains_key("n0"))
            {
                match expr["n0"].as_str() {
                    Some(text) => match parse(text, &ParseLimits::default())
                        .and_then(|expr| check(&expr, &scope))
                    {
                        Ok(ty) => {
                            if *numeric {
                                matches!(ty, Type::Int | Type::Number)
                            } else {
                                matches!(ty, Type::Str | Type::Enum(_))
                            }
                        }
                        Err(e) => {
                            errors.push(format!("action {} argument {name} : {e}", step.id));
                            continue;
                        }
                    },
                    None => false,
                }
            } else if *numeric {
                arg.is_number()
            } else {
                arg.is_string()
            };
            if !valid {
                errors.push(format!(
                    "action {} : argument {name} doit être {}",
                    step.id,
                    if *numeric { "un nombre" } else { "une chaîne" }
                ));
            }
        }
        // Even unused arguments are evaluated by the engine, so validate their expressions too.
        for (name, arg) in args {
            if expected.iter().any(|(key, _, _)| *key == name) {
                continue;
            }
            if let Some(expr) = arg
                .as_object()
                .filter(|o| o.len() == 1 && o.contains_key("n0"))
            {
                match expr["n0"].as_str() {
                    Some(text) => {
                        if let Err(e) = parse(text, &ParseLimits::default())
                            .and_then(|expr| check(&expr, &scope))
                        {
                            errors.push(format!("action {} argument {name} : {e}", step.id));
                        }
                    }
                    None => errors.push(format!("action {} : expression {name} invalide", step.id)),
                }
            }
        }
    }
    errors
}

/// Runs `payload` as an event of `kind` through the active workflow of that kind. Replaces the
/// trace with this run's steps, ended by a `final_state` entry; a validation, evaluation or tool
/// error is traced and stops the run, keeping the effects of the steps before it.
pub fn run(state: &mut State, kind: &str, payload: &JsonValue) {
    state.trace.clear();
    run_inner(state, kind, payload);
    finish(state);
}

fn run_inner(state: &mut State, kind: &str, payload: &JsonValue) {
    let Some(workflow) = state.workflows.iter().find(|w| w.kind == kind).cloned() else {
        state.trace.push(
            json!({"status":"error","kind":kind,"message":"no workflow handles this event kind"}),
        );
        return;
    };
    let ty = match from_schema(&workflow.schema) {
        Ok(ty) => ty,
        Err(e) => {
            state.trace.push(error("validation", None, e.to_string()));
            return;
        }
    };
    let fields = match Value::from_json(payload, &ty) {
        Ok(v) => v,
        Err(e) => {
            state.trace.push(error("validation", None, e.to_string()));
            return;
        }
    };
    let env = Env::new(
        BTreeMap::from([("fields".into(), fields)]),
        time::OffsetDateTime::now_utc(),
    );
    for step in workflow.steps {
        if let Some(condition) = &step.when {
            let expression = match parse(condition, &ParseLimits::default()) {
                Ok(e) => e,
                Err(e) => {
                    state
                        .trace
                        .push(error("validation", Some(&step.id), e.to_string()));
                    break;
                }
            };
            let scope = match Scope::new(BTreeMap::from([("fields".into(), ty.clone())])) {
                Ok(s) => s,
                Err(e) => {
                    state
                        .trace
                        .push(error("validation", Some(&step.id), e.to_string()));
                    break;
                }
            };
            if let Err(e) = check_condition(&expression, &scope) {
                state
                    .trace
                    .push(error("validation", Some(&step.id), e.to_string()));
                break;
            }
            let condition_result = match evaluate(&expression, &env, &Limits::default()) {
                Ok(Value::Bool(result)) => {
                    if !result {
                        state.trace.push(json!({"step":step.id,"status":"skipped","condition":condition,"condition_result":false,"args":null,"output":null}));
                        continue;
                    }
                    result
                }
                Ok(_) => {
                    state.trace.push(error(
                        "evaluation",
                        Some(&step.id),
                        "condition did not produce boolean".into(),
                    ));
                    break;
                }
                Err(e) => {
                    state
                        .trace
                        .push(error("evaluation", Some(&step.id), e.to_string()));
                    break;
                }
            };
            state.trace.push(json!({"step":step.id,"status":"condition","condition":condition,"condition_result":condition_result,"args":null,"output":null}));
        }
        let condition_result = step.when.as_ref().map(|_| true);
        let args = match evaluated_args(&step, &ty, &env) {
            Ok(v) => v,
            Err(message) => {
                state
                    .trace
                    .push(error("validation", Some(&step.id), message));
                break;
            }
        };
        let condition = step.when.as_deref();
        match step.tool.as_str() {
            "notify" => {
                if !args["owner"].is_string() || !args["text"].is_string() {
                    state.trace.push(error(
                        "validation",
                        Some(&step.id),
                        "notify requires string owner and text".into(),
                    ));
                    break;
                }
                let result = json!({"delivered":true,"owner":args["owner"],"text":args["text"]});
                state.outbox.push(result.clone());
                let trace = tool_trace(&step, condition, condition_result, args, result);
                state.trace.push(trace);
            }
            "create_task" => {
                if !args["title"].is_string()
                    || args.get("amount").is_some_and(|v| !v.is_number())
                    || args.get("vendor").is_some_and(|v| !v.is_string())
                {
                    state.trace.push(error(
                        "validation",
                        Some(&step.id),
                        "create_task requires a string title and optional numeric amount and string vendor"
                            .into(),
                    ));
                    break;
                }
                let result = json!({"id":format!("task-{}",state.tasks.len()+1),"status":"open"});
                let mut task = json!({"id":result["id"],"title":args["title"],"status":"open"});
                for field in ["amount", "vendor"] {
                    if let Some(value) = args.get(field) {
                        task[field] = value.clone();
                    }
                }
                state.tasks.push(task);
                state
                    .trace
                    .push(tool_trace(&step, condition, condition_result, args, result));
            }
            "complete_task" => {
                if !args["task_id"].is_string() {
                    state.trace.push(error(
                        "validation",
                        Some(&step.id),
                        "complete_task requires string task_id".into(),
                    ));
                    break;
                }
                let id = &args["task_id"];
                if let Some(task) = state.tasks.iter_mut().find(|t| t["id"] == *id) {
                    task["status"] = json!("done");
                    let result = json!({"id":id,"status":"done"});
                    state
                        .trace
                        .push(tool_trace(&step, condition, condition_result, args, result));
                } else {
                    state.trace.push(error(
                        "tool",
                        Some(&step.id),
                        format!("task {id} was not found"),
                    ));
                    break;
                }
            }
            tool => {
                state.trace.push(error(
                    "tool",
                    Some(&step.id),
                    format!("unknown fake tool `{tool}`"),
                ));
                break;
            }
        }
    }
}

fn tool_trace(
    step: &Step,
    condition: Option<&str>,
    condition_result: Option<bool>,
    args: JsonValue,
    output: JsonValue,
) -> JsonValue {
    json!({"step":step.id,"status":"completed","tool":step.tool,"condition":condition,"condition_result":condition_result,"args":args,"output":output})
}
fn finish(state: &mut State) {
    let snapshot = json!({"status":"final_state","outbox":state.outbox,"tasks":state.tasks});
    state.trace.push(snapshot);
}

fn evaluated_args(
    step: &Step,
    ty: &assistant_core::n0::schema::Type,
    env: &Env,
) -> Result<JsonValue, String> {
    let scope =
        Scope::new(BTreeMap::from([("fields".into(), ty.clone())])).map_err(|e| e.to_string())?;
    let mut out = serde_json::Map::new();
    for (key, value) in step.args.as_object().ok_or("step args must be an object")? {
        if let Some(object) = value
            .as_object()
            .filter(|o| o.len() == 1 && o.contains_key("n0"))
        {
            let text = object["n0"]
                .as_str()
                .ok_or("n0 expression must be a string")?;
            let expr = parse(text, &ParseLimits::default()).map_err(|e| e.to_string())?;
            check(&expr, &scope).map_err(|e| e.to_string())?;
            out.insert(
                key.clone(),
                evaluate(&expr, env, &Limits::default())
                    .and_then(|v| v.to_json())
                    .map_err(|e| e.to_string())?,
            );
        } else {
            out.insert(key.clone(), value.clone());
        }
    }
    Ok(JsonValue::Object(out))
}

fn error(stage: &str, step: Option<&str>, message: String) -> JsonValue {
    json!({"status":"error","stage":stage,"step":step,"message":message})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_examples() -> State {
        State {
            workflows: examples(),
            ..State::default()
        }
    }

    #[test]
    fn bundled_examples_are_valid() {
        for workflow in examples() {
            assert_eq!(validate(&workflow), Vec::<String>::new(), "{}", workflow.id);
        }
    }

    #[test]
    fn validation_reports_kind_tool_and_argument_errors() {
        let workflow: Workflow = serde_json::from_value(json!({
            "id": "w", "name": "W", "kind": "other",
            "schema": {"type":"object","required":["amount"],"properties":{"amount":{"type":"number"}}},
            "steps": [
                {"id":"a","when":"fields.amount","tool":"notify","args":{"owner":"me"}},
                {"id":"b","when":null,"tool":"pay","args":{}},
                {"id":"c","when":null,"tool":"create_task","args":{"title":{"n0":"fields.amount"}}}
            ]
        }))
        .unwrap();
        let errors = validate(&workflow);
        assert!(
            errors.iter().any(|e| e.starts_with("kind invalide")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.starts_with("action a condition")),
            "{errors:?}"
        );
        assert!(
            errors.contains(&"action a : argument text manquant".into()),
            "{errors:?}"
        );
        assert!(
            errors.contains(&"action b : outil inconnu pay".into()),
            "{errors:?}"
        );
        assert!(
            errors.contains(&"action c : argument title doit être une chaîne".into()),
            "{errors:?}"
        );
    }

    #[test]
    fn non_object_schema_is_refused() {
        let workflow: Workflow = serde_json::from_value(json!({
            "id": "w", "name": "W", "kind": "mail", "schema": {"type":"string"},
            "steps": [{"id":"a","when":null,"tool":"notify","args":{"owner":"o","text":"t"}}]
        }))
        .unwrap();
        assert_eq!(
            validate(&workflow),
            vec!["le schéma de l'événement doit être un objet".to_string()]
        );
    }

    #[test]
    fn event_without_workflow_is_traced_as_error() {
        let mut state = State::default();
        run(&mut state, "mail", &json!({}));
        assert_eq!(state.trace.len(), 2);
        assert_eq!(state.trace[0]["status"], "error");
        assert_eq!(state.trace[0]["kind"], "mail");
        assert_eq!(state.trace[1]["status"], "final_state");
    }

    #[test]
    fn owner_closes_and_reopens_tasks_idempotently() {
        let mut state = with_examples();
        run(
            &mut state,
            "invoice",
            &json!({"amount": 125, "vendor": "Acme"}),
        );
        let trace = state.trace.clone();
        let outbox = state.outbox.len();
        assert_eq!(set_task_done(&mut state, "task-1", true), Some(true));
        assert_eq!(state.tasks[0]["status"], "done");
        assert_eq!(set_task_done(&mut state, "task-1", true), Some(false));
        assert_eq!(set_task_done(&mut state, "task-1", false), Some(true));
        assert_eq!(state.tasks[0]["status"], "open");
        assert_eq!(set_task_done(&mut state, "task-1", false), Some(false));
        assert_eq!(set_task_done(&mut state, "task-9", true), None);
        assert_eq!(state.trace, trace);
        assert_eq!(state.outbox.len(), outbox);
        // A reopened task can still be completed by a workflow.
        run(&mut state, "receipt", &json!({"task_id": "task-1"}));
        assert_eq!(state.tasks[0]["status"], "done");
    }

    #[test]
    fn unknown_task_stops_the_run() {
        let mut state = with_examples();
        run(&mut state, "receipt", &json!({"task_id": "task-9"}));
        assert_eq!(state.trace[0]["stage"], "tool");
        assert_eq!(state.trace[0]["message"], "task \"task-9\" was not found");
        assert!(state.tasks.is_empty());
    }

    #[test]
    fn invoice_then_receipt_smoke() {
        let mut state = with_examples();
        run(
            &mut state,
            "invoice",
            &json!({"amount": 125, "vendor":"Acme"}),
        );
        let notify = state.trace.iter().find(|e| e["tool"] == "notify").unwrap();
        assert_eq!(notify["condition_result"], true);
        assert_eq!(notify["condition"], "fields.amount >= 100");
        assert_eq!(notify["args"]["owner"], "owner");
        assert_eq!(notify["args"]["text"], "Invoice received");
        assert_eq!(notify["output"]["delivered"], true);
        assert_eq!(state.outbox.len(), 1);
        assert_eq!(state.tasks.len(), 1);
        assert_eq!(state.tasks[0]["title"], "Invoice review");
        let create_task = state
            .trace
            .iter()
            .find(|e| e["tool"] == "create_task")
            .unwrap();
        assert_eq!(create_task["args"]["title"], "Invoice review");
        assert_eq!(create_task["output"]["id"], "task-1");
        assert_eq!(create_task["args"]["vendor"], "Acme");
        run(
            &mut state,
            "invoice",
            &json!({"amount": 50, "vendor":"Acme"}),
        );
        assert_eq!(state.trace[0]["condition_result"], false);
        assert_eq!(state.trace[0]["status"], "skipped");
        assert_eq!(state.trace[0]["condition"], "fields.amount >= 100");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
        assert_eq!(state.outbox.len(), 1);
        run(
            &mut state,
            "invoice",
            &json!({"amount":"invalid","vendor":"Acme"}),
        );
        assert_eq!(state.trace[0]["status"], "error");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
        let id = state.tasks[0]["id"].clone();
        run(&mut state, "receipt", &json!({"task_id": id}));
        assert_eq!(state.tasks[0]["status"], "done");
        let complete = state
            .trace
            .iter()
            .find(|e| e["status"] == "completed" && e["tool"] == "complete_task")
            .unwrap();
        assert_eq!(complete["output"]["status"], "done");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
    }
}
