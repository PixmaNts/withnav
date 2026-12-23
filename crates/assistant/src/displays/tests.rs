use super::*;
use serde_json::json;

fn events(all: &[(&str, Value)]) -> Vec<EventEnvelope> {
    all.iter()
        .enumerate()
        .map(|(seq, (kind, payload))| {
            serde_json::from_value(json!({"schema_version": 1, "event_id": ulid::Ulid::nil(), "seq": seq, "session_id": ulid::Ulid::nil(),
                "actor_id": "a", "kind": kind, "occurred_at": "", "causation_id": null, "correlation_id": null, "payload": payload}))
            .unwrap()
        })
        .collect()
}

fn call(id: &str, tool: &str, status: &str, output: &str) -> [(&'static str, Value); 2] {
    [
        (
            "tool.pre_call",
            json!({"tool_call_id": id, "name": tool, "args": {"n": id}}),
        ),
        (
            "tool.post_call",
            json!({"tool_call_id": id, "status": status, "output": output, "metadata": {}}),
        ),
    ]
}

// Given two requests of the owner, the second with a question of the persona in its middle
// When the turn is read, whole and up to one of its calls
// Then it holds what was read since his last request alone, a tool called twice is numbered, and
//   neither a failed call nor the conversation's own tools are reads
#[test]
fn a_turn_holds_the_reads_of_one_request() {
    let said = |text: &str| {
        (
            "message.received",
            json!({"source": "user:http", "content": text}),
        )
    };
    let mut all = vec![said("avant")];
    all.extend(call("old", "tasks_read", "ok", "{}"));
    all.push(said("montre"));
    all.extend(call("a", "runs_read", "ok", "{\"x\": 1}"));
    all.push((
        "message.received",
        json!({"source": "user:http", "content": "oui", "answer": {"question_call_id": "q"}}),
    ));
    all.push((
        "message.received",
        json!({"source": "subagent", "content": "fini"}),
    ));
    all.extend(call("b", "read", "error", ""));
    all.extend(call("c", "skill", "ok", "guide"));
    all.extend(call("d", "display", "ok", ""));
    all.extend(call("e", "runs_read", "ok", "[1]"));
    all.extend(call("f", "read", "ok", "une ligne"));
    let all = events(&all);
    let turn = Turn::of(&all, None);
    assert_eq!(turn.question, "montre");
    let names: Vec<_> = turn
        .reads(&BTreeMap::new())
        .into_iter()
        .map(|read| (read.call.name, read.data))
        .collect();
    assert_eq!(
        names,
        [
            ("runs_read#1".into(), Some(json!({"x": 1}))),
            ("runs_read#2".into(), Some(json!([1]))),
            ("read".into(), None)
        ]
    );
    let until = Turn::of(&all, Some("d"));
    assert_eq!(
        until
            .reads(&BTreeMap::new())
            .iter()
            .map(|read| read.call.name.as_str())
            .collect::<Vec<_>>(),
        ["runs_read"]
    );
    assert_eq!(until.done.last().unwrap().id, "d");
}

// Given a request in which a reminder was set, a file was changed, and two servers answered, only
//   the second of which declares that its tool changes nothing
// When a display takes a value from each answer
// Then only the last is a read Bosco vouches for, its words quoted; the others only repeat what the
//   model sent, and are refused with what to do instead
#[test]
fn creating_a_timer_is_not_a_read() {
    let mut all = vec![(
        "message.received",
        json!({"source": "user:http", "content": "montre"}),
    )];
    for tool in [
        "timer_create",
        "edit",
        "mcp__mail__send",
        "mcp__budget__totals",
    ] {
        all.extend(call(
            tool,
            tool,
            "ok",
            "{\"said\": \"312 € de trop\", \"sum\": 312}",
        ));
    }
    let seals = BTreeMap::from([("mcp__budget__totals".to_owned(), "abc".to_owned())]);
    let reads = Turn::of(&events(&all), None).reads(&seals);
    let from = |tool: &str| {
        let list = json!({"type": "list", "items": [{"title": "Dit"}, {"title": "Somme"}], "from": {"read": tool, "values": ["said", "sum"]}});
        read(
            &json!({"title": "t", "summary": "s", "blocks": [list]}),
            &reads,
        )
    };
    for acts in ["timer_create", "edit", "mcp__mail__send"] {
        let refused = from(acts).expect_err(acts);
        assert_eq!(refused[0].path, "blocks[0].from.read", "{acts}");
        assert!(
            refused[0]
                .message
                .contains("write the values, without from"),
            "{refused:?}"
        );
    }
    let drawn = from("mcp__budget__totals").unwrap();
    assert_eq!(drawn.reads, [Some("mcp__budget__totals".to_owned())]);
    let items = serde_json::to_value(&drawn.display).unwrap()["blocks"][0]["items"].clone();
    assert_eq!(
        items,
        json!([{"title": "Dit", "value": "« 312 € de trop »"}, {"title": "Somme", "value": 312.0}])
    );
}

#[test]
fn a_question_is_a_name_of_its_own_length() {
    assert_eq!(title_of("  mes courses ?\nmerci"), "mes courses ?");
    let long = title_of(&"mes courses ".repeat(20));
    assert!(long.chars().count() <= display::limits::TITLE && long.ends_with("courses…"));
}

#[test]
fn an_outside_answer_is_the_text_the_model_read_first() {
    let beside = json!({"result": [1]});
    assert_eq!(data_of("[1]", Some(&beside)), Some(json!([1])));
    assert_eq!(data_of("Un résumé.", Some(&beside)), Some(beside.clone()));
    assert_eq!(data_of("12", Some(&Value::Null)), None);
}

#[test]
fn a_read_that_names_a_date_is_told() {
    let dated = |args: Value| {
        offered(&ReadCall {
            name: "t".into(),
            tool: "t".into(),
            args,
            seal: None,
        })
        .dated
    };
    assert!(dated(json!({"from": "2026-10-01"})) && dated(json!({"month": "depuis 2026-10"})));
    assert!(!dated(json!({"months": 3, "id": "a-2026"})) && !dated(json!({"page": "12-10"})));
}

#[test]
fn a_rhythm_is_an_hour_of_his_day() {
    let rhythm = |every: &str, at: Option<&str>, day: Option<&str>| {
        rhythm_of(&RhythmRequest {
            every: every.into(),
            at: at.map(Into::into),
            day: day.map(Into::into),
        })
    };
    assert_eq!(rhythm("hour", None, None), Some(Rhythm::Hourly));
    assert_eq!(
        rhythm("day", Some("07:30"), None),
        Some(Rhythm::Daily {
            hour: 7,
            minute: 30
        })
    );
    assert_eq!(
        rhythm("week", Some("08:00"), Some("sunday")),
        Some(Rhythm::Weekly {
            day: 0,
            hour: 8,
            minute: 0
        })
    );
    for refused in [
        rhythm("day", None, None),
        rhythm("week", Some("08:00"), None),
        rhythm("hour", Some("08:00"), None),
        rhythm("month", Some("08:00"), None),
    ] {
        assert_eq!(refused, None);
    }
}

// Given the rule that lets a drawing run without a question
// When the owner withdraws it and Bosco starts again
// Then it stays withdrawn, and a start never writes it twice
#[test]
fn a_withdrawn_rule_is_not_given_back() {
    use withnav_harness::permission::rules::RuleFilter;
    let dir = tempfile::tempdir().unwrap();
    let store = withnav_harness::permission::store::PermissionStore::open(dir.path()).unwrap();
    let live = || store.list(&RuleFilter::default()).unwrap();
    tool::allow(dir.path()).unwrap();
    tool::allow(dir.path()).unwrap();
    assert_eq!(live().len(), 1);
    assert!(store.revoke(live()[0].id).unwrap());
    tool::allow(dir.path()).unwrap();
    assert!(live().is_empty());
}
