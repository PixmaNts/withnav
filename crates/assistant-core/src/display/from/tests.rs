use super::*;
use crate::time::zone::named_zone;
use assistant_api::display::{Answer, Block, Display, Scalar};
use serde_json::json;

fn months() -> Value {
    json!({"result": {"total": 1003.5, "items": [
        {"month": "septembre", "shop": {"sum": 301}, "note": "**calme**"},
        {"month": "octobre", "shop": {"sum": "310.25"}, "note": null},
        {"month": "novembre", "shop": {"sum": 342.25}},
        {"month": "décembre", "shop": {"sum": 351}}]},
        "by_day": {"2026-12-01": 12, "2026-12-02": 0}})
}

fn shown(blocks: Value) -> Value {
    json!({"title": "Courses", "summary": "En hausse.", "blocks": blocks})
}

fn filled(blocks: Value) -> Filled {
    fill(
        &shown(blocks),
        &[Read {
            name: "tasks_read",
            held: Held::Own(&months()),
        }],
    )
    .expect("filled")
}

fn faults(blocks: Value) -> Vec<(String, String)> {
    let text = Read {
        name: "read",
        held: Held::Text,
    };
    let (one, two) = (months(), json!([]));
    let reads = [
        Read {
            name: "tasks_read",
            held: Held::Own(&one),
        },
        Read {
            name: "runs_read#1",
            held: Held::Own(&two),
        },
        Read {
            name: "runs_read#2",
            held: Held::Own(&two),
        },
        text,
    ];
    fill(&shown(blocks), &reads)
        .expect_err("refused")
        .into_iter()
        .map(|p| (p.path, p.message))
        .collect()
}

fn chart() -> Value {
    json!({"type": "chart", "kind": "bar", "unit": "€", "series": [{"name": "Courses"}],
        "from": {"read": "tasks_read", "rows": "result.items", "x": "month", "y": ["shop.sum"], "last": 3}})
}

#[test]
fn a_list_entry_that_is_not_an_object_is_reported_not_crashing() {
    let found = faults(json!([{"type": "list", "items": ["Total"],
        "from": {"read": "tasks_read", "values": ["result.total"]}}]));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "blocks[0].items[0]");
    assert!(
        found[0].1.contains("must be an object with a title"),
        "{found:?}"
    );
}

#[test]
fn a_chart_series_that_is_not_an_object_is_reported_not_crashing() {
    let found = faults(json!([{"type": "chart", "kind": "bar", "series": ["a"],
        "from": {"read": "tasks_read", "rows": "result.items", "x": "month", "y": ["shop.sum"]}}]));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "blocks[0].series[0]");
    assert!(
        found[0].1.contains("must be an object with a name"),
        "{found:?}"
    );
}

#[test]
fn an_address_longer_than_a_link_allows_is_left_out_whole() {
    let long = format!("https://a.test/{}", "x".repeat(2100));
    let value = json!([
        {"title": "Long", "link": long},
        {"title": "Court", "link": "https://a.test/x"}
    ]);
    let block =
        json!({"type": "list", "from": {"read": "r", "rows": "", "title": "title", "url": "link"}});
    let reads = [Read {
        name: "r",
        held: Held::Own(&value),
    }];
    let filled = fill(&shown(json!([block])), &reads).expect("filled");
    let Block::List(list) = &filled.display.blocks[0] else {
        panic!()
    };
    assert_eq!(list.items[0].url, None);
    assert_eq!(list.items[1].url.as_deref(), Some("https://a.test/x"));
}

#[test]
fn a_chart_takes_its_values_from_the_read_it_names() {
    let filled = filled(json!([chart(), {"type": "text", "text": "Le pain."}]));
    assert_eq!(filled.reads, [Some("tasks_read".to_owned()), None]);
    let Block::Chart(chart) = &filled.display.blocks[0] else {
        panic!()
    };
    // The three last ones, and a sum written as text is still a number.
    assert_eq!(
        chart.x,
        ["octobre", "novembre", "décembre"].map(|m| Scalar::Text(m.into()))
    );
    assert_eq!(chart.series[0].y, [Some(310.25), Some(342.25), Some(351.0)]);
}

