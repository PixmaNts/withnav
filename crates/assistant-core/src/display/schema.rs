//! The format as a JSON schema, for a model to follow. What a schema cannot say (rows as long as
//! the columns, what a drawing may hold) is in its descriptions, and [`super::read`] checks it.

use super::drawing::{COLOUR_NAMES, SMALLEST_TEXT};
use super::limits as max;
use super::read::{KINDS, MEDIA, STATES, TONES};
use serde_json::{Value, json};

fn words<T>(words: &[(&str, T)]) -> Value {
    json!({"enum": words.iter().map(|(name, _)| *name).collect::<Vec<_>>()})
}

fn text(most: usize) -> Value {
    json!({"type": "string", "minLength": 1, "maxLength": most})
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": properties, "required": required})
}

fn list(items: Value, least: usize, most: usize) -> Value {
    json!({"type": "array", "items": items, "minItems": least, "maxItems": most})
}

/// `schema` with what the author should know about it.
fn about(mut schema: Value, says: impl Into<String>) -> Value {
    schema["description"] = json!(says.into());
    schema
}

fn block(kind: &str, says: &str, mut properties: Value, required: &[&str]) -> Value {
    properties["type"] = json!({"const": kind});
    properties["label"] = about(text(max::LABEL), "A small title above the block.");
    let required: Vec<&str> = std::iter::once("type")
        .chain(required.iter().copied())
        .collect();
    about(object(properties, &required), says)
}

pub fn schema() -> Value {
    let number = json!({"type": "number", "minimum": -max::NUMBER, "maximum": max::NUMBER});
    let maybe =
        json!({"type": ["number", "null"], "minimum": -max::NUMBER, "maximum": max::NUMBER});
    let scalar = |most: usize| json!({"anyOf": [number, text(most)]});
    let unit = || {
        about(
            text(max::UNIT),
            "€, kg, %, h (hours, written « 7 h 11 »)…; Bosco writes numbers the French way.",
        )
    };
    let state = || about(words(&STATES), "The only colours there are.");
    let item = object(
        json!({
            "title": text(max::ITEM_TITLE),
            "text": text(max::ITEM_TEXT),
            "quote": about(text(max::ITEM_TEXT), "Words that come from outside; drawn as a quotation."),
            "value": about(scalar(max::VALUE), "Stands at the right."),
            "unit": about(unit(), "Only with a number."),
            "state": state(),
            "state_text": about(text(max::VALUE), "The state in your words, such as « trop longue »."),
            "image": about(json!({"type": "string", "pattern": format!("^{MEDIA}[A-Za-z0-9_.-]+$"), "maxLength": max::VALUE}), "A picture named in the data you read, never an address."),
            "url": about(json!({"type": "string", "pattern": "^https?://", "maxLength": max::URL}), "The page this item is about: a link that shows its site, such as « lemonde.fr ». Copy it whole from what you read."),
            "group": about(text(max::LABEL), "The title this item stands under; items of one group follow each other."),
        }),
        &["title"],
    );
    let cell = json!({"anyOf": [maybe, text(max::CELL)]});
    let blocks = json!([
        block(
            "text",
            "A paragraph; **bold**, `code` and lines starting with \"- \" are drawn. No link.",
            json!({
                "text": text(max::TEXT),
                "tone": about(words(&TONES), "For what must not be missed."),
            }),
            &["text"]
        ),
        block(
            "list",
            "Things, one per line: facts, steps, what is to be done. The best block most of the time.",
            json!({
                "numbered": {"type": "boolean", "description": "For steps in order."},
                "items": list(item, 0, max::ITEMS),
            }),
            &["items"]
        ),
        block(
            "table",
            "The same values for several things. On a phone each row becomes a small record named by its first cell.",
            json!({
                "columns": list(object(json!({"label": about(json!({"type": "string", "maxLength": max::VALUE}), "Empty for the first column only."), "unit": unit()}), &["label"]), 2, max::COLUMNS),
                "rows": list(about(list(cell, 2, max::COLUMNS), "One cell per column, null when the value is missing."), 0, max::ROWS),
            }),
            &["columns", "rows"]
        ),
        block(
            "chart",
            "Quantities of one kind compared (bar) or followed in time (line).",
            json!({
                "kind": words(&KINDS),
                "unit": unit(),
                "x": about(list(scalar(max::VALUE), 1, max::POINTS), format!("At most {} for bars; at least 2 for a line.", max::BARS)),
                "series": list(object(json!({"name": text(max::VALUE), "y": about(json!({"type": "array", "items": maybe}), "As many values as x; null leaves a gap.")}), &["name", "y"]), 1, max::SERIES),
                "goal": about(object(json!({"value": number, "label": text(max::VALUE)}), &["value", "label"]), "The value to reach, drawn across."),
                "zone": about(object(json!({"from": number, "to": number, "label": text(max::VALUE), "state": state()}), &["label"]), "A range of values that means something, with from, to or both."),
            }),
            &["kind", "x", "series"]
        ),
        block(
            "drawing",
            "What the other blocks cannot say: a plan, a timeline, a tree. Shown as an image.",
            json!({
                "svg": {"type": "string", "maxLength": max::SVG_BYTES, "description": format!(
                    "One <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 360 …\">. Shapes and text only: no script, style, class, link or picture. Colours are none or var(--…) with {}; give every text a fill. Text of {SMALLEST_TEXT} units or more, inside the viewBox, cut into lines by you. Numbers without a unit; a pattern needs patternUnits=\"userSpaceOnUse\" and its size.",
                    COLOUR_NAMES.join(", "))},
                "alt": about(text(max::ALT), "What the drawing shows, for who does not see it, and on Telegram."),
            }),
            &["svg", "alt"]
        ),
    ]);
    object(
        json!({
            "title": text(max::TITLE),
            "summary": about(text(max::SUMMARY), "One or two sentences that suffice alone."),
            "blocks": list(json!({"oneOf": blocks}), 1, max::BLOCKS),
        }),
        &["title", "summary", "blocks"],
    )
}

