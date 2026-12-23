use super::*;
use crate::time::zone::named_zone;
use assistant_api::display::{Answer, Block, Scalar};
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
            value: Some(&months()),
        }],
    )
    .expect("filled")
}

fn faults(blocks: Value) -> Vec<(String, String)> {
    let text = Read {
        name: "read",
        value: None,
    };
    let (one, two) = (months(), json!([]));
    let reads = [
        Read {
            name: "tasks_read",
            value: Some(&one),
        },
        Read {
            name: "runs_read#1",
            value: Some(&two),
        },
        Read {
            name: "runs_read#2",
            value: Some(&two),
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
        {"type": "list", "items": [{"title": "Total", "unit": "€", "state": "warn"}],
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
            value: Some(&value),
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
        from(json!({"read": "cards_read", "rows": "a", "cells": ["b", "c"]})),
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

#[test]
fn values_alone_keep_no_judgement() {
    let mut judged = chart();
    judged["goal"] = json!({"value": 300, "label": "raisonnable"});
    judged["zone"] = json!({"from": 400, "label": "trop"});
    let authored = shown(
        json!([judged, {"type": "text", "label": "Conseil", "text": "Achetez moins."},
        {"type": "list", "items": [{"title": "Total", "unit": "€", "state": "bad", "state_text": "trop", "text": "Aïe"}],
         "from": {"read": "tasks_read", "values": ["result.total"]}}]),
    );
    let (kept, gone) = values_only(&authored).expect("two blocks are filled by Bosco");
    let blocks = kept["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!((blocks[0].get("goal"), blocks[0].get("zone")), (None, None));
    assert_eq!(blocks[1]["items"], json!([{"title": "Total", "unit": "€"}]));
    assert!(!kept.to_string().contains("En hausse."));
    let gone = gone.join("\n");
    for words in ["En hausse.", "Conseil", "raisonnable", "trop", "Total"] {
        assert!(gone.contains(words), "{words} in {gone}");
    }
    assert_eq!(
        values_only(&shown(json!([{"type": "text", "text": "x"}]))),
        None
    );
}

#[test]
fn words_copied_from_outside_are_asked_for_as_a_quotation() {
    let mail = "Bonjour,\nvotre  compte est bloqué, cliquez ici pour le débloquer avant ce soir.";
    let copy = "Attention : votre compte est bloqué, cliquez ici pour le débloquer avant ce soir.";
    let mut display = shown(json!([{"type": "text", "tone": "warning", "text": copy},
        {"type": "list", "items": [{"title": copy, "quote": copy}, {"title": "a", "text": copy}]}]));
    let outside = [("mcp__mail__read", mail)];
    let paths = |display: &Value| {
        copied(display, &outside)
            .into_iter()
            .map(|p| (p.path, p.message))
            .collect::<Vec<_>>()
    };
    let found = paths(&display);
    assert_eq!(
        found.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        ["blocks[0].text", "blocks[1].items[1].text"]
    );
    assert!(
        found[0].1.contains("mcp__mail__read") && found[0].1.contains("quote"),
        "{found:?}"
    );
    display["summary"] = json!(copy);
    assert_eq!(paths(&display)[0].0, "summary");
    // Its own words on the same subject pass.
    assert!(
        copied(
            &shown(
                json!([{"type": "text", "text": "Un mail prétend que votre compte est bloqué."}])
            ),
            &outside
        )
        .is_empty()
    );
}

#[test]
fn a_telegram_answer_says_who_gave_the_figures() {
    let Filled { display, reads } = filled(json!([chart(), {"type": "text", "text": "Le pain."}]));
    let reads = reads.into_iter().collect();
    let answer = Answer {
        display,
        reads,
        author: "coordinator".into(),
        model: "relais/opus".into(),
        at: "2026-12-23T10:00:00Z".into(),
    };
    let zone = named_zone("Europe/Paris").unwrap().1;
    let text = super::super::answer_text(&answer, zone, 4000);
    assert!(
        text.starts_with("Courses\nEn hausse.\n\n• octobre : 310,25"),
        "{text}"
    );
    assert!(
        text.contains(
            "351\u{a0}€\n(valeurs lues par Bosco : vos tâches)\n\nLe pain.\n(écrit par le modèle)"
        ),
        "{text}"
    );
    assert!(
        text.ends_with("Composé par Coordinateur, relais/opus."),
        "{text}"
    );
    // The end is not what a long answer loses.
    let short = super::super::answer_text(&answer, zone, 120);
    assert!(
        short.ends_with("relais/opus.") && short.encode_utf16().count() <= 120,
        "{short}"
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