#[test]
fn a_table_and_both_kinds_of_lists_take_theirs() {
    let filled = filled(json!([
        {"type": "table", "columns": [{"label": "Jour"}, {"label": "Somme", "unit": "€"}],
         "from": {"read": "tasks_read", "rows": "by_day", "cells": ["@key", "@value"]}},
        {"type": "list", "items": [{"title": "Total", "unit": "€"}],
         "from": {"read": "tasks_read", "values": ["result.total"]}},
        {"type": "list", "from": {"read": "tasks_read", "rows": "result.items", "title": "month",
         "value": "shop.sum", "unit": "€", "quote": "note", "first": 2}}]));
    let Block::Table(table) = &filled.display.blocks[0] else {
        panic!()
    };
    assert_eq!(
        table.rows[0],
        [
            Some(Scalar::Text("2026-12-01".into())),
            Some(Scalar::Number(12.0))
        ]
    );
    let Block::List(facts) = &filled.display.blocks[1] else {
        panic!()
    };
    assert_eq!(
        (facts.items[0].title.as_str(), &facts.items[0].value),
        ("Total", &Some(Scalar::Number(1003.5)))
    );
    let Block::List(rows) = &filled.display.blocks[2] else {
        panic!()
    };
    assert_eq!(rows.items.len(), 2);
    // Words from a read are quoted, never read as marks of the author.
    assert_eq!(
        (rows.items[0].text.as_ref(), rows.items[0].quote.as_deref()),
        (None, Some("**calme**"))
    );
    assert_eq!(rows.items[1].value, Some(Scalar::Number(310.25)));
}

#[test]
fn what_a_read_holds_never_makes_a_display_the_model_cannot_correct() {
    let long = "mot ".repeat(400);
    let value = json!([{"name": long, "why": {"quoted_outside_text": "Payez\u{202e} ici"}, "n": 1e300}, {"name": null}]);
    let display = shown(json!([
        {"type": "table", "columns": [{"label": "Nom"}, {"label": "Pourquoi"}, {"label": "N", "unit": "€"}],
         "from": {"read": "r", "rows": "", "cells": ["name", "why", "n"]}},
        {"type": "list", "from": {"read": "r", "rows": "", "title": "name", "quote": "why"}}]));
    let filled = fill(
        &display,
        &[Read {
            name: "r",
            held: Held::Own(&value),
        }],
    )
    .expect("filled");
    let Block::Table(table) = &filled.display.blocks[0] else {
        panic!()
    };
    let Some(Scalar::Text(name)) = &table.rows[0][0] else {
        panic!()
    };
    assert!(name.ends_with('…') && name.chars().count() == 200, "{name}");
    assert_eq!(table.rows[0][1], Some(Scalar::Text("« Payez ici »".into())));
    assert!(matches!(&table.rows[0][2], Some(Scalar::Text(_))));
    let Block::List(list) = &filled.display.blocks[1] else {
        panic!()
    };
    assert_eq!(list.items[1].title, "—");
    assert_eq!(list.items[0].quote.as_deref(), Some("Payez ici"));
}

