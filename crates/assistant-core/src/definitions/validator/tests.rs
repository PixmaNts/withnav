use super::*;

fn context(scope: &scope::Scope) -> Context<'_> {
    Context {
        reserved_ids: &["event"],
        approved_kinds: &["mail.received@1"],
        priced_models: &[],
        declared_tools: &[],
        authorized_tools: &[],
        known_inputs: &[],
        initial_scope: scope,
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
    let mut event_scope = scope::Scope::new();
    event_scope.insert("event".into(), scope::Type::String);
    assert!(
        validate(
            &document(
                r#"[{"id":"a","output":{"x":"True"}}]"#,
                r#"{"x":{"type":"boolean"}}"#,
                "[]"
            ),
            &context(&event_scope)
        )
        .iter()
        .any(|e| e.code == "unsupported_initial_scope")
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
