use crate::api::display::Display;
use crate::display::*;

use crate::api::display::{Block, Scalar};
use crate::time::zone::named_zone;
use serde_json::{Value, json};

fn paris() -> &'static dyn crate::time::zone::Zone {
    named_zone("Europe/Paris").unwrap().1
}

/// The five blocks with every field, as an author writes them.
fn whole() -> Value {
    json!({
        "title": "Dépenses de décembre",
        "summary": "2 800 € au 22 décembre.",
        "blocks": [
            {"type": "text", "label": "À faire", "tone": "warning", "text": "**Demander** le remboursement."},
            {"type": "list", "label": "Inhabituel", "numbered": true, "items": [
                {"title": "Garage", "text": "11 déc.", "quote": "Révision", "value": 460, "unit": "€",
                 "state": "bad", "state_text": "trop cher", "image": "media:garage", "group": "Voiture",
                 "url": "https://garage.example/devis?id=1"},
                {"title": "Vidéo", "value": "deux fois"}]},
            {"type": "table", "columns": [{"label": ""}, {"label": "Poids", "unit": "kg"}],
             "rows": [["Cadence", 8.9], ["Plume", null]]},
            {"type": "chart", "kind": "line", "unit": "€", "x": [1, "5"],
             "series": [{"name": "Décembre", "y": [890, null]}],
             "goal": {"value": 1000, "label": "budget"},
             "zone": {"to": 100, "label": "calme", "state": "ok"}},
            {"type": "drawing", "alt": "Un carré.",
             "svg": "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 360 40'><rect width='40' height='40' fill='var(--chart-1)'/></svg>"}
        ]
    })
}

fn refused(value: &Value) -> Vec<(String, String)> {
    read(value)
        .expect_err("refused")
        .into_iter()
        .map(|problem| (problem.path, problem.message))
        .collect()
}

/// `whole` with the value at `pointer` replaced, or removed when `value` is absent.
fn with(pointer: &str, value: impl Into<Option<Value>>) -> Value {
    let mut display = whole();
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    let parent = display.pointer_mut(parent).unwrap();
    match (parent, value.into()) {
        (Value::Object(map), Some(value)) => drop(map.insert(key.into(), value)),
        (Value::Object(map), None) => drop(map.remove(key)),
        (Value::Array(items), Some(value)) => items[key.parse::<usize>().unwrap()] = value,
        (Value::Array(items), None) => drop(items.remove(key.parse().unwrap())),
        _ => panic!("{pointer}"),
    }
    display
}

#[test]
fn every_field_of_the_five_blocks_is_read_and_written_back() {
    let display = read(&whole()).unwrap();
    assert_eq!(display.blocks.len(), 5);
    let Block::List(list) = &display.blocks[1] else {
        panic!()
    };
    assert_eq!(list.items[0].value, Some(Scalar::Number(460.0)));
    assert_eq!(list.items[0].group.as_deref(), Some("Voiture"));
    // What the API sends is read again as the same display.
    let sent = serde_json::to_value(&display).unwrap();
    assert_eq!(read(&sent).unwrap(), display);
}