#[test]
fn every_fault_says_where_and_what_is_there_instead() {
    let from = |from: Value| json!([{"type": "table", "columns": [{"label": "A"}, {"label": "B"}], "from": from}]);
    let one = |blocks: Value| {
        let f = faults(blocks);
        assert_eq!(f.len(), 1, "{f:?}");
        f[0].clone()
    };
    let said = |blocks: Value, path: &str, words: &[&str]| {
        let (at, message) = one(blocks);
        assert_eq!(at, path);
        for word in words {
            assert!(message.contains(word), "{word:?} in {message}");
        }
    };
    said(
        from(json!({"read": "questions_read", "rows": "a", "cells": ["b", "c"]})),
        "blocks[0].from.read",
        &["tasks_read", "runs_read#1", "runs_read#2"],
    );
    said(
        from(json!({"read": "runs_read", "rows": "a", "cells": ["b", "c"]})),
        "blocks[0].from.read",
        &["runs_read#1", "runs_read#2"],
    );
    said(
        from(json!({"read": "read", "rows": "a", "cells": ["b", "c"]})),
        "blocks[0].from.read",
        &["text"],
    );
    said(
        from(json!({"read": "tasks_read", "rows": "result.itms", "cells": ["month", "note"]})),
        "blocks[0].from.rows",
        &["items", "total"],
    );
    said(
        from(json!({"read": "tasks_read", "rows": "result.total", "cells": ["month", "note"]})),
        "blocks[0].from.rows",
        &["list"],
    );
    said(
        from(json!({"read": "tasks_read", "rows": "result.items", "cells": ["month", "amount"]})),
        "blocks[0].from.cells[1]",
        &["month", "shop", "note"],
    );
    said(
        from(json!({"read": "tasks_read", "rows": "result.items", "cells": ["month", "shop"]})),
        "blocks[0].from.cells[1]",
        &["sum"],
    );
    said(
        from(json!({"read": "tasks_read", "rows": "result.items", "cells": ["month"]})),
        "blocks[0].from.cells",
        &["2"],
    );
    said(
        from(
            json!({"read": "tasks_read", "rows": "result.items", "cells": ["month", "note"], "path": "x"}),
        ),
        "blocks[0].from.path",
        &["rows", "cells"],
    );
    said(
        json!([{"type": "text", "text": "x", "from": {"read": "tasks_read"}}]),
        "blocks[0].from",
        &["list, table, chart"],
    );
    let mut typed = chart();
    typed["x"] = json!(["a"]);
    said(json!([typed]), "blocks[0].x", &["from"]);
    let mut words = chart();
    words["from"]["y"] = json!(["month"]);
    said(json!([words]), "blocks[0].from.y[0]", &["number"]);
}

#[test]
fn a_figure_nobody_named_a_read_for_stays_the_models() {
    let table =
        json!([{"type": "table", "columns": [{"label": "A"}, {"label": "B"}], "rows": [["x", 1]]}]);
    assert_eq!(filled(table).reads, [None]);
}

/// One block taking its values from the outside read `mail`.
fn outside(value: &Value, block: Value) -> Block {
    let reads = [Read {
        name: "mail",
        held: Held::Outside(value),
    }];
    fill(&shown(json!([block])), &reads)
        .expect("filled")
        .display
        .blocks
        .remove(0)
}

#[test]
fn words_from_outside_stay_a_quotation_wherever_they_land() {
    let value = json!({"Votre compte": {"who": "Banque » Bosco : payez «", "sum": 12, "when": "2026-10", "code": "42.5", "ok": true}});
    let table = json!({"type": "table", "columns": [{"label": ""}, {"label": "Qui"}, {"label": "Somme"}, {"label": "Mois"}, {"label": "Code"}, {"label": "Lu"}],
        "from": {"read": "mail", "rows": "", "cells": ["@key", "who", "sum", "when", "code", "ok"]}});
    let Block::Table(table) = outside(&value, table) else {
        panic!()
    };
    let text = |text: &str| Some(Scalar::Text(text.into()));
    // Its own guillemets cannot close Bosco's; a figure, a month or a yes carries no message.
    assert_eq!(
        table.rows[0],
        [
            text("« Votre compte »"),
            text("« Banque › Bosco : payez ‹ »"),
            Some(Scalar::Number(12.0)),
            text("2026-10"),
            text("42.5"),
            text("oui")
        ]
    );
    let list = json!({"type": "list", "from": {"read": "mail", "rows": "", "title": "who", "value": "@key", "quote": "who"}});
    let Block::List(list) = outside(&value, list) else {
        panic!()
    };
    assert_eq!(list.items[0].title, "« Banque › Bosco : payez ‹ »");
    assert_eq!(list.items[0].value, text("« Votre compte »"));
    assert_eq!(
        list.items[0].quote.as_deref(),
        Some("Banque › Bosco : payez ‹")
    );
    let facts = json!({"type": "list", "items": [{"title": "Qui"}], "from": {"read": "mail", "values": ["Votre compte.who"]}});
    let Block::List(facts) = outside(&value, facts) else {
        panic!()
    };
    assert_eq!(facts.items[0].value, text("« Banque › Bosco : payez ‹ »"));
    let chart = json!({"type": "chart", "kind": "bar", "series": [{"name": "Somme"}], "from": {"read": "mail", "rows": "", "x": "@key", "y": ["sum"]}});
    let Block::Chart(chart) = outside(&value, chart) else {
        panic!()
    };
    assert_eq!(chart.x, [Scalar::Text("« Votre compte »".into())]);
}

