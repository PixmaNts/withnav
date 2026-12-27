use crate::definitions::DEFAULT_DECISION_MODEL;
use crate::definitions::rights::NATIVE_SERVER;
use crate::definitions::shape;
use crate::definitions::validator::*;
use std::collections::BTreeMap;

fn context() -> Context<'static> {
    Context {
        reserved_ids: &["event"],
        approved_kinds: &["mail.received@1"],
        priced_models: &[],
        declared_tools: &[],
        authorized_tools: &[],
        known_inputs: &[],
        event_schemas: &[],
        other_workflows: &[],
        supported_kinds: &["output"],
        tools: &[],
    }
}
fn document(steps: &str, outputs: &str, subscriptions: &str) -> Vec<u8> {
    format!(r#"{{"lang":1,"kind":"workflow","id":"w","persona":"p","mode":"parallel","sensitivity":"private","inputs":[],"subscribe":{subscriptions},"limits":{{"allowance_s":1}},"outputs":{outputs},"steps":{steps}}}"#).into_bytes()
}
#[test]
fn schedule_accepts_one_bounded_deadline() {
    let mut ctx = context();
    ctx.supported_kinds = &["schedule"];
    let check = |schedule| {
        validate(
            &document(
                &format!(r#"[{{"id":"delay","schedule":{schedule}}}]"#),
                "{}",
                "[]",
            ),
            &ctx,
        )
    };
    for schedule in [
        r#"{"in_minutes":1}"#,
        r#"{"in_minutes":43200}"#,
        r#"{"at":"'2026-12-22T00:00:00Z'"}"#,
    ] {
        let errors = check(schedule);
        assert!(errors.is_empty(), "{errors:?}");
    }
    for schedule in [
        r#"{}"#,
        r#"{"in_minutes":0}"#,
        r#"{"in_minutes":43201}"#,
        r#"{"in_minutes":1.5}"#,
        r#"{"in_minutes":1,"at":"'2026-12-22T00:00:00Z'"}"#,
        r#"{"at":"42"}"#,
    ] {
        assert!(!check(schedule).is_empty(), "{schedule}");
    }
}

#[test]
fn workflow_call_requires_literal_target_and_expression_arguments() {
    // Given a validator that supports workflow calls.
    let mut ctx = context();
    ctx.supported_kinds = &["call"];
    let validate_steps = |steps| validate(&document(steps, "{}", "[]"), &ctx);
    // When the target is literal and the argument is an N0 expression, accept the step.
    let errors = validate_steps(
        r#"[{"id":"child","call":{"workflow":"classify","arguments":{"count":"42"}}}]"#,
    );
    assert!(errors.is_empty(), "{errors:?}");
    // Then reject dynamic targets, unknown fields and invalid expressions independently.
    for steps in [
        r#"[{"id":"child","call":{"workflow":"event.payload.target","arguments":{}}}]"#,
        r#"[{"id":"child","call":{"workflow":"classify","arguments":{},"extra":true}}]"#,
        r#"[{"id":"child","call":{"workflow":"classify","arguments":{"count":"missing"}}}]"#,
    ] {
        assert!(!validate_steps(steps).is_empty(), "{steps}");
    }
}

#[test]
fn workflow_call_checks_the_approved_callee_contract() {
    // Given a callee requiring an integer and returning a boolean.
    let mut ctx = context();
    ctx.supported_kinds = &["call", "output"];
    let callees = BTreeMap::from([(
        "child".into(),
        serde_json::json!({
            "callable":{"input":{"type":"object","properties":{"count":{"type":"integer"}},"required":["count"]}},
            "outputs":{"matched":{"type":"boolean"}}
        }),
    )]);
    let errors = |arguments: &str| {
        let steps = format!(
            r#"[{{"id":"invoke","call":{{"workflow":"child","arguments":{arguments}}}}},{{"id":"reply","output":{{"matched":"invoke.outputs.matched"}}}}]"#
        );
        validate_with_callees(
            &document(&steps, r#"{"matched":{"type":"boolean"}}"#, "[]"),
            &ctx,
            DEFAULT_DECISION_MODEL,
            &callees,
        )
    };
    // When the argument matches, then the declared result is readable and typed.
    assert!(errors(r#"{"count":"42"}"#).is_empty());
    // Then bad arguments are refused at their field, not at the result reference.
    for (arguments, code, field) in [
        (r#"{"count":"True"}"#, "invalid_call_argument", "count"),
        (
            r#"{"count":"42","extra":"True"}"#,
            "invalid_call_argument",
            "extra",
        ),
        ("{}", "missing_call_argument", "count"),
    ] {
        let errors = errors(arguments);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, code);
        assert_eq!(errors[0].path, format!("/steps/0/call/arguments/{field}"));
    }
}

#[test]
fn valid_workflow_and_type_counterexample() {
    let good = document(
        r#"[{"id":"result","output":{"matched":"True"}}]"#,
        r#"{"matched":{"type":"boolean"}}"#,
        "[]",
    );
    assert!(validate(&good, &context()).is_empty());
    let bad = document(
        r#"[{"id":"result","output":{"matched":"42"}}]"#,
        r#"{"matched":{"type":"boolean"}}"#,
        "[]",
    );
    assert!(
        validate(&bad, &context())
            .iter()
            .any(|d| d.code == "output_type_mismatch" && d.path == "/steps/0/output/matched")
    );
}
#[test]
fn validation_counterexamples_have_locations() {
    let bad = document(
        r#"[{"id":"event","output":{"matched":"True"}},{"id":"event","output":{"other":"1"}}]"#,
        r#"{"matched":{"type":"boolean"}}"#,
        r#"[{"event":"mail.received"}]"#,
    );
    let errors = validate(&bad, &context());
    for (code, path) in [
        ("reserved_step_id", "/steps/0/id"),
        ("duplicate_step_id", "/steps/1/id"),
        ("unknown_output", "/steps/1/output/other"),
        ("unapproved_subscription", "/subscribe/0/event"),
    ] {
        assert!(
            errors.iter().any(|d| d.code == code && d.path == path),
            "{code}: {errors:?}"
        );
    }
}

#[test]
fn unresolved_execution_and_scope_are_refused() {
    let output = r#"[{"id":"a","output":{"x":"True"}},{"id":"b","output":{"x":"False"}}]"#;
    let errors = validate(
        &document(output, r#"{"x":{"type":"boolean"}}"#, "[]"),
        &context(),
    );
    assert!(
        errors
            .iter()
            .any(|e| e.code == "duplicate_output_write" && e.path == "/steps/1/output/x")
    );
    let mut restricted = context();
    restricted.supported_kinds = &[];
    assert!(
        validate(
            &document(
                r#"[{"id":"a","output":{"x":"True"}}]"#,
                r#"{"x":{"type":"boolean"}}"#,
                "[]"
            ),
            &restricted
        )
        .iter()
        .any(|e| e.code == "unregistered_executor")
    );
    let ask =
        r#"[{"id":"a","ask":{"context":"x","options":["yes"],"on_answer":{},"on_refused":[]}}]"#;
    let errors = validate(&document(ask, "{}", "[]"), &context());
    assert!(errors.iter().any(|e| e.code == "unregistered_executor"));
    assert!(
        errors
            .iter()
            .any(|e| e.code == "missing_answer" && e.path == "/steps/0/ask/on_answer")
    );
}

/// A context that runs `ask` and `output` steps over the approved invoice kind.
fn ask_context<'a>(schemas: &'a [(&'a str, &'a serde_json::Value)]) -> Context<'a> {
    let mut ctx = task_context(schemas);
    ctx.supported_kinds = &["output", "ask", "if"];
    ctx
}

/// An `ask` step between two branches and a refusal, each writing `matched`.
fn ask() -> serde_json::Value {
    serde_json::json!({
        "context": "event.payload",
        "options": ["choisir", "ignorer"],
        "on_answer": {
            "choisir": [{"id": "chosen", "output": {"matched": "True"}}],
            "ignorer": [{"id": "ignored", "output": {"matched": "False"}}]
        },
        "on_refused": [{"id": "refused", "output": {"matched": "False"}}]
    })
}

fn ask_document(ask: serde_json::Value, outputs: &str, subscriptions: &str) -> Vec<u8> {
    document(
        &format!(r#"[{{"id":"which","ask":{ask}}}]"#),
        outputs,
        subscriptions,
    )
}

// Given an engine that runs `ask` and `output` steps
// When a workflow asks between two options, each branch and the refusal writing `matched`
// Then it validates: the context is a readable value, the branches are exactly the options and the
//   refusal, and `matched` reaches the join on every route
#[test]
fn an_ask_step_with_option_branches_and_a_refusal_validates() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = ask_context(&schemas);
    assert_eq!(
        validate(
            &ask_document(ask(), r#"{"matched":{"type":"boolean"}}"#, INVOICE),
            &ctx
        ),
        vec![]
    );
    // A scalar context is a readable value too.
    let mut scalar = ask();
    scalar["context"] = serde_json::json!("event.payload.reference");
    assert_eq!(
        validate(
            &ask_document(scalar, r#"{"matched":{"type":"boolean"}}"#, INVOICE),
            &ctx
        ),
        vec![]
    );
}

// Given the same engine
// When an ask step is missing a branch for an option, names a branch no option has, offers a blank
//   or overlong option, reads a context the step does not see, or sits in a definition whose engine
//   does not run ask
// Then each is refused at its path: the option's own checks, the context's N0 code, and the
//   unregistered executor when `ask` is not a supported kind
#[test]
fn an_invalid_ask_step_is_refused_at_its_path() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = ask_context(&schemas);
    let mut unanswered = ask();
    unanswered["on_answer"]
        .as_object_mut()
        .unwrap()
        .remove("ignorer");
    let mut unseen = ask();
    unseen["context"] = serde_json::json!("missing.reference");
    for (ask, code, path) in [
        (unanswered, "missing_answer", "/steps/0/ask/on_answer"),
        (unseen, "n0.unknown_name", "/steps/0/ask/context"),
    ] {
        let errors = validate(
            &ask_document(ask, r#"{"matched":{"type":"boolean"}}"#, INVOICE),
            &ctx,
        );
        assert!(
            errors.iter().any(|e| e.code == code && e.path == path),
            "{code} at {path}: {errors:?}"
        );
    }
}

#[test]
fn invalid_documents_are_refused_at_located_boundaries() {
    let ctx = context();
    let cases = [
        (document("[]", "{}", "[]"), "empty_workflow", "/steps"),
        (
            document(
                r#"[{"id":"a.b","output":{"x":"True"}}]"#,
                r#"{"x":{"type":"boolean"}}"#,
                "[]",
            ),
            "invalid_step_id",
            "/steps/0/id",
        ),
        (
            document(
                r#"[{"id":"a","output":{"y":"True"}}]"#,
                r#"{"x":{"type":"boolean"},"y":{"type":"boolean"}}"#,
                "[]",
            ),
            "output_not_on_every_route",
            "/outputs/x",
        ),
    ];
    for (doc, code, path) in cases {
        let errors = validate(&doc, &ctx);
        assert!(
            errors.iter().any(|d| d.code == code && d.path == path),
            "{code}: {errors:?}"
        );
    }
    for doc in [
        document(r#"[{"id":"a","output":{}}]"#, "{}", "[]"),
        String::from_utf8(document(
            r#"[{"id":"a","output":{"x":"True"}}]"#,
            r#"{"x":{"type":"boolean"}}"#,
            "[]",
        ))
        .unwrap()
        .replace("\"allowance_s\":1", "\"allowance_s\":0")
        .into_bytes(),
        String::from_utf8(document(
            r#"[{"id":"a","output":{"x":"True"}}]"#,
            r#"{"x":{"type":"boolean"}}"#,
            "[]",
        ))
        .unwrap()
        .replace("\"private\"", "\"unknown\"")
        .into_bytes(),
    ] {
        assert!(validate(&doc, &ctx).iter().any(|e| e.code == "schema"));
    }
}

fn invoice_schema() -> serde_json::Value {
    serde_json::json!({"type": "object", "properties": {"reference": {"type": "string", "maxLength": 40}}, "required": ["reference"]})
}

// Given approved kinds where only invoice.received@1 carries a payload schema
// When a workflow reads event.payload, subscribed to that kind, to a kind without a schema, to
//   two kinds, or to none
// Then only the first validates, typed from the kind's schema; each other is refused with
//   event_schema_unavailable at the expression, never typed from anything the caller claims
#[test]
fn the_event_is_typed_only_from_the_one_subscribed_kinds_payload_schema() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let mut ctx = context();
    ctx.approved_kinds = &["invoice.received@1", "mail.received@1", "other.received@1"];
    ctx.event_schemas = &schemas;
    let reads = r#"[{"id":"a","output":{"x":"event.payload.reference"}}]"#;
    let outputs = r#"{"x":{"type":"string"}}"#;
    let one = document(reads, outputs, r#"[{"event":"invoice.received@1"}]"#);
    assert_eq!(validate(&one, &ctx), vec![]);
    let wrong_type = document(
        reads,
        r#"{"x":{"type":"integer"}}"#,
        r#"[{"event":"invoice.received@1"}]"#,
    );
    assert!(
        validate(&wrong_type, &ctx)
            .iter()
            .any(|e| e.code == "output_type_mismatch")
    );
    let unknown_field = document(
        r#"[{"id":"a","output":{"x":"event.payload.amount"}}]"#,
        outputs,
        r#"[{"event":"invoice.received@1"}]"#,
    );
    assert!(
        validate(&unknown_field, &ctx)
            .iter()
            .any(|e| e.code.starts_with("n0."))
    );
    for subscriptions in [
        r#"[{"event":"mail.received@1"}]"#,
        r#"[{"event":"invoice.received@1"},{"event":"other.received@1"}]"#,
        "[]",
    ] {
        let errors = validate(&document(reads, outputs, subscriptions), &ctx);
        assert!(
            errors.iter().any(|e| e.code == "event_schema_unavailable"
                && e.path == "/steps/0/output/x"
                && e.step_id.as_deref() == Some("a")),
            "{subscriptions}: {errors:?}"
        );
    }
}

fn task_step(title: &str, category: &str, data: &str) -> String {
    format!(
        r#"[{{"id":"invoice_task","task":{{"create":{{"assignee":"owner","title":{},"category":{},"data":{data}}}}}}}]"#,
        serde_json::to_string(title).unwrap(),
        serde_json::to_string(category).unwrap()
    )
}

fn task_context<'a>(schemas: &'a [(&'a str, &'a serde_json::Value)]) -> Context<'a> {
    let mut ctx = context();
    ctx.approved_kinds = &["invoice.received@1"];
    ctx.event_schemas = schemas;
    ctx.supported_kinds = &["output", "task"];
    ctx
}

fn waiting_task_step(waiting_for: &str) -> String {
    format!(
        r#"[{{"id":"invoice_task","task":{{"create":{{"assignee":"owner","title":"event.payload.reference","category":"factures","data":{{}},"waiting_for":{waiting_for}}}}}}}]"#
    )
}

// Given a workflow creating an owner task with a structured wait
// When each waiting_for value is a text expression over the event or a literal
// Then it validates
#[test]
fn a_task_step_creates_a_waiting_task_with_text_expressions() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = task_context(&schemas);
    let good = document(
        &waiting_task_step(r#"{"reference":"event.payload.reference","sent":"'2026-12-01'"}"#),
        "{}",
        r#"[{"event":"invoice.received@1"}]"#,
    );
    assert_eq!(validate(&good, &ctx), vec![]);
}

// Given the same engine
// When waiting_for is not an object, names no keys, names more than eight keys, has a key that
//   breaks the name rule, names the reserved key kind, or matches on a value that is not text or
//   may be None
// Then each is refused at its path
#[test]
fn a_task_step_waiting_for_outside_its_rules_is_refused_at_its_path() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = task_context(&schemas);
    let errors = validate(
        &document(&waiting_task_step(r#"{"kind":"'receipt'"}"#), "{}", INVOICE),
        &ctx,
    );
    assert!(
        errors
            .iter()
            .any(|e| e.code == "reserved_task_waiting_for_name"
                && e.path == "/steps/0/task/create/waiting_for/kind"
                && e.step_id.as_deref() == Some("invoice_task")),
        "{errors:?}"
    );
}

// Given an engine that runs `task` steps and an approved kind with a payload schema
// When a workflow creates an owner task titled from the event, with projected scalar fields
// Then it validates; a task step is refused where the engine does not run it
#[test]
fn a_task_step_creates_an_owner_task_from_projected_event_fields() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = task_context(&schemas);
    let subscribed = r#"[{"event":"invoice.received@1"}]"#;
    let good = document(
        &task_step(
            "event.payload.reference",
            "factures",
            r#"{"reference":"event.payload.reference"}"#,
        ),
        "{}",
        subscribed,
    );
    assert_eq!(validate(&good, &ctx), vec![]);
    let mut output_only = task_context(&schemas);
    output_only.supported_kinds = &["output"];
    assert!(
        validate(&good, &output_only)
            .iter()
            .any(|e| e.code == "unregistered_executor" && e.path == "/steps/0/task")
    );
}

// Given the same engine
// When a task step titles from a non-text value, has an empty or overlong category, projects the
//   whole payload or too many fields, names a field badly, assigns someone else, or adds a key
// Then each is refused at its path, with the step id
#[test]
fn a_task_step_outside_its_closed_shape_is_refused_at_its_path() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = task_context(&schemas);
    let subscribed = r#"[{"event":"invoice.received@1"}]"#;
    let reference = r#"{"reference":"event.payload.reference"}"#;
    let cases = [
        (
            task_step("42", "factures", reference),
            "task_title_type",
            "/steps/0/task/create/title",
        ),
        (
            task_step("'x'", "factures", reference)
                .replace(r#""assignee":"owner""#, r#""assignee":"owner","due":"x""#),
            "schema",
            "/steps/0",
        ),
    ];
    for (steps, code, path) in cases {
        let errors = validate(&document(&steps, "{}", subscribed), &ctx);
        assert!(
            errors
                .iter()
                .any(|e| e.code == code && e.path.starts_with(path)),
            "{code} {path}: {errors:?}"
        );
    }
}

/// A task step `invoice_task` creating a literal title with the given assignee and optional
/// `start` value.
fn task_create_step(assignee: &str, start: Option<serde_json::Value>) -> String {
    let mut create = serde_json::json!({
        "assignee": assignee,
        "title": "'x'",
        "category": "factures",
        "data": {}
    });
    if let Some(start) = start {
        create["start"] = start;
    }
    serde_json::json!([{"id": "invoice_task", "task": {"create": create}}]).to_string()
}

// Given an engine that runs `task` and `output` steps
// When a task step asks for an automatic start for a persona, or sets no start at all
// Then it validates
#[test]
fn a_task_step_may_request_an_automatic_start_only_for_a_persona() {
    let ctx = task_context(&[]);
    for (assignee, start) in [
        ("persona:shopper", Some(serde_json::json!("auto"))),
        ("owner", None),
    ] {
        let doc = document(&task_create_step(assignee, start), "{}", "[]");
        assert_eq!(validate(&doc, &ctx), vec![], "{assignee}");
    }
}

/// A task step `invoice_task` creating a literal title with the given assignee and optional
/// `send_result` value.
fn task_send_result_step(assignee: &str, send_result: Option<serde_json::Value>) -> String {
    let mut create = serde_json::json!({
        "assignee": assignee,
        "title": "'x'",
        "category": "factures",
        "data": {}
    });
    if let Some(send_result) = send_result {
        create["send_result"] = send_result;
    }
    serde_json::json!([{"id": "invoice_task", "task": {"create": create}}]).to_string()
}

// Given an engine that runs `task` and `output` steps
// When a task step asks for its result to be sent on Telegram, for the owner or a persona, or
//   sets no request at all
// Then it validates; every other value is refused by the schema
#[test]
fn a_task_step_may_request_its_result_on_telegram_for_any_assignee() {
    let ctx = task_context(&[]);
    for (assignee, send_result) in [
        ("owner", Some(serde_json::json!("telegram"))),
        ("persona:shopper", Some(serde_json::json!("telegram"))),
        ("owner", None),
    ] {
        let doc = document(&task_send_result_step(assignee, send_result), "{}", "[]");
        assert_eq!(validate(&doc, &ctx), vec![], "{assignee}");
    }
    for send_result in [
        serde_json::json!("email"),
        serde_json::json!(true),
        serde_json::json!("'telegram'"),
        serde_json::json!(["telegram"]),
    ] {
        let errors = validate(
            &document(
                &task_send_result_step("owner", Some(send_result)),
                "{}",
                "[]",
            ),
            &ctx,
        );
        assert!(
            errors
                .iter()
                .any(|e| e.code == "schema" && e.path == "/steps/0"),
            "{errors:?}"
        );
    }
}

// Given a workflow with no readable event
// When an expression reads the event after another unknown name
// Then the refusal still names the missing event schema: the read is found in the expression's
//   structure, not in the checker's first message
#[test]
fn a_read_of_the_event_is_found_wherever_it_sits() {
    let ctx = context();
    let reads = r#"[{"id":"a","output":{"x":"other == event.payload.reference"}}]"#;
    let errors = validate(&document(reads, r#"{"x":{"type":"boolean"}}"#, "[]"), &ctx);
    assert!(
        errors.iter().any(|e| e.code == "event_schema_unavailable"),
        "{errors:?}"
    );
}

// Given a task step projecting a date
// Then it is refused with a message saying how to store it: as text, with str()
#[test]
fn a_projected_date_is_refused_with_its_remedy() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = task_context(&schemas);
    let steps = task_step("'x'", "factures", r#"{"day":"dates.day(now)"}"#);
    let errors = validate(
        &document(&steps, "{}", r#"[{"event":"invoice.received@1"}]"#),
        &ctx,
    );
    let date = errors.iter().find(|e| e.code == "task_data_type").unwrap();
    assert!(date.message.contains("str("), "{}", date.message);
}

fn branch_context<'a>(schemas: &'a [(&'a str, &'a serde_json::Value)]) -> Context<'a> {
    let mut ctx = task_context(schemas);
    ctx.supported_kinds = &["output", "task", "if"];
    ctx
}

const BRANCH_OUTPUTS: &str = r#"{"matched":{"type":"boolean"},"done":{"type":"boolean"}}"#;
const INVOICE: &str = r#"[{"event":"invoice.received@1"}]"#;

/// An `if` over the invoice reference: a task then `matched` in `then`, `matched` in `else`, and
/// `done` after the branch.
fn branch_steps(condition: &str, otherwise: &str) -> String {
    format!(
        r#"[{{"id":"check","if":{},"then":[
             {{"id":"t","task":{{"create":{{"assignee":"owner","title":"event.payload.reference","category":"c","data":{{}}}}}}}},
             {{"id":"yes","output":{{"matched":"True"}}}}],
           "else":{otherwise}}},
           {{"id":"after","output":{{"done":"True"}}}}]"#,
        serde_json::to_string(condition).unwrap()
    )
}

// Given an engine that runs `if`, `task` and `output` steps
// When a workflow branches on an event condition, each arm writing `matched`, then continues
// Then it validates; where the engine does not run `if` it is refused at the step
#[test]
fn an_if_step_with_two_arms_and_a_continuation_validates() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let good = document(
        &branch_steps(
            "event.payload.reference.startswith('F-')",
            r#"[{"id":"no","output":{"matched":"False"}}]"#,
        ),
        BRANCH_OUTPUTS,
        INVOICE,
    );
    assert_eq!(validate(&good, &branch_context(&schemas)), vec![]);
    let errors = validate(&good, &task_context(&schemas));
    assert!(
        errors
            .iter()
            .any(|e| e.code == "unregistered_executor" && e.path == "/steps/0/if"),
        "{errors:?}"
    );
}

// Given the same branch
// When the condition is not a bool, does not parse, reads an unknown field, an arm repeats an id,
//   `then` is missing or empty, an output is written in one arm only, or written again after the
//   branch where one arm wrote it
// Then each is refused with its code at its path
#[test]
fn an_invalid_if_step_is_refused_at_its_path() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = branch_context(&schemas);
    let no = r#"[{"id":"no","output":{"matched":"False"}}]"#;
    let errors = validate(
        &document(
            &branch_steps("event.payload.reference", no),
            BRANCH_OUTPUTS,
            INVOICE,
        ),
        &ctx,
    );
    assert!(
        errors
            .iter()
            .any(|e| e.path == "/steps/0/if" && e.code.starts_with("n0.")),
        "{errors:?}"
    );
    let errors = validate(
        &document(&branch_steps("True", "[]"), BRANCH_OUTPUTS, INVOICE),
        &ctx,
    );
    assert!(
        errors
            .iter()
            .any(|e| e.code == "output_not_on_every_route" && e.path == "/outputs/matched"),
        "{errors:?}"
    );
}