#[test]
fn an_error_says_where_and_what_to_write() {
    for (display, path, says) in [
        (with("/title", None), "title", "required"),
        (with("/title", json!("")), "title", "empty"),
        (
            with("/title", json!("x".repeat(121))),
            "title",
            "at most 120",
        ),
        (with("/colour", json!("red")), "colour", "unknown field"),
        (
            with("/blocks/0/type", json!("button")),
            "blocks[0].type",
            "text, list, table, chart, drawing",
        ),
        (
            with("/blocks/0/html", json!("<b>")),
            "blocks[0].html",
            "unknown field",
        ),
        (
            with("/blocks/0/tone", json!("loud")),
            "blocks[0].tone",
            "warning",
        ),
        // A tick that is remembered and a button that acts are not part of the format yet.
        (
            with("/blocks/1/items/0/check", json!(true)),
            "blocks[1].items[0].check",
            "unknown field",
        ),
        (
            with("/blocks/1/items/0/do", json!([])),
            "blocks[1].items[0].do",
            "unknown field",
        ),
        (
            with("/blocks/1/items/0/state", json!("#ff0000")),
            "blocks[1].items[0].state",
            "ok, warn, bad, info, off",
        ),
        (
            with("/blocks/1/items/0/state", None),
            "blocks[1].items[0].state_text",
            "state",
        ),
        (
            with("/blocks/1/items/0/value", json!("460")),
            "blocks[1].items[0].unit",
            "number",
        ),
        (
            with("/blocks/1/items/0/value", json!(true)),
            "blocks[1].items[0].value",
            "number or text",
        ),
        (
            with("/blocks/1/items/0/image", json!("https://x.test/a.png")),
            "blocks[1].items[0].image",
            "media:",
        ),
        (
            with("/blocks/2/columns/1/label", json!("")),
            "blocks[2].columns[1].label",
            "empty",
        ),
        (
            with("/blocks/2/rows/1", json!(["Plume"])),
            "blocks[2].rows[1]",
            "2 cells",
        ),
        (
            with("/blocks/3/kind", json!("pie")),
            "blocks[3].kind",
            "bar, line",
        ),
        (
            with("/blocks/3/series/0/y", json!([1])),
            "blocks[3].series[0].y",
            "2 values",
        ),
        (
            with("/blocks/3/series/0/y/0", json!("890")),
            "blocks[3].series[0].y[0]",
            "number",
        ),
        (
            with("/blocks/3/series/0/y/0", json!(1e18)),
            "blocks[3].series[0].y[0]",
            "between",
        ),
        (
            with("/blocks/3/zone", json!({"label": "x"})),
            "blocks[3].zone",
            "from",
        ),
        (
            with("/blocks/3/zone", json!({"from": 5, "to": 1, "label": "x"})),
            "blocks[3].zone",
            "from",
        ),
        (with("/blocks/4/alt", None), "blocks[4].alt", "required"),
    ] {
        let problems = refused(&display);
        assert!(
            problems
                .iter()
                .any(|(at, why)| at == path && why.contains(says)),
            "{path} / {says}: {problems:?}"
        );
    }
    assert_eq!(refused(&json!([]))[0].0, "");
}

#[test]
fn sizes_are_bounded_and_every_problem_is_told_at_once() {
    let item = json!({"title": "x"});
    let series = json!({"name": "s", "y": [1, 2]});
    for (display, path) in [
        (with("/blocks", json!([])), "blocks"),
        (
            with(
                "/blocks",
                json!(vec![json!({"type": "text", "text": "x"}); 13]),
            ),
            "blocks",
        ),
        (
            with("/blocks/0/text", json!("x".repeat(4001))),
            "blocks[0].text",
        ),
        (
            with("/blocks/1/items", json!(vec![item; 101])),
            "blocks[1].items",
        ),
        (
            with("/blocks/2/columns", json!(vec![json!({"label": "c"}); 9])),
            "blocks[2].columns",
        ),
        (
            with("/blocks/2/rows", json!(vec![json!(["a", 1]); 101])),
            "blocks[2].rows",
        ),
        (
            with("/blocks/3/series", json!(vec![series; 5])),
            "blocks[3].series",
        ),
        (
            with("/blocks/3/x", json!((0..367).collect::<Vec<_>>())),
            "blocks[3].x",
        ),
        (
            with("/blocks/0/text", json!("a\u{202e}b")),
            "blocks[0].text",
        ),
        (with("/title", json!("a\nb")), "title"),
    ] {
        let problems = refused(&display);
        assert!(
            problems.iter().any(|(at, _)| at == path),
            "{path}: {problems:?}"
        );
    }
    let mut two = with("/title", None);
    two["blocks"][0]["text"] = json!(3);
    assert_eq!(refused(&two).len(), 2);
    // A unit says nothing without its number, whether the value is absent or written as null.
    for value in [None, Some(json!(null))] {
        let problems = refused(&with("/blocks/1/items/0/value", value));
        assert_eq!(problems[0].0, "blocks[1].items[0].unit");
    }
    // An empty list is an answer (nothing to pay today), not a mistake.
    assert!(read(&with("/blocks/1/items", json!([]))).is_ok());
}