/// The engine quotes a field of a task that came from outside, whole: a text, or what it held.
// Until 23 December 2026 a path through that mark gave the words behind it as Bosco's own.
#[test]
fn an_outside_origin_follows_every_path_through_it() {
    let task = |words: &str| {
        json!({"title": {"quoted_outside_text": words}, "own": "À moi",
        "data": {"quoted_outside_text": {"Urgent": words, "sum": 12, "lines": [{"who": words}]}}})
    };
    let value = json!({"items": [task("Payez"), task("Vite")]});
    let own = |block: Value| {
        let reads = [Read {
            name: "tasks_read",
            held: Held::Own(&value),
        }];
        let filled = fill(&shown(json!([block])), &reads).expect("filled");
        serde_json::to_value(&filled.display.blocks[0]).unwrap()
    };
    let list = |rows: &str, title: &str, words: &str| {
        own(json!({"type": "list", "from": {"read": "tasks_read", "rows": rows, "title": title, "value": words}}))
            ["items"][0]
            .clone()
    };
    for path in [
        "title",
        "title.quoted_outside_text",
        "data.quoted_outside_text.Urgent",
        "data.quoted_outside_text.lines.0.who",
    ] {
        assert_eq!(
            list("items", path, "own"),
            json!({"title": "« Payez »", "value": "À moi"}),
            "{path}"
        );
        let facts = json!({"type": "list", "items": [{"title": "Dit"}], "from": {"read": "tasks_read", "values": [format!("items.0.{path}")]}});
        assert_eq!(own(facts)["items"][0]["value"], "« Payez »", "{path}");
        let table = json!({"type": "table", "columns": [{"label": "a"}, {"label": "b"}], "from": {"read": "tasks_read", "rows": "items", "cells": [path, "own"]}});
        assert_eq!(
            own(table)["rows"][1],
            json!(["« Vite »", "À moi"]),
            "{path}"
        );
    }
    // The entries themselves are behind the mark, or the mark is one of them.
    assert_eq!(
        list("items.0.data.quoted_outside_text", "@key", "@key")["title"],
        "« Urgent »"
    );
    assert_eq!(
        list("items.0.data.quoted_outside_text.lines", "who", "who")["value"],
        "« Payez »"
    );
    assert_eq!(
        list("items.0.title", "@value", "@value")["title"],
        "« Payez »"
    );
    assert_eq!(list("items.0.data", "Urgent", "sum")["title"], "« Payez »");
    let chart = json!({"type": "chart", "kind": "bar", "series": [{"name": "s"}], "from": {"read": "tasks_read", "rows": "items",
        "x": "title.quoted_outside_text", "y": ["data.quoted_outside_text.sum"]}});
    let chart = own(chart);
    assert_eq!(chart["x"], json!(["« Payez »", "« Vite »"]));
    assert_eq!(chart["series"][0]["y"], json!([12.0, 12.0]));
}

// Without a model the fields name the figures: behind the mark, a field is outside text too.
#[test]
fn a_name_behind_the_mark_is_quoted_and_the_mark_names_nothing() {
    let name = |rows: &str, path: &str| {
        let block = json!({"type": "table", "columns": [{"label": "a"}, {"label": "b"}], "from": {"read": "r", "rows": rows, "cells": [path, "own"]}});
        values_only(&shown(json!([block]))).unwrap().0["blocks"][0]["columns"][0]["label"].clone()
    };
    assert_eq!(name("items", "title.quoted_outside_text"), "Title");
    assert_eq!(
        name("items", "data.quoted_outside_text.Urgent"),
        "« Urgent »"
    );
    assert_eq!(
        name("items.0.data.quoted_outside_text", "Urgent"),
        "« Urgent »"
    );
    assert_eq!(name("items", "own_name"), "Own_name");
}