/// The same for an answer in a conversation: a block may take its values from a read ([`super::fill`]),
/// and no picture can be named, since none comes with what is read there.
pub fn schema_with_reads() -> Value {
    let mut schema = schema();
    let path = |says: &str| json!({"type": "string", "description": says});
    let paths =
        |says: &str| json!({"type": "array", "items": {"type": "string"}, "description": says});
    let rows = json!({
        "read": path("The read, by its tool: tasks_read; tasks_read#2 for its second call."),
        "rows": path("Path of the list or object that holds the entries: result.items; \"\" for the whole answer."),
        "first": {"type": "integer", "minimum": 1, "description": "Only the first ones."},
        "last": {"type": "integer", "minimum": 1, "description": "Only the last ones."},
    });
    let of = |more: Value| {
        let mut properties = rows.clone();
        if let (Some(all), Value::Object(more)) = (properties.as_object_mut(), more) {
            all.extend(more);
        }
        properties
    };
    let blocks = schema["properties"]["blocks"]["items"]["oneOf"].as_array_mut();
    for block in blocks.into_iter().flatten() {
        let (freed, from) = match block["properties"]["type"]["const"].as_str() {
            Some("list") => {
                if let Some(item) =
                    block["properties"]["items"]["items"]["properties"].as_object_mut()
                {
                    item.remove("image");
                }
                (
                    "items",
                    object(
                        of(json!({
                            "title": path("Path in each entry of what names it; @key is its name in an object."),
                            "value": path("Path of its value."),
                            "unit": path("The unit itself, not a path."),
                            "quote": path("Path of its words."),
                            "url": path("Path of its address."),
                            "values": paths("Instead of rows: write the items with a title and a unit, and give here the path of each one's value in the whole answer."),
                        })),
                        &["read"],
                    ),
                )
            }
            Some("table") => (
                "rows",
                object(
                    of(json!({"cells": paths("Path in each entry of each column's cell.")})),
                    &["read", "rows", "cells"],
                ),
            ),
            Some("chart") => (
                "x",
                object(
                    of(json!({
                        "x": path("Path in each entry of the point, such as its month; @key for its name in an object."),
                        "y": paths("Path in each entry of each series' number; @value for the entry itself."),
                    })),
                    &["read", "rows", "x", "y"],
                ),
            ),
            _ => continue,
        };
        block["properties"]["from"] = about(
            from,
            format!(
                "Bosco takes the values itself from an answer you read for this request: then leave {freed}{} out, and write nothing else in this block than names and units. Always prefer it to copying figures.",
                if freed == "x" { " and each y" } else { "" }
            ),
        );
        if let Some(required) = block["required"].as_array_mut() {
            required.retain(|name| name != freed);
        }
        if freed == "x" {
            block["properties"]["series"]["items"]["required"] = json!(["name"]);
        }
    }
    schema
}