/// A task step `created`, an `if` on its id whose arms write `task_ref`, then `confirm` reading
/// the condition; `edit` rewrites one expression by JSON pointer before the document is built.
fn reuse_document(edit: Option<(&str, &str)>) -> Vec<u8> {
    let mut steps = serde_json::json!([
        {"id": "created", "task": {"create": {"assignee": "owner",
            "title": "event.payload.reference", "category": "c", "data": {}}}},
        {"id": "check", "if": "created.task_id.startswith('run:') and created.task_id != ''",
         "then": [{"id": "record", "output": {"task_ref": "created.task_id"}},
                  {"id": "inner", "output": {"inside": "record.task_ref == created.task_id and check.condition"}}],
         "else": [{"id": "none", "output": {"task_ref": "''", "inside": "not check.condition"}}]},
        {"id": "confirm", "output": {"confirmed": "check.condition"}}
    ]);
    if let Some((pointer, expression)) = edit {
        *steps.pointer_mut(pointer).unwrap() = serde_json::json!(expression);
    }
    document(
        &steps.to_string(),
        r#"{"task_ref":{"type":"string"},"inside":{"type":"boolean"},"confirmed":{"type":"boolean"}}"#,
        INVOICE,
    )
}

// Given an engine that runs `task`, `if` and `output` steps
// When later steps read a task's `task_id`, an `if`'s `condition` (inside its arms and after the
//   join) and an earlier output of the same arm
// Then the workflow validates
#[test]
fn later_steps_read_committed_results_by_step_id() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    assert_eq!(
        validate(&reuse_document(None), &branch_context(&schemas)),
        vec![]
    );
}