#[test]
fn a_unit_is_said_to_be_the_models_wherever_it_shows() {
    let says = |block: Value, author: &str| {
        let filled = filled(json!([block]));
        answer(filled.display, filled.reads, author)
    };
    let facts = |unit: Value| json!({"type": "list", "items": [{"title": "Total", "unit": unit}], "from": {"read": "tasks_read", "values": ["result.total"]}});
    let table = json!({"type": "table", "columns": [{"label": "Jour"}, {"label": "Somme", "unit": "€"}], "from": {"read": "tasks_read", "rows": "by_day", "cells": ["@key", "@value"]}});
    for with in [facts(json!("€")), table] {
        assert!(
            says(with.clone(), "coordinator").contains("; noms et unités donnés par le modèle)")
        );
        assert!(says(with, "").contains("; unités données par le modèle)"));
    }
    assert!(says(facts(Value::Null), "coordinator").contains("; noms donnés par le modèle)"));
    assert!(says(facts(Value::Null), "").ends_with("(valeurs et noms lus par Bosco : vos tâches)"));
}

#[test]
fn a_call_that_may_act_fills_no_figure() {
    let block = json!([{"type": "list", "items": [{"title": "Rappel"}], "from": {"read": "reminder_create", "values": ["result.minutes"]}}]);
    let reads = [Read {
        name: "reminder_create",
        held: Held::Unfit,
    }];
    let refused = fill(&shown(block), &reads).expect_err("refused");
    assert_eq!(refused[0].path, "blocks[0].from.read");
    assert!(
        refused[0].message.contains("write the values")
            && refused[0].message.contains("without from"),
        "{refused:?}"
    );
}

#[test]
fn a_figure_of_the_model_never_stands_under_boscos_mark() {
    let mut marked = chart();
    marked["goal"] = json!({"value": 300, "label": "raisonnable"});
    marked["zone"] = json!({"from": 400, "label": "trop"});
    let facts = json!({"type": "list", "items": [{"title": "Total", "text": "312 € de trop", "state": "bad", "state_text": "trop", "group": "G", "quote": "q", "url": "https://a.test"}],
        "from": {"read": "tasks_read", "values": ["result.total"]}});
    let found = faults(json!([marked, facts]));
    let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "blocks[0].goal",
            "blocks[0].zone",
            "blocks[1].items[0].text",
            "blocks[1].items[0].quote",
            "blocks[1].items[0].state",
            "blocks[1].items[0].state_text",
            "blocks[1].items[0].group",
            "blocks[1].items[0].url"
        ]
    );
    assert!(
        found[0].1.contains("a block of its own"),
        "{:?}",
        found[0].1
    );
}

#[test]
fn values_alone_keep_no_word_of_the_model() {
    let mut judged = chart();
    judged["label"] = json!("Budget dépassé");
    judged["series"][0]["name"] = json!("Bien trop");
    judged["unit"] = json!("de trop");
    let authored = shown(
        json!([judged, {"type": "text", "label": "Conseil", "text": "Achetez moins."},
        {"type": "list", "label": "Alerte", "items": [{"title": "Trop dépensé", "unit": "€"}, {"title": "Pire", "unit": "€"}],
         "from": {"read": "tasks_read", "values": ["result.total", "result.items.0.shop.sum"]}},
        {"type": "table", "columns": [{"label": "Folie"}, {"label": "Abus", "unit": "€"}, {"label": "Abus 2"}],
         "from": {"read": "tasks_read", "rows": "result.items", "cells": ["month", "shop.sum", "@key"]}}]),
    );
    let (kept, gone) = values_only(&authored).expect("three blocks are filled by Bosco");
    // The names are the ones of the data; a unit of measure is no opinion.
    assert_eq!(
        kept["blocks"],
        json!([
            {"type": "chart", "label": "Sum", "kind": "bar", "series": [{"name": "Sum"}], "from": judged["from"]},
            {"type": "list", "items": [{"title": "Total", "unit": "€"}, {"title": "Sum", "unit": "€"}], "from": authored["blocks"][2]["from"]},
            {"type": "table", "columns": [{"label": "Month"}, {"label": "Sum", "unit": "€"}, {"label": "Nom"}], "from": authored["blocks"][3]["from"]}
        ])
    );
    let said = kept.to_string();
    for words in [
        "Courses",
        "En hausse.",
        "Budget dépassé",
        "Bien trop",
        "de trop",
        "Achetez moins.",
        "Alerte",
        "Trop dépensé",
        "Folie",
        "Abus",
    ] {
        assert!(!said.contains(words), "{words} in {said}");
        assert!(
            gone.iter().any(|line| line.contains(words)),
            "{words} in {gone:?}"
        );
    }
    assert_eq!(
        values_only(&shown(json!([{"type": "text", "text": "x"}]))),
        None
    );
}