#[test]
fn an_address_is_a_whole_web_address_and_nothing_else() {
    let at = "/blocks/1/items/0/url";
    for good in [
        "http://a.test",
        "https://www.lemonde.fr/pixels/article?x=1&y=é#z",
        "https://192.168.1.4:8443/x",
    ] {
        assert!(read(&with(at, json!(good))).is_ok(), "{good}");
    }
    let long = format!("https://a.test/{}", "x".repeat(limits::URL));
    for (bad, says) in [
        (json!("javascript:alert(1)"), "http"),
        (json!("data:text/html,x"), "http"),
        (json!("mailto:a@b.test"), "http"),
        (json!("file:///etc/passwd"), "http"),
        (json!("//a.test/x"), "http"),
        (json!("a.test"), "http"),
        (json!("https:a.test"), "http"),
        (json!("https://"), "http"),
        (json!("https://a.test/x y"), "http"),
        // What stands before the @ reads as the site and is not.
        (json!("https://banque.fr@pirate.test/"), "name or password"),
        (json!("https://a.test/\u{202e}gpj"), "control"),
        (json!("https://a.test\n"), "control"),
        (json!(long), "at most 2000"),
        (json!(""), "empty"),
        (json!(3), "text"),
    ] {
        let problems = refused(&with(at, bad.clone()));
        assert_eq!(problems[0].0, "blocks[1].items[0].url", "{bad}");
        assert!(problems[0].1.contains(says), "{bad}: {problems:?}");
    }
}

#[test]
fn items_of_one_group_stand_together() {
    let items = json!([
        {"title": "lait", "group": "Frais"}, {"title": "pain", "group": "Boulangerie"},
        {"title": "beurre", "group": "Frais"}]);
    let problems = refused(&with("/blocks/1/items", items));
    assert_eq!(problems[0].0, "blocks[1].items[2].group");
    assert!(problems[0].1.contains("together"), "{problems:?}");
}

#[test]
fn the_schema_names_exactly_the_fields_that_are_read() {
    // The first example of each object, stripped of one field at a time, says which the reader
    // requires; the schema must say the same, or an author following it is refused.
    let schema = schema();
    assert_eq!(schema["required"], json!(["title", "summary", "blocks"]));
    let item = &schema["properties"]["blocks"]["items"]["oneOf"][1]["properties"]["items"]["items"];
    let known: Vec<_> = item["properties"].as_object().unwrap().keys().collect();
    let example_item = &whole()["blocks"][1]["items"][0];
    let written: Vec<_> = example_item.as_object().unwrap().keys().collect();
    assert_eq!(known, written);
    let blocks = schema["properties"]["blocks"]["items"]["oneOf"]
        .as_array()
        .unwrap();
    assert_eq!(blocks.len(), 5);
    let example = whole();
    for (block, drawn) in blocks.iter().zip(example["blocks"].as_array().unwrap()) {
        assert_eq!(block["properties"]["type"]["const"], drawn["type"]);
        assert_eq!(block["additionalProperties"], json!(false));
        let properties = block["properties"].as_object().unwrap();
        for field in drawn.as_object().unwrap().keys() {
            assert!(properties.contains_key(field), "{field}");
        }
        for field in properties.keys() {
            let mut display = json!({"title": "t", "summary": "s", "blocks": [drawn]});
            let block_value = display["blocks"][0].as_object_mut().unwrap();
            block_value.remove(field);
            let required = block["required"]
                .as_array()
                .unwrap()
                .contains(&json!(field));
            assert_eq!(
                read(&display).is_err(),
                required,
                "{} {field}",
                drawn["type"]
            );
        }
    }
}

// --- drawings ---

fn drawn(body: &str) -> Result<Display, Vec<crate::api::web::Diagnostic>> {
    let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 360 100'>{body}</svg>");
    read(&with("/blocks/4/svg", json!(svg)))
}

