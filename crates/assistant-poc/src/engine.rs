use std::collections::BTreeMap;

use assistant_core::n0::{
    check::{Scope, check, check_condition},
    eval::{Env, Limits, evaluate},
    schema::{Type, from_schema},
    syntax::{Limits as ParseLimits, parse},
    value::Value,
};
use serde_json::{Value as JsonValue, json};

use crate::{AppState, Step, Workflow};

#[cfg(test)]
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

pub fn run(state: &mut AppState, kind: &str, payload: &JsonValue) {
    state.trace.clear();
    run_inner(state, kind, payload);
    finish(state);
}

fn run_inner(state: &mut AppState, kind: &str, payload: &JsonValue) {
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
fn finish(state: &mut AppState) {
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