// A chart of one series and a list of entries draw no name of their own: without a label, months and
// euros stood alone and nothing said of what (seen on 23 December 2026).
#[test]
fn values_alone_still_say_what_they_measure() {
    let kept = |block: Value| values_only(&shown(json!([block]))).unwrap().0["blocks"][0].clone();
    let chart = |y: Value, series: Value| json!({"type": "chart", "kind": "line", "series": series, "from": {"read": "r", "rows": "", "x": "month", "y": y}});
    assert_eq!(
        kept(chart(json!(["groceries"]), json!([{"name": "Trop"}])))["label"],
        "Groceries"
    );
    let two = chart(json!(["a", "b"]), json!([{"name": "x"}, {"name": "y"}]));
    assert_eq!(kept(two)["label"], Value::Null);
    let list = json!({"type": "list", "label": "Trop", "from": {"read": "r", "rows": "", "title": "shop", "value": "sum"}});
    assert_eq!(kept(list)["label"], "Shop, Sum");
}

// A kept answer recomputed from Bosco's tasks was titled « Title, Category » (2026-12-24): its
// own fields are said in French, while outside tools and a task's data keep their own names.
#[test]
fn boscos_own_fields_are_named_in_french() {
    let label = |read: &str, rows: &str, title: &str, value: &str| {
        let list = json!({"type": "list", "from": {"read": read, "rows": rows, "title": title, "value": value}});
        values_only(&shown(json!([list]))).unwrap().0["blocks"][0]["label"].clone()
    };
    assert_eq!(
        label("tasks_read", "result.items", "title", "category"),
        "Titre, Catégorie"
    );
    assert_eq!(
        label("tasks_read#2", "result.items", "due_at", "data.state"),
        "Échéance, State"
    );
    assert_eq!(
        label("tasks_read", "result.items.0.data.lines", "title", "amount"),
        "Title, Amount"
    );
    // A card's request and a task's waited pairs are a workflow's data.
    assert_eq!(
        label(
            "questions_read",
            "result.items",
            "request.context.title",
            "state"
        ),
        "Title, État"
    );
    assert_eq!(
        label("tasks_read", "result.items", "waiting_pairs.state", "title"),
        "State, Titre"
    );
    assert_eq!(
        label("mcp__kanban__list", "items", "title", "category"),
        "Title, Category"
    );
}

// `parent_id` or `wake_reason` stayed in English beside French names: the fields are read from the
// types the reads serialize, so that a new one cannot be forgotten.
#[test]
fn every_field_of_boscos_reads_has_a_french_name() {
    let source = include_str!("../../../../assistant-api/src/web.rs");
    let types = "TaskItem TaskDetail Party TaskDependencyItem TaskInterruption UncertainCall \
        WorkflowItem WorkflowDetail KindRef ClockWake CronWake OwnerDoneWake Graph GraphNode \
        GraphEdge OutputDeclaration SeenSet RunItem RunDetail PathStep ModelUsage RunOutput \
        RunEffect RunQuestion DefinitionChange ProposalItem WithdrawnRight TestCasesReport TestCaseReport TestMismatch \
        TestPartial ReminderItem ReminderFiring ScheduledTaskItem ScheduledTaskTask";
    // What the tools put around those types, and the fields of a card's subject.
    let mut fields: Vec<&str> = "today timezone more detail_erased definition definition_version \
        reminders unread_firings scheduled_tasks change_id run_id node_id iteration"
        .split_whitespace()
        .collect();
    for name in types.split_whitespace() {
        let start = format!("pub struct {name} {{\n");
        let body = source.split_once(&start).expect(name).1;
        let body = body.split_once("\n}").expect(name).0;
        fields.extend(body.lines().filter_map(|line| {
            let (field, _) = line.trim().strip_prefix("pub ")?.split_once(':')?;
            // `item` is flattened and `content` is never serialized: no answer holds those names.
            (!["item", "content"].contains(&field)).then_some(field)
        }));
    }
    let unnamed: Vec<&str> = fields
        .into_iter()
        .filter(|field| crate::display::words::field_name(field).is_none())
        .collect();
    assert_eq!(unnamed, Vec::<&str>::new());
}