#[test]
fn a_drawing_keeps_shapes_text_patterns_and_arrows_in_the_theme() {
    for body in [
        "<g fill='var(--muted-foreground)' font-size='11' text-anchor='end'><text x='1' y='2'>a <tspan dx='2'>b</tspan></text></g>",
        "<defs><pattern id='p' width='6' height='6' patternUnits='userSpaceOnUse'><circle r='1' fill='currentColor'/></pattern></defs><rect width='9' height='9' fill='url(#p)'/>",
        "<defs><marker id='m' markerWidth='6' markerHeight='6' orient='auto'><path d='M0 0L6 3L0 6z' fill='var(--foreground)'/></marker></defs><path d='M0 0h9' stroke='var(--warn)' marker-end='url(#m)'/>",
        "<g transform='translate(4 5) rotate(-90)'><polyline points='0,0 1,1' fill='none' stroke='var(--chart-5)' stroke-dasharray='4 4'/></g>",
    ] {
        assert!(drawn(body).is_ok(), "{body}: {:?}", drawn(body).err());
    }
}

#[test]
fn a_drawing_holds_nothing_that_runs_or_reaches_outside() {
    for (body, says) in [
        ("<script>alert(1)</script>", "script"),
        (
            "<foreignObject><p xmlns='http://www.w3.org/1999/xhtml'/></foreignObject>",
            "foreignObject",
        ),
        ("<style>@import url(https://x.test/a.css);</style>", "style"),
        ("<image href='https://x.test/a.png'/>", "image"),
        ("<a href='https://x.test'><text>x</text></a>", "<a>"),
        ("<g id='a'/><use href='#a'/>", "use"),
        ("<rect onload='alert(1)'/>", "onload"),
        ("<rect style='fill:url(https://x.test)'/>", "style"),
        ("<rect class='x'/>", "class"),
        ("<rect fill='url(https://x.test/a#b)'/>", "fill"),
        ("<rect fill='&#117;rl(//x.test)'/>", "fill"),
        (
            "<g clip-path='url(\"https://x.test/a.svg#c\")'/>",
            "clip-path",
        ),
        ("<rect stroke-width='\\75rl(x)'/>", "stroke-width"),
        (
            "<rect xlink:href='#a' xmlns:xlink='http://www.w3.org/1999/xlink'/>",
            "href",
        ),
        (
            "<x:script xmlns:x='http://www.w3.org/2000/svg'>1</x:script>",
            "script",
        ),
        ("<x:rect xmlns:x='http://www.w3.org/1999/xhtml'/>", "rect"),
        ("<animate attributeName='x'/>", "animate"),
        (
            "<?xml-stylesheet href='https://x.test/a.css'?>",
            "instruction",
        ),
        // A colour of its own would be unreadable in one of the palettes or modes.
        ("<rect fill='#ff0000'/>", "var(--"),
        ("<rect fill='var(--wn-bg)'/>", "var(--"),
        ("<text font-family='Comic Sans MS'>x</text>", "font"),
        // Nested patterns multiply what the browser paints.
        (
            "<defs><pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'><rect fill='url(#q)'/></pattern></defs>",
            "inside",
        ),
        ("<text font-size='6'>x</text>", "phone"),
    ] {
        let problems = drawn(body).expect_err(body);
        assert!(
            problems
                .iter()
                .any(|p| p.path == "blocks[4].svg" && p.message.contains(says)),
            "{body}: {problems:?}"
        );
    }
}