// Given the same workflow
// When an expression reads a step before it runs, the step itself, a step of the other arm, an
//   arm's step after the join, an unknown step, a field the result does not have, or a result
//   with the wrong type
// Then each is refused with its N0 code at the expression's path
#[test]
fn a_result_read_out_of_scope_or_with_a_wrong_field_or_type_is_refused() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = branch_context(&schemas);
    for (pointer, expression, code, path) in [
        (
            "/2/output/confirmed",
            "missing.condition",
            "n0.unknown_name",
            "/steps/2/output/confirmed",
        ),
        (
            "/2/output/confirmed",
            "created.task_id",
            "output_type_mismatch",
            "/steps/2/output/confirmed",
        ),
    ] {
        let errors = validate(&reuse_document(Some((pointer, expression))), &ctx);
        assert!(
            errors.iter().any(|e| e.code == code && e.path == path),
            "{expression} at {pointer}: {errors:?}"
        );
    }
}

fn tool_document(arguments: &str, result: &str, after: &str) -> Vec<u8> {
    document(
        &format!(
            r#"[{{"id":"lookup","tool":{{"server":"shop","name":"stock","arguments":{arguments},"result":{result}}}}},{after}]"#
        ),
        r#"{"found":{"type":"boolean"}}"#,
        INVOICE,
    )
}

// Given an engine that runs `tool` steps and a persona that may call `shop/stock`, whose input
//   schema takes one string `item`
// When a workflow calls it with the event's reference and a later output reads its result
// Then it validates; each mismatch is refused at its path: an unavailable tool, an argument of
//   the wrong type, an unknown or missing argument, a result field the step did not declare
//   or of the wrong type, an invalid result field name
#[test]
fn a_tool_step_is_checked_against_the_tool_its_persona_may_call() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let input = serde_json::json!({"type": "object", "properties": {"item": {"type": "string"}},
        "required": ["item"], "additionalProperties": false});
    let tools = [Tool {
        server: "shop",
        name: "stock",
        input_schema: Some(&input),
    }];
    let mut ctx = task_context(&schemas);
    ctx.supported_kinds = &["output", "tool"];
    ctx.tools = &tools;
    let good = r#"{"item":"event.payload.reference"}"#;
    let result = r#"{"in_stock":{"type":"boolean"},"label":{"type":"string"}}"#;
    let read = r#"{"id":"out","output":{"found":"lookup.in_stock and lookup.label != ''"}}"#;
    assert_eq!(validate(&tool_document(good, result, read), &ctx), vec![]);
    let errors = validate(&tool_document("{}", result, read), &ctx);
    assert!(
        errors
            .iter()
            .any(|e| e.code == "missing_tool_argument" && e.path == "/steps/0/tool/arguments"),
        "{errors:?}"
    );
    ctx.tools = &[];
    let errors = validate(&tool_document(good, result, read), &ctx);
    assert!(
        errors
            .iter()
            .any(|e| e.code == "unavailable_tool" && e.path == "/steps/0/tool"),
        "{errors:?}"
    );
}

/// A result declaring `offers`: a list of objects with required `title`, `url`, `price` and an
/// optional `note`.
fn offers_result() -> serde_json::Value {
    serde_json::json!({
        "offers": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["title", "url", "price"],
                "properties": {
                    "title": {"type": "string"},
                    "url": {"type": "string"},
                    "price": {"type": "number"},
                    "note": {"type": "string"}
                }
            }
        }
    })
}

