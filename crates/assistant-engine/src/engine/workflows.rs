//! A workflow definition as the owner reads it: one sentence and a graph, both computed from its
//! nested blocks (technical specification 3, section 2: a sequence of steps whose branches contain
//! their own blocks).

use assistant_api::web::{Graph, GraphEdge, GraphNode, KindRef, OutputDeclaration};
use serde_json::Value;

/// The graph's trigger node. `event` is a reserved step id, so no step can take it.
const TRIGGER: &str = "event";

/// The step executors the workflow schema defines a shape for; any other step is `unknown`.
const EXECUTORS: [&str; 11] = [
    "output",
    "task",
    "if",
    "loop",
    "tool",
    "agent",
    "decide",
    "ask",
    "find_tasks",
    "transform",
    "seen",
];

/// What a step does: the key naming its executor, never another field of the step.
fn executor(step: &Value) -> &'static str {
    EXECUTORS
        .into_iter()
        .find(|key| step.get(key).is_some())
        .unwrap_or("unknown")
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
fn label(step: &Value, persona: &str) -> String {
    if let Some(agent) = step.get("agent") {
        let tools = agent["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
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
            "tâche « {} » ({})",
            create["title"].as_str().unwrap_or("?"),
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

/// `text` with its first letter in capitals.
fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The task and revision of the definition's one owner-completion subscription.
fn owner_done(definition: &Value) -> Option<(String, u64)> {
    assistant_core::definitions::validator::owner_done_binding(definition)
}

/// The source and generation of the definition's one webhook subscription.
fn webhook(definition: &Value) -> Option<(String, i64)> {
    assistant_core::definitions::validator::webhook_binding(definition)
}

/// How a webhook workflow starts, for its card and its graph: the source, its generation, that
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

/// A block's steps in order, a branch with what each of its arms does.
fn steps_sentence(block: &Value, persona: &str) -> String {
    let steps: Vec<String> = block
        .as_array()
        .into_iter()
        .flatten()
        .map(|step| match executor(step) {
            "output" => format!("écrit {}", label(step, persona)),
            "task" => format!("vous crée une {}", label(step, persona)),
            "tool" => format!("appelle l’{}", label(step, persona)),
            "agent" => format!("demande au {}", label(step, persona)),
            "transform" => format!(
                "transforme les données {} (programme N1)",
                transform_arguments(&step["transform"])
            ),
            "seen" => format!(
                "mémoire « {} » ({})",
                step["seen"]["set"].as_str().unwrap_or("?"),
                step["seen"]["mode"].as_str().unwrap_or("?")
            ),
            "decide" => {
                let branches = named(&step["decide"]["answers"]).into_iter().map(|(name, body)| {
                    let text = steps_sentence(body, persona);
                    format!("{name} : {}", if text.is_empty() { "rien" } else { &text })
                }).collect::<Vec<_>>().join(" ; ");
                let model = step["model"].as_str().unwrap_or("?");
                let arguments = step["decide"]["arguments"].as_object().map(|args| args.iter().map(|(name, value)| format!("{name} = {}", value.as_str().unwrap_or("?"))).collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty()).unwrap_or_else(|| "aucune".into());
                format!("décision « {} » par {model} (données : {arguments} ; prix et coût indisponibles) : {branches}", step["decide"]["question"].as_str().unwrap_or("?"))
            }
            "loop" => format!(
                "répète sur {} (maximum {} éléments) : {}",
                step["loop"]["over"].as_str().unwrap_or("?"),
                step["loop"]["max"],
                steps_sentence(&step["loop"]["do"], persona)
            ),
            "if" => {
                let arm = |name: &str| match steps_sentence(&step[name], persona) {
                    text if text.is_empty() => "rien".to_owned(),
                    text => text,
                };
                format!(
                    "{} : {} ; sinon : {}",
                    label(step, persona),
                    arm("then"),
                    arm("else")
                )
            }
            other => format!("étape {other} « {} »", id(step)),
        })
        .collect();
    steps.join(", puis ")
}

/// The definition in one sentence: what starts it, then each step in order, a branch with both
/// of its arms.
pub(super) fn sentence(definition: &Value, subscriptions: &[KindRef]) -> String {
    let trigger = if let Some(at) = clock(definition) {
        format!("Une fois, à {at}")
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
    };
    format!(
        "{trigger} : {}.",
        steps_sentence(
            &definition["steps"],
            definition["persona"].as_str().unwrap_or("?")
        )
    )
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
        assert_eq!(
            drawn.nodes[1].label,
            "tâche « event.payload.subject » (factures)"
        );
        assert_eq!(
            sentence(&definition, &subscriptions),
            "Quand un événement demo.invoice@1 arrive : vous crée une tâche « event.payload.subject » (factures)."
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
            "Quand un autre workflow l’appelle : appelle l’outil natif read."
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
            "Quand un autre workflow l’appelle : si 'urgent' in event.payload.text : écrit urgent = True ; sinon : rien, puis écrit done = True."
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
            "Quand un autre workflow l’appelle : décision « q » par ? (données : aucune ; prix et coût indisponibles) : unsure : rien ; yes : écrit matched = True, puis écrit done = True."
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
            "Appelable par coordinator, budget (épinglé pour coordinator) : écrit done = True."
        );
        // Without callable, an empty subscription keeps its existing wording.
        let plain = json!({"steps": [{"id": "s", "output": {"done": "True"}}]});
        assert_eq!(
            sentence(&plain, &[]),
            "Quand un autre workflow l’appelle : écrit done = True."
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
            "Quand un autre workflow l’appelle : transforme les données text (programme N1)."
        );
        // A program without arguments reads as importing nothing.
        let bare = json!({"steps": [{"id": "s", "transform": {
            "program": "{'n': 1}", "arguments": {}, "result": {"n": {"type": "integer"}}
        }}]});
        assert_eq!(
            sentence(&bare, &[]),
            "Quand un autre workflow l’appelle : transforme les données aucune (programme N1)."
        );
    }
}