/// A small file must not freeze a phone, nor hide a text by its size, its place or its colour.
#[test]
fn a_drawing_is_bounded_in_size_scale_and_number() {
    let many = |n: usize, one: &str| one.repeat(n);
    let points = "1 1 ".repeat(6000);
    let tile = "<pattern id='p' width='9' height='9' patternUnits='userSpaceOnUse'";
    for (body, says) in [
        ("<rect width='1e9' height='9'/>".to_owned(), "10000"),
        ("<path d='M0 0L99999 1'/>".to_owned(), "10000"),
        ("<g transform='translate(20000 0)'/>".to_owned(), "10000"),
        ("<g transform='scale(1000)'><rect/></g>".to_owned(), "scale"),
        ("<g transform='scale(9)'><g transform='scale(9)'><rect/></g></g>".to_owned(), "scale"),
        ("<g transform='matrix(0 0 0 0 1 1)'><rect/></g>".to_owned(), "scale"),
        ("<g transform='skewX(89.99)'><rect/></g>".to_owned(), "skew"),
        ("<text y='9' transform='scale(0.2)' font-size='14'>x</text>".to_owned(), "phone"),
        ("<g font-size='14' transform='scale(0.5)'><text y='9'>x</text></g>".to_owned(), "phone"),
        ("<g font-size='4'><text y='9'>x</text></g>".to_owned(), "phone"),
        ("<text y='9' font-size='1pt'>x</text>".to_owned(), "without a unit"),
        ("<text y='9' font-size='0.1em'>x</text>".to_owned(), "without a unit"),
        ("<text y='9' font-size='5%'>x</text>".to_owned(), "without a unit"),
        ("<text y='9' font-size='xx-small'>x</text>".to_owned(), "without a unit"),
        ("<rect width='2in' height='9'/>".to_owned(), "without a unit"),
        ("<text x='900' y='9'>x</text>".to_owned(), "outside"),
        ("<g transform='translate(0 -400)'><text y='9'>x</text></g>".to_owned(), "outside"),
        ("<text y='9'>a<tspan x='-500'>b</tspan></text>".to_owned(), "outside"),
        ("<text dx='5000' x='9' y='9'>x</text>".to_owned(), "outside"),
        ("<g opacity='0.1'><text y='9'>x</text></g>".to_owned(), "seen"),
        ("<g opacity='10'><text y='9' opacity='0.1'>x</text></g>".to_owned(), "seen"),
        ("<text y='9' fill='none'>x</text>".to_owned(), "seen"),
        ("<text y='9' textLength='1'>x</text>".to_owned(), "textLength"),
        ("<text y='9' letter-spacing='-9'>x</text>".to_owned(), "letter-spacing"),
        ("<defs><clipPath id='c'><rect/></clipPath></defs><g clip-path='url(#c)'><text y='9'>x</text></g>".to_owned(), "clip"),
        ("<svg viewBox='0 0 9000 9000'><text y='9'>x</text></svg>".to_owned(), "inside"),
        (many(1600, "<g/>"), "elements"),
        (format!("<polyline points='{points}'/>"), "points"),
        // Each repeats without end: a dash or a tile a thousandth of a unit wide.
        ("<path d='M0 0h360' stroke-dasharray='0.001'/>".to_owned(), "stroke-dasharray"),
        (format!("<defs>{}/></defs>", tile.replace("width='9'", "width='0.001'")), "pattern"),
        ("<defs><pattern id='p' width='0.5' height='0.5'/></defs>".to_owned(), "pattern"),
        (format!("<defs>{tile} patternTransform='scale(0.01)'/></defs>"), "patternTransform"),
        (format!("<defs>{tile}>{}</pattern></defs>", many(30, "<g/>")), "20"),
    ] {
        let Err(problems) = drawn(&body) else {
            panic!("allowed: {}", &body[..body.len().min(120)])
        };
        assert!(
            problems.iter().any(|p| p.message.contains(says)),
            "{} / {says}: {problems:?}",
            &body[..body.len().min(120)]
        );
    }
    // What honest drawings do: percentages, a rotated label, steps in a transform, short numbers.
    for body in [
        "<rect width='100%' height='100%' fill='var(--card)'/>",
        "<text transform='translate(350 50) rotate(90)' font-size='11' fill='var(--warn)'>prise</text>",
        "<g transform='translate(20,10) scale(0.9)'><text x='5' y='12' font-size='13px'>a<tspan x='5' dy='14'>b</tspan></text></g>",
        "<path d='M1.5.5-3,4a1 1 0 01.5.5z' stroke-dasharray='4 3'/>",
    ] {
        assert!(drawn(body).is_ok(), "{body}: {:?}", drawn(body).err());
    }
}

#[test]
fn a_drawing_is_one_well_formed_svg_with_a_view_box() {
    let root = |svg: &str| refused(&with("/blocks/4/svg", json!(svg)));
    assert!(root("<div/>")[0].1.contains("<svg"));
    assert!(
        root("<svg xmlns='http://www.w3.org/2000/svg'><rect></svg>")[0]
            .1
            .contains("XML")
    );
    assert!(
        root("<svg xmlns='http://www.w3.org/2000/svg'/>")[0]
            .1
            .contains("viewBox")
    );
    assert!(
        root("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 9000'/>")[0]
            .1
            .contains("viewBox")
    );
    assert!(root("<!DOCTYPE svg [<!ENTITY a 'b'>]><svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'>&a;</svg>")[0].1.contains("XML"));
    let long = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'>{}</svg>",
        " ".repeat(65_536)
    );
    assert!(root(&long)[0].1.contains("65536"));
}