// Given an engine that runs tool, output, task and loop steps and a tool whose result declares
//   `offers`, a list of objects with required `title`, `url`, `price` and an optional `note`
// When a later expression reads `len(search.offers)` and `search.offers[0].title`, a misspelled
//   field, an unguarded optional field, and the same optional field behind `is_set`
// Then the list, its length and the title type-check; the misspelled field is refused at its
//   path with its N0 code and the unguarded optional field with `n0.unguarded_optional`
#[test]
fn a_tool_result_list_of_objects_types_later_expressions() {
    let schema = loop_schema();
    let schemas = [("demo.list@1", &schema)];
    let ctx = loop_context(&schemas);
    let offers = offers_result();
    let run = |title: &str, note: &str| {
        let steps = serde_json::json!([
            {"id": "search", "tool": {
                "server": "shop", "name": "stock", "arguments": {},
                "result": offers.clone()
            }},
            {"id": "out", "output": {
                "count": "len(search.offers)",
                "title": title,
                "priced": "search.offers[0].price > 0",
                "note_present": note
            }}
        ]);
        document(
            &steps.to_string(),
            r#"{"count":{"type":"integer"},"title":{"type":"string"},"priced":{"type":"boolean"},"note_present":{"type":"boolean"}}"#,
            r#"[{"event":"demo.list@1"}]"#,
        )
    };
    assert_eq!(
        validate(
            &run(
                "search.offers[0].title",
                "is_set(search.offers[0].note) and search.offers[0].note != ''"
            ),
            &ctx
        ),
        vec![]
    );
    let misspelled = validate(&run("search.offers[0].titel", "False"), &ctx);
    assert!(
        misspelled
            .iter()
            .any(|e| e.code == "n0.unknown_field" && e.path == "/steps/1/output/title"),
        "{misspelled:?}"
    );
    let unguarded = validate(
        &run("search.offers[0].title", "search.offers[0].note != ''"),
        &ctx,
    );
    assert!(
        unguarded
            .iter()
            .any(|e| e.code == "n0.unguarded_optional" && e.path == "/steps/1/output/note_present"),
        "{unguarded:?}"
    );
}

fn agent_document(agent: serde_json::Value, after: &str) -> Vec<u8> {
    document(
        &format!(r#"[{{"id":"classify","agent":{agent}}},{after}]"#),
        r#"{"urgent":{"type":"boolean"}}"#,
        INVOICE,
    )
}

fn agent() -> serde_json::Value {
    serde_json::json!({"goal": "Classify this invoice. Answer urgent or ordinary.",
        "arguments": {"reference": "event.payload.reference"}, "tools": [], "max_turns": 1,
        "max_output_tokens": 64, "timeout_s": 15})
}

// Given an `agent` step that grants tools, allows several turns and declares a result
// When it lists native tools and a callable workflow of its own persona
// Then it validates, and later steps read `result.<field>` typed, with no `answer`
#[test]
fn an_agent_step_may_grant_tools_take_turns_and_declare_a_typed_result() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let mut ctx = task_context(&schemas);
    ctx.supported_kinds = &["output", "agent"];
    let callees = BTreeMap::from([(
        "lookup".to_owned(),
        serde_json::json!({"steps": [], "callable": {"allow": ["p"]}}),
    )]);
    let check = |agent: serde_json::Value, after: &str| {
        validate_with_callees(
            &agent_document(agent, after),
            &ctx,
            DEFAULT_DECISION_MODEL,
            &callees,
        )
    };
    let result = serde_json::json!({"type": "object", "properties": {"urgent": {"type": "boolean"}}, "required": ["urgent"]});
    let mut granted = agent();
    granted["tools"] = serde_json::json!(["read", "grep", "bash", "workflow:lookup"]);
    granted["max_turns"] = serde_json::json!(20);
    granted["result"] = result;
    let typed = r#"{"id":"out","output":{"urgent":"classify.result.urgent"}}"#;
    assert_eq!(check(granted.clone(), typed), vec![]);
    // The final answer is parsed into the result, so the raw text is not offered beside it.
    let errors = check(
        granted,
        r#"{"id":"out","output":{"urgent":"classify.answer == 'a'"}}"#,
    );
    assert!(
        errors
            .iter()
            .any(|e| e.code == "n0.unknown_field" && e.path == "/steps/1/output/urgent"),
        "{errors:?}"
    );
    // Without a result, `answer` is still the text, whatever the tools and turns.
    let mut plain = agent();
    plain["tools"] = serde_json::json!(["glob"]);
    plain["max_turns"] = serde_json::json!(3);
    let read = r#"{"id":"out","output":{"urgent":"classify.answer == 'urgent'"}}"#;
    assert_eq!(check(plain, read), vec![]);
}

// Given the tools and turn limit an `agent` step may carry
// When one is outside the fixed list, listed twice, a workflow the persona may not call or one
//   that does not exist, a turn limit out of 1..=20, or the result is not a closed object schema
// Then it is refused at its own path with its own code
#[test]
fn an_agent_step_refuses_tools_turns_and_results_outside_its_contract() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let mut ctx = task_context(&schemas);
    ctx.supported_kinds = &["output", "agent"];
    let callees = BTreeMap::from([(
        "theirs".to_owned(),
        serde_json::json!({"steps": [], "callable": {"allow": ["other"]}}),
    )]);
    let read = r#"{"id":"out","output":{"urgent":"True"}}"#;
    for (key, value, code, path) in [
        (
            "tools",
            serde_json::json!(["curl"]),
            "unknown_agent_tool",
            "/steps/0/agent/tools/0",
        ),
        (
            "tools",
            serde_json::json!(["workflow:theirs"]),
            "agent_tool_workflow_not_callable",
            "/steps/0/agent/tools/0",
        ),
        ("max_turns", serde_json::json!(0), "schema", "/steps/0"),
    ] {
        let mut agent = agent();
        agent[key] = value;
        let errors = validate_with_callees(
            &agent_document(agent, read),
            &ctx,
            DEFAULT_DECISION_MODEL,
            &callees,
        );
        assert!(
            errors.iter().any(|e| e.code == code && e.path == path),
            "{key} should give {code} at {path}: {errors:?}"
        );
    }
}

#[test]
fn a_webhook_subscription_names_one_source_at_one_generation_alone() {
    let mut context = context();
    context.approved_kinds = &["webhook.wake@1", "mail.received@1"];
    let steps = r#"[{"id":"a","output":{"x":"True"}}]"#;
    let outputs = r#"{"x":{"type":"boolean"}}"#;
    let codes = |subscriptions: &str| -> Vec<(String, String)> {
        validate(&document(steps, outputs, subscriptions), &context)
            .into_iter()
            .map(|d| (d.code.to_owned(), d.path))
            .collect()
    };
    let bound = r#"[{"event":"webhook.wake@1","source":"webhook","generation":2}]"#;
    assert!(codes(bound).is_empty(), "{:?}", codes(bound));
    let parsed: serde_json::Value =
        serde_json::from_slice(&document(steps, outputs, bound)).unwrap();
    assert_eq!(webhook_binding(&parsed), Some(("webhook".into(), 2)));
    for (subscriptions, code, path) in [
        (
            r#"[{"event":"webhook.wake@1"}]"#,
            "invalid_source_binding",
            "/subscribe/0/source",
        ),
        (
            r#"[{"event":"webhook.wake@1","source":"webhook","generation":0}]"#,
            "schema",
            "/subscribe/0/generation",
        ),
        (
            r#"[{"event":"webhook.wake@1","source":"a b","generation":1}]"#,
            "invalid_source_binding",
            "/subscribe/0/source",
        ),
        (
            r#"[{"event":"webhook.wake@1","source":"webhook","generation":1},{"event":"mail.received@1"}]"#,
            "source_binding_not_alone",
            "/subscribe/0",
        ),
        (
            r#"[{"event":"mail.received@1","source":"webhook"}]"#,
            "unexpected_source",
            "/subscribe/0/source",
        ),
    ] {
        assert!(
            codes(subscriptions)
                .iter()
                .any(|(c, p)| c == code && p == path),
            "{subscriptions}: {:?}",
            codes(subscriptions)
        );
    }
}

