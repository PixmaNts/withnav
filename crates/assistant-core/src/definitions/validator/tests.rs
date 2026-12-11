use super::*;

fn context(_: &scope::Scope) -> Context<'static> {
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
    }
}
fn document(steps: &str, outputs: &str, subscriptions: &str) -> Vec<u8> {
    format!(r#"{{"lang":1,"kind":"workflow","id":"w","persona":"p","mode":"parallel","sensitivity":"private","inputs":[],"subscribe":{subscriptions},"limits":{{"allowance_s":1}},"outputs":{outputs},"steps":{steps}}}"#).into_bytes()
}
#[test]
fn valid_workflow_and_type_counterexample() {
    let scope = scope::Scope::new();
    let good = document(
        r#"[{"id":"result","output":{"matched":"True"}}]"#,
        r#"{"matched":{"type":"boolean"}}"#,
        "[]",
    );
    assert!(validate(&good, &context(&scope)).is_empty());
    let bad = document(
        r#"[{"id":"result","output":{"matched":"42"}}]"#,
        r#"{"matched":{"type":"boolean"}}"#,
        "[]",
    );
    assert!(
        validate(&bad, &context(&scope))
            .iter()
            .any(|d| d.code == "output_type_mismatch" && d.path == "/steps/0/output/matched")
    );
}
#[test]
fn validation_counterexamples_have_locations() {
    let scope = scope::Scope::new();
    let bad = document(
        r#"[{"id":"event","output":{"matched":"True"}},{"id":"event","output":{"other":"1"}}]"#,
        r#"{"matched":{"type":"boolean"}}"#,
        r#"[{"event":"mail.received"}]"#,
    );
    let errors = validate(&bad, &context(&scope));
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
    let scope = scope::Scope::new();
    let output = r#"[{"id":"a","output":{"x":"True"}},{"id":"b","output":{"x":"False"}}]"#;
    let errors = validate(
        &document(output, r#"{"x":{"type":"boolean"}}"#, "[]"),
        &context(&scope),
    );
    assert!(
        errors
            .iter()
            .any(|e| e.code == "duplicate_output_write" && e.path == "/steps/1/output/x")
    );
    let mut restricted = context(&scope);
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
    let errors = validate(&document(ask, "{}", "[]"), &context(&scope));
    assert!(errors.iter().any(|e| e.code == "unregistered_executor"));
    assert!(
        errors
            .iter()
            .any(|e| e.code == "missing_answer" && e.path == "/steps/0/ask/on_answer")
    );
}

#[test]
fn unsupported_steps_cannot_be_enabled_by_caller() {
    let scope = scope::Scope::new();
    let mut ctx = context(&scope);
    ctx.supported_kinds = &["ask", "find_tasks", "decide", "output"];
    let ask = r#"[{"id":"a","ask":{"context":"invalid expression ???","options":["yes"],"on_answer":{"yes":[]},"on_refused":[]}}]"#;
    let errors = validate(&document(ask, "{}", "[]"), &ctx);
    assert!(
        errors
            .iter()
            .any(|e| e.code == "unregistered_executor" && e.path == "/steps/0/ask")
    );
}

#[test]
fn invalid_documents_are_refused_at_located_boundaries() {
    let scope = scope::Scope::new();
    let ctx = context(&scope);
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

#[test]
fn illustrative_specification_workflow_is_not_yet_accepted() {
    let example = br#"{
          "lang":1,"kind":"workflow","id":"receipt","persona":"budget","mode":"queued",
          "sensitivity":"private","inputs":["mail.personal"],"subscribe":[{"event":"mail.received@1"}],
          "limits":{"allowance_s":180},"outputs":{"matched":{"type":"boolean"}},
          "steps":[{"id":"kind","decide":{"model":"local-decision","question":"Is this mail a payment receipt?","answers":{
            "yes":[{"id":"match","find_tasks":{"where":"task.category == 'invoice' and task.waiting_for.reference == event.payload.reference",
              "one":[{"id":"close","task":{"update":"match.task","state":"done","result":"event.payload"}},{"id":"out1","output":{"matched":"True"}}],
              "several":[{"id":"which","ask":{"context":"event.payload","options":["choose invoice","ignore"],"on_answer":{
                "choose invoice":[{"id":"close_selected","task":{"update":"which.selected_task","state":"done","result":"event.payload"}},{"id":"out6","output":{"matched":"True"}}],
                "ignore":[{"id":"out7","output":{"matched":"False"}}]},"on_refused":[{"id":"out2","output":{"matched":"False"}}]}}],
              "none":[{"id":"orphan","task":{"create":{"assignee":"owner","title":"Receipt without invoice","data":"event.payload"}}},{"id":"out3","output":{"matched":"False"}}]}}],
            "no":[{"id":"out4","output":{"matched":"False"}}],"unsure":[{"id":"out5","output":{"matched":"False"}}]}}}]}"#;
    let scope = scope::Scope::new();
    let errors = validate(example, &context(&scope));
    assert!(
        errors
            .iter()
            .any(|d| d.code == "schema" && d.path == "/steps/0")
    );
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
    let mut ctx = context(&scope::Scope::new());
    ctx.approved_kinds = &["invoice.received@1", "mail.received@1", "other.received@1"];
    ctx.event_schemas = &schemas;
    let reads = r#"[{"id":"a","output":{"x":"event.payload.reference"}}]"#;
    let outputs = r#"{"x":{"type":"string"}}"#;
    let one = document(reads, outputs, r#"[{"event":"invoice.received@1"}]"#);
    assert_eq!(validate(&one, &ctx), vec![]);
    let wrong_type = document(reads, r#"{"x":{"type":"integer"}}"#, r#"[{"event":"invoice.received@1"}]"#);
    assert!(validate(&wrong_type, &ctx).iter().any(|e| e.code == "output_type_mismatch"));
    let unknown_field = document(
        r#"[{"id":"a","output":{"x":"event.payload.amount"}}]"#,
        outputs,
        r#"[{"event":"invoice.received@1"}]"#,
    );
    assert!(validate(&unknown_field, &ctx).iter().any(|e| e.code.starts_with("n0.")));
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