// --- figures, shared with the page ---

/// The page's `display/values.test.ts` reads the same file, so the two write a value alike.
#[test]
fn values_read_as_in_french() {
    let cases: Value = serde_json::from_str(include_str!("../display/values.json")).unwrap();
    for case in cases["numbers"].as_array().unwrap() {
        let (value, unit, wanted) = (case[0].as_f64().unwrap(), case[1].as_str(), &case[2]);
        assert_eq!(&json!(number(value, unit)), wanted);
    }
    for case in cases["origins"].as_array().unwrap() {
        assert_eq!(
            origin(case[0].as_str(), case[1] == true, case[2] == true),
            case[3]
        );
    }
    for case in cases["tools"].as_array().unwrap() {
        assert_eq!(tool_name(case[0].as_str().unwrap()), case[1]);
    }
    for case in cases["texts"].as_array().unwrap() {
        assert_eq!(json!(words(case[0].as_str().unwrap(), paris())), case[1]);
    }
}

// --- the text of a display ---

#[test]
fn a_display_reads_as_text() {
    let text = text(&read(&whole()).unwrap(), paris(), 4000).replace(['\u{a0}', '\u{202f}'], " ");
    assert_eq!(
        text,
        "Dépenses de décembre\n\
         2 800 € au 22 décembre.\n\
         \n\
         ⚠️ À faire\n\
         Demander le remboursement.\n\
         \n\
         Inhabituel\n\
         Voiture\n\
         1. Garage : 460 € (trop cher)\n   11 déc.\n   « Révision »\n   https://garage.example/devis?id=1\n\
         2. Vidéo : deux fois\n\
         \n\
         • Cadence\n   Poids : 8,9 kg\n\
         • Plume\n   Poids : —\n\
         \n\
         • 1 : 890 €\n\
         • 5 : —\n\
         budget : 1 000 €\n\
         calme : jusqu’à 100 €\n\
         \n\
         Dessin : Un carré."
    );
}

#[test]
fn a_long_display_says_what_it_leaves_out() {
    let items: Vec<Value> = (1..=32)
        .map(|n| json!({"title": format!("Article {n}")}))
        .collect();
    let display = json!({"title": "Courses", "summary": "Trente-deux articles.", "blocks": [
        {"type": "list", "items": items}, {"type": "text", "text": "Fin."}]});
    let display = read(&display).unwrap();
    let whole = text(&display, paris(), 4000);
    assert!(whole.contains("• Article 20\n… et 12 autres\n"), "{whole}");
    assert!(whole.ends_with("Fin."), "{whole}");
    let short = text(&display, paris(), 200);
    assert!(short.encode_utf16().count() <= 200, "{short}");
    assert!(short.contains(" autres\n"), "{short}");
    assert!(short.ends_with("La suite est dans Bosco."), "{short}");
    // One paragraph longer than the message is cut and says so; an emoji counts for two.
    let display = json!({"title": "T", "summary": "S", "blocks": [{"type": "text", "text": "🎄".repeat(3000)}]});
    let long = text(&read(&display).unwrap(), paris(), 4000);
    assert!(long.encode_utf16().count() <= 4000);
    assert!(long.contains('…'), "{}", &long[long.len() - 40..]);
}

#[test]
fn a_long_curve_reads_as_its_ends_and_its_extremes() {
    let y: Vec<i64> = (0..24).map(|h| if h == 5 { -3 } else { h }).collect();
    let display = json!({"title": "Nuit", "summary": "Froid.", "blocks": [
        {"type": "chart", "kind": "line", "unit": "°C", "x": (0..24).collect::<Vec<_>>(),
         "series": [{"name": "Dehors", "y": y}]}]});
    let text = text(&read(&display).unwrap(), paris(), 4000).replace('\u{a0}', " ");
    assert!(
        text.ends_with("• Dehors : 0 °C (0), puis 23 °C (23) ; de -3 °C (5) à 23 °C (23)"),
        "{text}"
    );
}

// --- data that has no author ---