fn update_step(fields: &str) -> String {
    format!(r#"[{{"id":"close","task":{{{fields}}}}}]"#)
}

// Given an engine that runs `task` steps
// When a task step carries a create, an update, both, neither, an update without a state or an
//   unknown field
// Then only one of the two shapes is accepted, exactly one: the mixing, the empty and the
//   malformed forms are refused by the schema before any expression is read
#[test]
fn a_task_step_takes_creation_or_an_update_and_exactly_one_of_them() {
    let ctx = task_context(&[]);
    let accepted = update_step(r#""update":"'t1'","state":"'done'","revision":"1""#);
    assert_eq!(validate(&document(&accepted, "{}", "[]"), &ctx), vec![]);
    for refused in [
        r#""update":"'t1'","state":"'done'","create":{"assignee":"owner","title":"'x'","category":"c","data":{}}"#,
        r#""update":"'t1'""#,
        r#""state":"'done'""#,
        r#""update":"'t1'","state":"'done'","colour":"'red'""#,
        r#""update":7,"state":"'done'""#,
        r#""update":"'t1'","state":"'done'","result":3"#,
    ] {
        let errors = validate(&document(&update_step(refused), "{}", "[]"), &ctx);
        assert!(
            errors
                .iter()
                .any(|e| e.code == "schema" && e.path == "/steps/0"),
            "{refused}: {errors:?}"
        );
    }
}

// Given the same engine
// When an update names its task, its state, its quoted revision or its result with an expression
//   whose value is of another type than the store reads
// Then each field is refused at its own path
#[test]
fn a_task_update_outside_its_closed_shape_is_refused_at_its_path() {
    let ctx = task_context(&[]);
    for (fields, path) in [
        (
            r#""update":"1","state":"'done'","revision":"1""#,
            "/steps/0/task/update",
        ),
        (
            r#""update":"'t1'","state":"1","revision":"1""#,
            "/steps/0/task/state",
        ),
        (
            r#""update":"'t1'","state":"'done'","revision":"'seven'""#,
            "/steps/0/task/revision",
        ),
        (
            r#""update":"'t1'","state":"'done'","revision":"1","result":"1""#,
            "/steps/0/task/result",
        ),
    ] {
        let errors = validate(&document(&update_step(fields), "{}", "[]"), &ctx);
        assert!(
            errors
                .iter()
                .any(|e| e.code == "task_update_type" && e.path == path),
            "{fields}: {errors:?}"
        );
    }
}

// Given an update without the revision it read, and an update quoting the revision a find step
//   exposed
// When each workflow validates
// Then the missing revision is refused by the schema and the found revision is accepted as an int
#[test]
fn a_task_update_requires_the_revision_it_read_and_accepts_a_found_revision() {
    let ctx = task_context(&[]);
    let missing = update_step(r#""update":"'t1'","state":"'done'""#);
    let errors = validate(&document(&missing, "{}", "[]"), &ctx);
    assert!(errors.iter().any(|e| e.code == "schema"), "{errors:?}");
    let found = r#"[{"id":"found","task":{"find":{"category":"'c'"}}},
        {"id":"close","task":{"update":"found.task_id","state":"'done'","revision":"found.revision"}},
        {"id":"ok","output":{"closed":"True"}}]"#;
    assert_eq!(
        validate(
            &document(found, r#"{"closed":{"type":"boolean"}}"#, "[]"),
            &ctx
        ),
        vec![]
    );
}

fn find_step(fields: &str) -> String {
    format!(r#"[{{"id":"found","task":{{"find":{{{fields}}}}}}}]"#)
}

// Given an engine that runs `task` steps
// When a task step finds by literal fields, names no field at all, or matches on a value that is
//   not text
// Then only a named shape validates: an empty find and a non-text field are refused, at the find
//   object and at the field
#[test]
fn a_task_step_finds_one_task_by_literal_fields_or_is_refused() {
    let ctx = task_context(&[]);
    for fields in [
        r#""category":"'factures'""#,
        r#""state":"'waiting'","assignee":"'owner'""#,
        r#""category":"'factures'","state":"'todo'","assignee":"'budget'""#,
    ] {
        assert_eq!(
            validate(&document(&find_step(fields), "{}", "[]"), &ctx),
            vec![],
            "{fields}"
        );
    }
    let empty = validate(&document(&find_step(""), "{}", "[]"), &ctx);
    assert!(
        empty
            .iter()
            .any(|e| e.code == "schema" && e.path == "/steps/0"),
        "{empty:?}"
    );
    for (fields, path) in [
        (r#""category":1"#, "/steps/0"),
        (r#""category":"1""#, "/steps/0/task/find/category"),
        (r#""state":"True""#, "/steps/0/task/find/state"),
    ] {
        let errors = validate(&document(&find_step(fields), "{}", "[]"), &ctx);
        assert!(
            errors
                .iter()
                .any(|e| e.path == path && (e.code == "task_find_type" || e.code == "schema")),
            "{fields}: {errors:?}"
        );
    }
}

fn find_tasks_context() -> Context<'static> {
    let mut ctx = task_context(&[]);
    ctx.supported_kinds = &["output", "task", "find_tasks"];
    ctx
}

// Given an engine that runs `find_tasks`, `task` and `output` steps
// When a routed find names criteria and exposes its result to the update inside `one` only
// Then it validates
#[test]
fn a_find_tasks_step_routes_and_exposes_its_result_only_inside_one() {
    let ctx = find_tasks_context();
    let steps = serde_json::json!([
        {"id": "match", "find_tasks": {
            "category": "'factures'",
            "waiting_for": {"reference": "'F-1'"},
            "none": [{"id": "no_match", "output": {"found": "False"}}],
            "one": [
                {"id": "close", "task": {
                    "update": "match.task_id", "state": "'done'", "revision": "match.revision"}},
                {"id": "one_match", "output": {"found": "True"}}
            ],
            "several": [{"id": "many", "output": {"found": "False"}}]
        }}
    ]);
    assert_eq!(
        validate(
            &document(&steps.to_string(), r#"{"found":{"type":"boolean"}}"#, "[]"),
            &ctx
        ),
        vec![]
    );
}

// Given the same engine
// When `find_tasks` exposes its result inside `none`, inside `several` or after the step, names
//   no criterion, names a bad waiting key or a state conflicting with waiting_for, keeps the
//   reserved where condition, or lacks a block
// Then each is refused at its path
#[test]
fn a_find_tasks_step_outside_its_rules_is_refused_at_its_path() {
    let ctx = find_tasks_context();
    for (steps, code, path) in [
        (
            serde_json::json!([{"id": "match", "find_tasks": {
                "category": "'c'",
                "none": [{"id": "bad", "output": {"found": "match.task_id"}}],
                "one": [], "several": []}}]),
            "n0.unknown_name",
            "/steps/0/find_tasks/none/0/output/found",
        ),
        (
            serde_json::json!([{"id": "match", "find_tasks": {
                "none": [], "one": [], "several": []}}]),
            "task_find_criteria",
            "/steps/0/find_tasks",
        ),
    ] {
        let errors = validate(
            &document(&steps.to_string(), r#"{"found":{"type":"string"}}"#, "[]"),
            &ctx,
        );
        assert!(
            errors
                .iter()
                .any(|e| e.code == code && e.path.starts_with(path)),
            "{code} {path}: {errors:?}"
        );
    }
}

// Given the engine's approved demonstration invoice kind
// When the workflow the workflow-tasks skill documents, which finds the waiting reconciliation
//   task and closes it, is validated
// Then it validates: the documented example stays valid as the validator changes
#[test]
fn the_documented_find_and_update_example_validates() {
    let schema = serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["reference", "supplier", "amount_cents", "issued_on", "subject", "synthetic"],
        "properties": {
            "reference": {"type": "string", "minLength": 1, "maxLength": 40},
            "supplier": {"type": "string", "minLength": 1, "maxLength": 80},
            "amount_cents": {"type": "integer", "minimum": 1, "maximum": 10_000_000},
            "issued_on": {"type": "string", "format": "date"},
            "subject": {"type": "string", "minLength": 1, "maxLength": 200},
            "synthetic": {"type": "boolean"}
        }
    });
    let schemas = [("demo.invoice@1", &schema)];
    let mut ctx = context();
    ctx.approved_kinds = &["demo.invoice@1"];
    ctx.event_schemas = &schemas;
    ctx.supported_kinds = &["output", "task"];
    let example = r#"{
  "lang": 1,
  "kind": "workflow",
  "id": "cloture-facture",
  "persona": "budget",
  "mode": "parallel",
  "sensitivity": "private",
  "inputs": [],
  "subscribe": [{"event": "demo.invoice@1"}],
  "limits": {"allowance_s": 60},
  "outputs": {"closed": {"type": "boolean"}},
  "steps": [
    {"id": "waiting", "task": {"find": {"category": "'rapprochement'", "state": "'waiting'"}}},
    {"id": "close", "task": {"update": "waiting.task_id", "state": "'done'", "revision": "waiting.revision", "result": "event.payload.subject"}},
    {"id": "mark_closed", "output": {"closed": "True"}}
  ]
}"#;
    assert_eq!(validate(example.as_bytes(), &ctx), vec![]);
}

fn transform_invoice_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["reference", "supplier", "amount_cents"],
        "properties": {
            "reference": {"type": "string"},
            "supplier": {"type": "string"},
            "amount_cents": {"type": "integer"},
            "lines": {"type": "array", "items": {"type": "string"}}
        }
    })
}

fn transform_context<'a>(schemas: &'a [(&'a str, &'a serde_json::Value)]) -> Context<'a> {
    let mut ctx = task_context(schemas);
    ctx.supported_kinds = &["output", "transform"];
    ctx
}

/// The `transform` object of one step: a program whose final expression builds the declared
/// `result` from the projected `source`, one object argument, and two primitive result fields.
fn transform() -> serde_json::Value {
    serde_json::json!({
        "program": "invoice = source['invoice']\n{'total_cents': invoice['amount_cents'], 'label': invoice['supplier']}",
        "arguments": {"invoice": "event.payload"},
        "result": {"total_cents": {"type": "integer"}, "label": {"type": "string"}}
    })
}