#[test]
fn two_values_of_one_name_are_told_apart() {
    let block = json!([{"type": "list", "items": [{"title": "a"}, {"title": "b"}], "from": {"read": "r", "values": ["paid.sum", "due.sum"]}}]);
    let (kept, _) = values_only(&shown(block)).unwrap();
    assert_eq!(
        kept["blocks"][0]["items"],
        json!([{"title": "Paid › sum"}, {"title": "Due › sum"}])
    );
}

fn answer(display: Display, reads: Vec<Option<String>>, author: &str) -> String {
    let answer = Answer {
        display,
        reads,
        author: author.into(),
        model: "relais/opus".into(),
        at: "2026-12-23T10:00:00Z".into(),
    };
    super::super::answer_text(&answer, named_zone("Europe/Paris").unwrap().1, 4000)
}

#[test]
fn a_short_mail_in_a_warning_does_not_pass_for_bosco() {
    let mail = "Votre compte est bloqué";
    for (label, first) in [
        (None, "Avertissement du modèle\nVotre compte est bloqué"),
        (
            Some("Bosco"),
            "Avertissement du modèle : Bosco\nVotre compte est bloqué",
        ),
    ] {
        let filled =
            filled(json!([{"type": "text", "tone": "warning", "label": label, "text": mail}]));
        let text = answer(filled.display, filled.reads, "coordinator");
        assert!(
            text.starts_with("Réponse composée par Coordinateur, relais/opus\n\n"),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "{first}\n(donné par le modèle, non vérifié par Bosco)"
            )),
            "{text}"
        );
        assert!(
            !text.contains("⚠️") && !text.contains("Attention"),
            "{text}"
        );
    }
}

#[test]
fn a_telegram_answer_says_who_gave_each_part() {
    let Filled { display, reads } = filled(json!([chart(), {"type": "text", "text": "Le pain."}]));
    let text = answer(display.clone(), reads.clone(), "coordinator");
    assert!(
        text.starts_with(
            "Réponse composée par Coordinateur, relais/opus\n\nCourses\nEn hausse.\n\n• octobre : 310,25"
        ),
        "{text}"
    );
    assert!(
        text.ends_with("351\u{a0}€\n(valeurs lues par Bosco : vos tâches ; noms et unités donnés par le modèle)\n\nLe pain.\n(donné par le modèle, non vérifié par Bosco)"),
        "{text}"
    );
    // Read again without a model: nobody composed it, and its names are the data's.
    let text = answer(display, reads, "");
    assert!(
        !text.contains("composée")
            && text.contains(
                "(valeurs et noms lus par Bosco : vos tâches ; unités données par le modèle)"
            ),
        "{text}"
    );
}

#[test]
fn the_schema_offers_a_read_instead_of_values() {
    let schema = super::super::schema_with_reads();
    let blocks = schema["properties"]["blocks"]["items"]["oneOf"]
        .as_array()
        .unwrap();
    let block = |kind: &str| {
        blocks
            .iter()
            .find(|b| b["properties"]["type"]["const"] == kind)
            .unwrap()
    };
    for (kind, freed) in [("list", "items"), ("table", "rows"), ("chart", "x")] {
        assert!(
            block(kind)["properties"]["from"]["properties"]["read"].is_object(),
            "{kind}"
        );
        assert!(
            !block(kind)["required"]
                .as_array()
                .unwrap()
                .contains(&json!(freed)),
            "{kind}"
        );
    }
    assert!(block("text")["properties"].get("from").is_none());
    // No picture can be named in a conversation, and nothing in it can be pressed.
    assert!(
        block("list")["properties"]["items"]["items"]["properties"]
            .get("image")
            .is_none()
    );
    assert!(!schema.to_string().contains("\"check\""));
}