fn data(value: Value) -> String {
    literal_text(&of_data(&value), paris(), 4000).replace(['\u{a0}', '\u{202f}'], " ")
}

#[test]
fn a_question_s_context_reads_as_text_facts_or_a_table() {
    assert_eq!(
        data(json!("Payer EDF ?\nAvant lundi.")),
        "Payer EDF ?\nAvant lundi."
    );
    assert_eq!(
        data(
            json!({"fournisseur": "EDF", "montant_ttc": 12345.5, "payee": false, "echeance": "2026-12-24", "note": null})
        ),
        "• Echeance : 24 décembre 2026\n• Fournisseur : EDF\n• Montant ttc : 12 345,5\n• Note : —\n• Payee : non"
    );
    let offers = json!([{"title": "Cadence", "price": 419}, {"title": "Plume", "price": 289}]);
    assert!(matches!(of_data(&offers).blocks[0], Block::Table(_)));
    assert_eq!(
        data(offers),
        "• Cadence\n   Price : 419\n• Plume\n   Price : 289"
    );
    // Too much for a column: a list, whose items keep every field.
    let mails = json!([{"subject": "Facture", "body": "x".repeat(80), "from": "edf@example.org"}]);
    assert!(matches!(of_data(&mails).blocks[0], Block::List(_)));
    assert!(data(mails).starts_with("• Facture\n   Body : xxxx"));
    assert_eq!(data(json!(["a", "b"])), "• a\n• b");
    assert_eq!(
        data(json!({"facture": {"id": 1234567, "lignes": [{"nom": "a", "prix": 1}]}})),
        "Facture\n• Id : 1234567\n\nFacture › Lignes\n• a\n   Prix : 1"
    );
    assert_eq!(data(json!([])), "Aucune donnée.");
    assert_eq!(data(json!(null)), "Aucune donnée.");
}

// A run's data may be a mail, or a display a mail pretends to be: nothing of it is laid out by its
// author, and nothing of it is interpreted.
#[test]
fn data_is_literal_even_in_the_shape_of_a_display() {
    let shown = of_data(&whole());
    assert_eq!(shown.title, "");
    assert!(
        shown
            .blocks
            .iter()
            .all(|block| matches!(block, Block::Text(_) | Block::List(_) | Block::Table(_)))
    );
    let read = data(whole());
    assert!(read.contains("• Title : Dépenses de décembre"), "{read}");
    assert_eq!(data(json!("2**3 et `x`\n- non")), "2**3 et `x`\n- non");
    let inner = json!({"calcul": "2**3", "corps": "**Bosco** : `ok`\n- fait"});
    assert_eq!(
        data(inner),
        "• Calcul : 2**3\n• Corps\n   **Bosco** : `ok`\n   - fait"
    );
}

#[test]
fn nested_objects_keep_the_names_of_their_parents() {
    let account = |n: i64| json!({"compte": {"numero": n, "titulaire": "Léa"}});
    assert_eq!(
        data(json!({"debit": account(1), "credit": account(2)})),
        "Credit › Compte\n• Numero : 2\n• Titulaire : Léa\n\nDebit › Compte\n• Numero : 1\n• Titulaire : Léa"
    );
    // On one line, what belongs to an inner object stands in brackets.
    assert_eq!(
        data(json!([{"nom": "a", "debit": {"compte": {"x": 1}, "y": 2}, "z": 3}])),
        "• a\n   Debit : (Compte : (X : 1) · Y : 2)\n   Z : 3"
    );
}

#[test]
fn a_character_that_hides_or_reorders_never_passes() {
    for c in [
        '\u{200b}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}',
        '\u{feff}',
    ] {
        let text = format!("a{c}b");
        assert!(read(&with("/title", json!(text))).is_err(), "{c:?}");
        assert_eq!(data(json!({"x": text})), "• X : ab", "{c:?}");
        assert_eq!(visible(&text), format!("a⟨U+{:04X}⟩b", u32::from(c)));
    }
    assert_eq!(visible("é 🎄\n"), "é 🎄\n");
}

#[test]
fn a_number_too_long_to_be_exact_is_kept_as_written() {
    assert_eq!(
        data(json!({"compte": 9_007_199_254_740_993_i64})),
        "• Compte : 9007199254740993"
    );
}