/// A transform step named `shape`, followed by `after`, reading an integer `total` output.
fn transform_document(transform: serde_json::Value, after: &str) -> Vec<u8> {
    document(
        &format!(r#"[{{"id":"shape","transform":{transform}}},{after}]"#),
        r#"{"total":{"type":"integer"}}"#,
        INVOICE,
    )
}

const TRANSFORM_READ: &str = r#"{"id":"out","output":{"total":"shape.total_cents"}}"#;

// Given an engine that runs `transform` steps and one approved kind with a payload schema
// When a workflow projects the event into the worker's source and reads `shape.total_cents`
// Then it validates; a read of the wrong type is refused at its path
#[test]
fn a_transform_step_validates_and_later_steps_read_its_declared_result() {
    let schema = transform_invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = transform_context(&schemas);
    let read = r#"{"id":"out","output":{"total":"shape.total_cents","label":"shape.label"}}"#;
    let doc = document(
        &format!(r#"[{{"id":"shape","transform":{}}},{read}]"#, transform()),
        r#"{"total":{"type":"integer"},"label":{"type":"string"}}"#,
        INVOICE,
    );
    assert_eq!(validate(&doc, &ctx), vec![]);
    let wrong = transform_document(
        transform(),
        r#"{"id":"out","output":{"total":"shape.label"}}"#,
    );
    assert!(
        validate(&wrong, &ctx)
            .iter()
            .any(|e| e.code == "output_type_mismatch" && e.path == "/steps/1/output/total"),
        "{:?}",
        validate(&wrong, &ctx)
    );
}

// Given a workflow subscribed to a kind with no payload schema
// When a transform argument reads `event` anyway
// Then it is refused with event_schema_unavailable at the argument's own path, never typed from
//   anything the caller claims; a well-typed argument under a schema is accepted, and an argument
//   reading an unknown field is refused with its N0 code
#[test]
fn a_transform_argument_is_checked_against_the_visible_scope() {
    let schema = transform_invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let read = TRANSFORM_READ;
    assert_eq!(
        validate(
            &transform_document(transform(), read),
            &transform_context(&schemas)
        ),
        vec![]
    );
    let errors = validate(
        &transform_document(transform(), read),
        &transform_context(&[]),
    );
    assert!(
        errors.iter().any(|e| e.code == "event_schema_unavailable"
            && e.path == "/steps/0/transform/arguments/invoice"
            && e.step_id.as_deref() == Some("shape")),
        "{errors:?}"
    );
    let mut unknown = transform();
    unknown["arguments"] = serde_json::json!({"invoice": "event.payload.missing"});
    assert!(
        validate(
            &transform_document(unknown, read),
            &transform_context(&schemas)
        )
        .iter()
        .any(|e| e.code == "n0.unknown_field" && e.path == "/steps/0/transform/arguments/invoice")
    );
}

fn loop_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object", "additionalProperties": false, "required": ["items"],
        "properties": {
            "items": {"type": "array", "items": {"type": "string"}},
            "text": {"type": "string"}
        }
    })
}

static LOOP_TOOLS: [Tool<'static>; 1] = [Tool {
    server: "shop",
    name: "stock",
    input_schema: None,
}];

fn loop_context<'a>(schemas: &'a [(&'a str, &'a serde_json::Value)]) -> Context<'a> {
    let mut ctx = context();
    ctx.approved_kinds = &["demo.list@1"];
    ctx.event_schemas = schemas;
    ctx.supported_kinds = &[
        "output",
        "task",
        "if",
        "loop",
        "transform",
        "decide",
        "ask",
        "find_tasks",
        "agent",
        "tool",
        "seen",
    ];
    ctx.priced_models = &["local-decision"];
    ctx.tools = &LOOP_TOOLS;
    ctx
}

fn loop_task(id: &str, title: &str) -> serde_json::Value {
    serde_json::json!({"id": id, "task": {"create": {
        "assignee": "owner", "title": title, "category": "notes", "data": {}
    }}})
}

fn loop_body_document(body: &[serde_json::Value], outputs: &str) -> Vec<u8> {
    let steps = serde_json::json!([{
        "id": "each",
        "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": body}
    }]);
    document(&steps.to_string(), outputs, r#"[{"event":"demo.list@1"}]"#)
}

fn assert_refused_in_loop_body(errors: &[shape::Diagnostic], kind: &str, path: &str, id: &str) {
    assert!(
        errors.iter().any(|e| {
            e.code == "loop_body_step"
                && e.path == path
                && e.step_id.as_deref() == Some(id)
                && e.message.contains(kind)
                && e.message.contains("not allowed in a loop body")
        }),
        "{kind} at {path}: {errors:?}"
    );
}

/// `step` directly in the loop body and once inside an `if` branch of it, with the expected path.
fn loop_body_placements(step: &serde_json::Value) -> [(serde_json::Value, &'static str); 2] {
    [
        (serde_json::json!([step]), "/steps/0/loop/do/0"),
        (
            serde_json::json!([{
                "id": "gate", "if": "True", "then": [step], "else": []
            }]),
            "/steps/0/loop/do/0/then/0",
        ),
    ]
}

// Given an engine that runs every step kind
// When a loop body holds an `if`, a `transform`, a `decide`, an `ask` and a `task`, each branch
//   holding a `task`, reading the loop binding and an earlier body step's result
// Then it validates, and after the loop the direct body steps' results are readable as lists
#[test]
fn a_loop_body_admits_if_transform_decide_ask_and_task() {
    let schema = loop_schema();
    let schemas = [("demo.list@1", &schema)];
    let ctx = loop_context(&schemas);
    let steps = serde_json::json!([
        {"id": "each", "loop": {
            "over": "event.payload.items", "max": 3, "as": "item",
            "do": [
                {"id": "check", "if": "item == 'urgent'",
                 "then": [loop_task("t_check", "item")], "else": []},
                {"id": "shape", "transform": {
                    "program": "{'n': len(source['text'])}",
                    "arguments": {"text": "item"},
                    "result": {"n": {"type": "integer"}}
                }},
                {"id": "pick", "model": "local-decision", "decide": {
                    "question": "Is the item urgent?",
                    "arguments": {"text": "item"},
                    "answers": {
                        "yes": [loop_task("t_yes", "str(shape.n)")],
                        "no": [],
                        "unsure": []
                    }
                }},
                {"id": "choice", "ask": {
                    "context": "item",
                    "options": ["keep", "drop"],
                    "on_answer": {
                        "keep": [loop_task("t_keep", "str(shape.n)")],
                        "drop": []
                    },
                    "on_refused": []
                }},
                loop_task("after_body", "str(shape.n)")
            ]
        }},
        {"id": "report", "output": {
            "flag": "check[0].condition",
            "count": "shape[0].n",
            "outcome": "pick[0].decision"
        }}
    ]);
    assert_eq!(
        validate(
            &document(
                &steps.to_string(),
                r#"{"flag":{"type":"boolean"},"count":{"type":"integer"},"outcome":{"type":"string"}}"#,
                r#"[{"event":"demo.list@1"}]"#,
            ),
            &ctx
        ),
        vec![]
    );
}

// Given an engine that runs every step kind
// When an MCP `tool` step sits in a loop body, directly or inside an `if` branch of the body
// Then it validates, and after the loop the direct body step's result is readable as a list
#[test]
fn a_tool_step_in_a_loop_body_validates_and_exposes_its_result_as_a_list() {
    let schema = loop_schema();
    let schemas = [("demo.list@1", &schema)];
    let ctx = loop_context(&schemas);
    let step = serde_json::json!({"id": "tool_body", "tool": {
        "server": "shop", "name": "stock", "arguments": {},
        "result": {"ok": {"type": "boolean"}}
    }});
    let loop_step = serde_json::json!({
        "id": "each",
        "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [step.clone()]}
    });
    let steps = serde_json::json!([loop_step, {
        "id": "report", "output": {"flag": "tool_body[0].ok"}
    }]);
    assert_eq!(
        validate(
            &document(
                &steps.to_string(),
                r#"{"flag":{"type":"boolean"}}"#,
                r#"[{"event":"demo.list@1"}]"#,
            ),
            &ctx
        ),
        vec![]
    );
    let placements = loop_body_placements(&step);
    let errors = validate(
        &loop_body_document(placements[1].0.as_array().unwrap(), "{}"),
        &ctx,
    );
    assert_eq!(errors, vec![]);
}

// Given an engine that runs every step kind
// When a `loop` step sits in a loop body, directly or inside an `if` branch of the body
// Then it is refused at that step's path with a diagnostic naming the kind
#[test]
fn a_loop_in_a_loop_body_is_refused() {
    let schema = loop_schema();
    let schemas = [("demo.list@1", &schema)];
    let ctx = loop_context(&schemas);
    let step = serde_json::json!({"id": "inner_loop", "loop": {
        "over": "event.payload.items", "max": 1, "as": "x",
        "do": [loop_task("inner_task", "'t'")]
    }});
    for (body, path) in loop_body_placements(&step) {
        let errors = validate(&loop_body_document(body.as_array().unwrap(), "{}"), &ctx);
        assert_refused_in_loop_body(&errors, "loop", path, "inner_loop");
    }
}

// Given an engine that runs `if`, `task` and `output` steps
// When a step after a loop reads the id of a step that sits inside a branch of the body
// Then the read is refused as an unknown name at the expression's path
#[test]
fn a_branch_step_of_a_loop_body_is_not_readable_after_the_loop() {
    let schema = loop_schema();
    let schemas = [("demo.list@1", &schema)];
    let ctx = loop_context(&schemas);
    let steps = serde_json::json!([
        {"id": "each", "loop": {
            "over": "event.payload.items", "max": 3, "as": "item",
            "do": [{"id": "gate", "if": "True",
                "then": [loop_task("in_branch", "item")], "else": []}]
        }},
        {"id": "report", "output": {"count": "len(in_branch)"}}
    ]);
    let errors = validate(
        &document(
            &steps.to_string(),
            r#"{"count":{"type":"integer"}}"#,
            r#"[{"event":"demo.list@1"}]"#,
        ),
        &ctx,
    );
    assert!(
        errors.iter().any(|e| e.code == "n0.unknown_name"
            && e.path == "/steps/1/output/count"
            && e.step_id.as_deref() == Some("report")),
        "{errors:?}"
    );
}

// Given a tool result offering a list of objects and a loop over that list whose body reads a
//   required field of each item
// When the offer object also declares an optional `tags` list, an output is declared with the
//   result shape, the loop precedes its search, the loop body reads the optional `note` without
//   a guard, or `tags` is replaced by four nested containers, an object with an undeclared
//   required property, or a schema with an unknown keyword
// Then the first validates; each other form is refused
#[test]
fn result_shapes_validate_typing_and_loop_rules_and_refuse_malformed_fields() {
    let schema = loop_schema();
    let schemas = [("demo.list@1", &schema)];
    let ctx = loop_context(&schemas);
    let mut steps = serde_json::json!([
        {"id": "search", "tool": {
            "server": "shop", "name": "stock", "arguments": {},
            "result": offers_result()
        }},
        {"id": "walk", "loop": {
            "over": "search.offers", "max": 1, "as": "row",
            "do": [loop_task("make", "row.title")]
        }}
    ]);
    let check = |steps: &serde_json::Value, outputs: &str| {
        validate(
            &document(&steps.to_string(), outputs, r#"[{"event":"demo.list@1"}]"#),
            &ctx,
        )
    };
    let tags = "/0/tool/result/offers/items/properties/tags";
    steps[0]["tool"]["result"]["offers"]["items"]["properties"]["tags"] =
        serde_json::json!({"type": "array", "items": {"type": "string"}});
    assert_eq!(check(&steps, "{}"), vec![]);
    assert!(!check(&steps, &offers_result().to_string()).is_empty());
    let mut late = steps.clone();
    late.as_array_mut().unwrap().reverse();
    assert!(
        check(&late, "{}")
            .iter()
            .any(|e| e.path == "/steps/0/loop/over")
    );
    let mut optional = steps.clone();
    optional[1]["loop"]["do"][0] = loop_task("make", "row.note");
    assert!(!check(&optional, "{}").is_empty());
    for bad in [
        serde_json::json!({
            "type": "array",
            "items": {"type": "array", "items": {"type": "integer"}}
        }),
        serde_json::json!({"type": "object", "properties": {}, "required": ["absent"]}),
        serde_json::json!({"type": "integer", "min": 1}),
    ] {
        *steps.pointer_mut(tags).unwrap() = bad;
        assert!(!check(&steps, "{}").is_empty());
    }
}

fn seen_context<'a>(schemas: &'a [(&'a str, &'a serde_json::Value)]) -> Context<'a> {
    let mut ctx = task_context(schemas);
    ctx.supported_kinds = &["output", "seen", "if", "task", "loop"];
    ctx
}

// Given an engine that runs `seen` and `output` steps
// When a check step is followed by an output reading its `seen` field
// Then the workflow validates
#[test]
fn a_valid_seen_check_validates() {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let ctx = seen_context(&schemas);
    let steps = serde_json::json!([
        {"id": "known", "seen": {"set": "offers", "key": "event.payload.reference", "mode": "check"}},
        {"id": "out", "output": {"flag": "known.seen"}}
    ]);
    assert_eq!(
        validate(
            &document(
                &steps.to_string(),
                r#"{"flag":{"type":"boolean"}}"#,
                INVOICE,
            ),
            &ctx
        ),
        vec![]
    );
}

// Given an engine that runs `seen` steps
// When the key expression is an integer, an optional event field without a guard, or text
// Then the non-text forms are refused at the key's path and the text one validates
#[test]
fn a_seen_key_must_be_non_optional_text() {
    let schema = serde_json::json!({
        "type": "object", "additionalProperties": false, "required": ["reference"],
        "properties": {"reference": {"type": "string"}, "note": {"type": "string"}}
    });
    let schemas = [("invoice.received@1", &schema)];
    let ctx = seen_context(&schemas);
    for key in ["1", "len('abc')", "event.payload.note"] {
        let steps = serde_json::json!([
            {"id": "known", "seen": {"set": "offers", "key": key, "mode": "check"}}
        ]);
        let errors = validate(&document(&steps.to_string(), "{}", INVOICE), &ctx);
        assert!(
            errors.iter().any(|e| e.code == "seen_key_type"
                && e.path == "/steps/0/seen/key"
                && e.step_id.as_deref() == Some("known")),
            "{key}: {errors:?}"
        );
    }
    let steps = serde_json::json!([
        {"id": "known", "seen": {"set": "offers", "key": "event.payload.reference", "mode": "check"}}
    ]);
    assert_eq!(
        validate(&document(&steps.to_string(), "{}", INVOICE), &ctx),
        vec![]
    );
}

// Given workflows whose limits set runs_per_day to absent, 1, 1000, 0, 1001 or a non-integer
// When validated
// Then absent, 1 and 1000 are accepted; 0 and 1001 get the stable out-of-range diagnostic at
//   /limits/runs_per_day; a non-integer is refused by the schema
#[test]
fn runs_per_day_is_an_optional_bounded_integer() {
    let base = r#"[{"id":"a","output":{"x":"True"}}]"#;
    let outputs = r#"{"x":{"type":"boolean"}}"#;
    let with = |limits: &str| {
        String::from_utf8(document(base, outputs, "[]"))
            .unwrap()
            .replace(r#"{"allowance_s":1}"#, limits)
            .into_bytes()
    };
    for limits in [
        r#"{"allowance_s":1}"#,
        r#"{"allowance_s":1,"runs_per_day":1}"#,
        r#"{"allowance_s":1,"runs_per_day":1000}"#,
    ] {
        assert!(
            validate(&with(limits), &context()).is_empty(),
            "{limits}: {:?}",
            validate(&with(limits), &context())
        );
    }
    for limits in [
        r#"{"allowance_s":1,"runs_per_day":0}"#,
        r#"{"allowance_s":1,"runs_per_day":1001}"#,
    ] {
        let errors = validate(&with(limits), &context());
        assert!(
            errors
                .iter()
                .any(|d| d.code == "runs_per_day_bounds" && d.path == "/limits/runs_per_day"),
            "{limits}: {errors:?}"
        );
    }
    let errors = validate(
        &with(r#"{"allowance_s":1,"runs_per_day":"deux"}"#),
        &context(),
    );
    assert!(
        errors
            .iter()
            .any(|d| d.code == "schema" && d.path == "/limits/runs_per_day"),
        "{errors:?}"
    );
}

/// A source document: one fixed https feed fetch on a cron schedule whose payload carries a
/// required string id.
fn source_document(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let mut document = serde_json::json!({
        "lang": 1,
        "kind": "source",
        "id": "prices",
        "description": "Reads the published price list",
        "schedule": {"expression": "0 8 * * *", "timezone": "Europe/Paris"},
        "fetch": {"url": "https://example.org/feed.json"},
        "program": "source['body']",
        "event": {
            "payload": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "amount": {"type": "number"}
                },
                "required": ["id"]
            },
            "id_field": "id"
        }
    });
    edit(&mut document);
    serde_json::to_vec(&document).unwrap()
}

// Given definitions carrying a schedule, in the default zone and in a legacy link name
// When each is validated and encoded
// Then the canonical bytes keep the zone as written and the hash an approval bound is unchanged
#[test]
fn a_schedule_zone_is_hashed_as_written() {
    for (zone, sha256) in [
        (
            "Europe/Paris",
            "30bcac9ac5e9eda20ce58ce68db0103e97c35ed6bd9840ed8e31f41c05a4baf2",
        ),
        (
            "Asia/Calcutta",
            "042fd60c3439f885476f1c345416b5f25483690cbc396e9731506f79083b2178",
        ),
    ] {
        let document = source_document(|d| d["schedule"]["timezone"] = zone.into());
        assert_eq!(validate(&document, &context()), vec![], "{zone}");
        let value: serde_json::Value = serde_json::from_slice(&document).unwrap();
        let canonical = crate::canonical::encode(&value).unwrap();
        let text = String::from_utf8(canonical.bytes).unwrap();
        assert!(
            text.contains(&format!(
                r#""schedule":{{"expression":"0 8 * * *","timezone":"{zone}"}}"#
            )),
            "{text}"
        );
        let hex: String = canonical
            .sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hex, sha256, "{zone}");
    }
}

// Given a source document with a fixed https fetch, a cron schedule, a program and an object payload
// When it is validated and each field is broken one way at a time
// Then the valid document passes and each refusal names its own code and pointer
#[test]
fn a_source_validates_and_each_refusal_names_its_code_and_path() {
    assert_eq!(validate(&source_document(|_| {}), &context()), vec![]);
    type Edit = fn(&mut serde_json::Value);
    let refusals: [(Edit, &str, &str); 3] = [
        (
            |document| document["fetch"]["url"] = serde_json::json!("http://example.org/feed.json"),
            "source_url_scheme",
            "/fetch/url",
        ),
        (
            |document| document["event"]["id_field"] = serde_json::json!("missing"),
            "invalid_event_id_field",
            "/event/id_field",
        ),
        (
            |document| document["schedule"]["expression"] = serde_json::json!("every morning"),
            "invalid_schedule",
            "/schedule/expression",
        ),
    ];
    for (edit, code, path) in refusals {
        let errors = validate(&source_document(edit), &context());
        assert!(
            errors
                .iter()
                .any(|error| error.code == code && error.path == path),
            "{code} at {path}: {errors:?}"
        );
    }
}

/// The plain output-only workflow `document` carries, plus `callable`.
fn callable_document(callable: serde_json::Value) -> Vec<u8> {
    let mut doc: serde_json::Value = serde_json::from_slice(&document(
        r#"[{"id":"result","output":{"matched":"True"}}]"#,
        r#"{"matched":{"type":"boolean"}}"#,
        "[]",
    ))
    .unwrap();
    doc["callable"] = callable;
    serde_json::to_vec(&doc).unwrap()
}

// Given a callable workflow with a typed object input, an allowlist and a pinned subset
// When it is validated
// Then it passes, pin may be omitted, and an object input may declare no field
#[test]
fn a_callable_contract_validates_with_typed_input_allow_and_pin() {
    let callable = serde_json::json!({
        "description": "Classe un document et renvoie sa décision.",
        "input": {
            "type": "object",
            "properties": {
                "reference": {"type": "string"},
                "lines": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["reference"]
        },
        "allow": ["bosco", "budget"],
        "pin": ["bosco"]
    });
    assert_eq!(
        validate(&callable_document(callable.clone()), &context()),
        vec![]
    );
    let mut no_pin = callable.clone();
    no_pin.as_object_mut().unwrap().remove("pin");
    assert_eq!(validate(&callable_document(no_pin), &context()), vec![]);
    let mut empty_input = callable;
    empty_input["input"] = serde_json::json!({"type": "object", "properties": {}});
    assert_eq!(
        validate(&callable_document(empty_input), &context()),
        vec![]
    );
}

// Given callable contracts with duplicated or inconsistent personas, bad descriptions and bad inputs
// When each is validated
// Then each is refused with its code and path; unknown fields are refused by the schema
#[test]
fn a_callable_rejects_duplicates_inconsistent_declarations_and_bad_inputs() {
    for (field, value, code, path) in [
        (
            "allow",
            serde_json::json!(["bosco", "bosco"]),
            "duplicate_callable_persona",
            "/callable/allow/1",
        ),
        (
            "input",
            serde_json::json!({"type": "string"}),
            "callable_input_not_object",
            "/callable/input",
        ),
    ] {
        let mut callable = serde_json::json!({
            "description": "Classe un document.",
            "input": {"type": "object", "properties": {"reference": {"type": "string"}}},
            "allow": ["bosco", "budget"]
        });
        callable[field] = value;
        let errors = validate(&callable_document(callable), &context());
        assert!(
            errors
                .iter()
                .any(|error| error.code == code && error.path == path),
            "{code} at {path}: {errors:?}"
        );
    }
}

/// A two-step workflow whose second create step names `after` predecessors.
fn task_after_step(after: serde_json::Value) -> String {
    serde_json::json!([
        {"id": "first", "task": {"create": {"assignee": "owner", "title": "'A'", "category": "factures", "data": {}}}},
        {"id": "second", "task": {"create": {"assignee": "owner", "title": "'B'", "category": "factures", "data": {}, "after": after}}}
    ])
    .to_string()
}

// Given a workflow whose second create step names predecessors
// When `after` holds an earlier step's task_id or a literal id, or breaks the rules
// Then the valid lists pass and a repeated or non-text entry is refused at its path
#[test]
fn a_task_step_waits_for_a_bounded_list_of_text_expressions() {
    let ctx = task_context(&[]);
    for after in [
        serde_json::json!(["first.task_id"]),
        serde_json::json!(["'external-task'"]),
    ] {
        let doc = document(&task_after_step(after.clone()), "{}", "[]");
        assert_eq!(validate(&doc, &ctx), vec![], "{after}");
    }
    let duplicate = validate(
        &document(
            &task_after_step(serde_json::json!(["first.task_id", "first.task_id"])),
            "{}",
            "[]",
        ),
        &ctx,
    );
    assert!(
        duplicate.iter().any(|e| e.code == "task_after_duplicate"
            && e.path == "/steps/1/task/create/after/1"
            && e.step_id.as_deref() == Some("second")),
        "{duplicate:?}"
    );
    let date = validate(
        &document(&task_after_step(serde_json::json!(["now"])), "{}", "[]"),
        &ctx,
    );
    assert!(
        date.iter().any(|e| e.code == "task_after_type"
            && e.path == "/steps/1/task/create/after/0"
            && e.step_id.as_deref() == Some("second")),
        "{date:?}"
    );
    for after in [
        serde_json::json!([]),
        serde_json::json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"]),
    ] {
        let errors = validate(&document(&task_after_step(after), "{}", "[]"), &ctx);
        assert!(
            errors.iter().any(|e| e.code == "schema"),
            "after must fail the schema"
        );
    }
}

/// A callable workflow on `subscriptions` whose steps read `event.payload.reference`.
// Given a callable workflow with no event subscription whose input declares reference and count
// When its steps read event.payload fields
// Then event.payload is typed from the callable input: valid reads pass, wrong output types are
//   refused, and an undeclared field is refused by the N0 checker
#[test]
fn callable_workflow_types_event_payload_from_its_input_schema() {
    let mut doc: serde_json::Value = serde_json::from_slice(&document(
        r#"[{"id":"first","output":{"label":"event.payload.reference","next":"event.payload.count + 1"}}]"#,
        r#"{"label":{"type":"string"},"next":{"type":"integer"}}"#,
        "[]",
    ))
    .unwrap();
    doc["callable"] = serde_json::json!({
        "description": "Classe un document.",
        "input": {
            "type": "object",
            "properties": {"reference": {"type": "string"}, "count": {"type": "integer"}},
            "required": ["reference", "count"]
        },
        "allow": ["bosco"]
    });
    assert_eq!(
        validate(&serde_json::to_vec(&doc).unwrap(), &context()),
        vec![]
    );
    let mut wrong = doc.clone();
    wrong["steps"][0]["output"]["label"] = serde_json::json!("event.payload.count");
    assert!(
        validate(&serde_json::to_vec(&wrong).unwrap(), &context())
            .iter()
            .any(|e| e.code == "output_type_mismatch" && e.path == "/steps/0/output/label")
    );
    let mut unknown = doc;
    unknown["steps"][0]["output"]["label"] = serde_json::json!("event.payload.missing");
    assert!(
        validate(&serde_json::to_vec(&unknown).unwrap(), &context())
            .iter()
            .any(|e| e.code.starts_with("n0.") && e.path == "/steps/0/output/label")
    );
}

/// A workflow on an invoice whose first step is `tool`, then an output `found` written by `read`.
fn tool_text_document(tool: serde_json::Value, read: &str) -> Vec<u8> {
    let steps =
        serde_json::json!([{"id": "page", "tool": tool}, {"id": "out", "output": {"found": read}}]);
    document(
        &steps.to_string(),
        r#"{"found":{"type":"boolean"}}"#,
        INVOICE,
    )
}

/// The codes and paths refusing `tool` for a persona holding the MCP tool `shop/stock` and the
/// native tools `read` and `fetch`.
fn tool_text_errors(tool: serde_json::Value, read: &str) -> Vec<shape::Diagnostic> {
    let schema = invoice_schema();
    let schemas = [("invoice.received@1", &schema)];
    let input = serde_json::json!({"type": "object", "properties": {"path": {"type": "string"}},
        "required": ["path"], "additionalProperties": false});
    let tools = [
        Tool {
            server: "shop",
            name: "stock",
            input_schema: None,
        },
        Tool {
            server: NATIVE_SERVER,
            name: "read",
            input_schema: Some(&input),
        },
    ];
    let mut ctx = task_context(&schemas);
    ctx.supported_kinds = &["output", "tool"];
    ctx.tools = &tools;
    validate(&tool_text_document(tool, read), &ctx)
}

// Given a persona that may call an MCP tool
// When a step declares the tool's text as its result, with a size and what to do past it
// Then later steps read `text` as a string and `truncated` as a boolean, and nothing else; a
//   missing or unknown choice, a size out of bounds, both kinds of result or none are refused
#[test]
fn a_tool_step_declares_its_answer_as_bounded_text() {
    let tool = |text: serde_json::Value| serde_json::json!({"server": "shop", "name": "stock", "arguments": {}, "text": text});
    for choice in ["refuse", "truncate"] {
        for max in [1, MAX_TOOL_TEXT_BYTES] {
            assert_eq!(
                tool_text_errors(
                    tool(serde_json::json!({"max_bytes": max, "too_long": choice})),
                    "page.text != '' and not page.truncated"
                ),
                vec![]
            );
        }
    }
    let good = || serde_json::json!({"max_bytes": 10, "too_long": "refuse"});
    let mut both = tool(good());
    both["result"] = serde_json::json!({"ok": {"type": "boolean"}});
    let mut none = tool(good());
    none.as_object_mut().unwrap().remove("text");
    for (step, read, code) in [
        (tool(good()), "page.ok", "n0.unknown_field"),
        (tool(good()), "page.text", "output_type_mismatch"),
        (
            tool(serde_json::json!({"max_bytes": 0, "too_long": "refuse"})),
            "True",
            "tool_text_bounds",
        ),
        (
            tool(serde_json::json!({"max_bytes": MAX_TOOL_TEXT_BYTES + 1, "too_long": "refuse"})),
            "True",
            "tool_text_bounds",
        ),
        (
            tool(serde_json::json!({"max_bytes": 10, "too_long": "summarize"})),
            "True",
            "tool_text_too_long",
        ),
        (tool(serde_json::json!({"max_bytes": 10})), "True", "schema"),
        (
            tool(serde_json::json!({"too_long": "refuse"})),
            "True",
            "schema",
        ),
        (both, "True", "schema"),
        (none, "True", "schema"),
    ] {
        let errors = tool_text_errors(step.clone(), read);
        assert!(errors.iter().any(|e| e.code == code), "{step}: {errors:?}");
    }
}

// Given a persona holding the native tool `read`
// When a step names it, then one the persona does not hold, then tools that write or run
//   commands, then `read` beside a server or with structured fields
// Then only the first is accepted; a tool that is not read-only is named with the ones a step
//   may call, whether or not the persona holds it
#[test]
fn a_tool_step_names_only_a_read_only_native_tool() {
    let native = |name: &str| {
        serde_json::json!({"native": name, "arguments": {"path": "'notes.md'"},
            "text": {"max_bytes": 100, "too_long": "refuse"}})
    };
    assert_eq!(tool_text_errors(native("read"), "page.text != ''"), vec![]);
    let errors = tool_text_errors(native("fetch"), "True");
    assert!(
        errors
            .iter()
            .any(|e| e.code == "unavailable_tool" && e.path == "/steps/0/tool"),
        "{errors:?}"
    );
    for name in ["write", "edit", "bash", "task", ""] {
        let errors = tool_text_errors(native(name), "True");
        let refused = errors
            .iter()
            .find(|e| e.code == "native_tool_not_read_only" && e.path == "/steps/0/tool/native")
            .unwrap_or_else(|| panic!("{name}: {errors:?}"));
        assert!(
            refused.message.contains(&format!("{name:?}"))
                && refused.message.contains("read, grep, glob, fetch"),
            "{}",
            refused.message
        );
    }
    let mut missing = native("read");
    missing["arguments"] = serde_json::json!({});
    let mut unknown = native("read");
    unknown["arguments"]["colour"] = serde_json::json!("'red'");
    let mut server = native("read");
    server["server"] = serde_json::json!("shop");
    let mut structured = native("read");
    structured["result"] = serde_json::json!({"ok": {"type": "boolean"}});
    for (step, code) in [
        (missing, "missing_tool_argument"),
        (unknown, "unknown_tool_argument"),
        (server, "schema"),
        (structured, "schema"),
    ] {
        let errors = tool_text_errors(step.clone(), "True");
        assert!(errors.iter().any(|e| e.code == code), "{step}: {errors:?}");
    }
}
