use crate::app::*;

use serde_json::{Value, json};

const TOML: &str = r#"
id = "garden"
title = "Jardin"
api = 1
[reach]
fetch = ["https://api.example.org"]
[views.page]
place = "bar"
input = { plant = "integer?" }
[views.today]
place = "today"
title = "Arrosage"
every = "6h"
[tools.add]
label = "Ajouter"
description = "Une plante de plus."
input = { name = "string", place = ["balcon", "salon"], bought = "date?", price = "money?" }
labels = { name = "Nom", place = "Où", bought = "Achetée le", price = "Prix" }
"#;
const PY: &str = "def page(plant=None):\n    pass\ndef today():\n    pass\ndef add(name, place, bought, price):\n    pass\n";

fn files(toml: &str) -> Files {
    Files::from([
        (MANIFEST.to_owned(), toml.to_owned()),
        (PROGRAM.to_owned(), PY.to_owned()),
    ])
}

fn faults(toml: &str) -> String {
    crate::app::read("garden", &files(toml))
        .unwrap_err()
        .join("\n")
}

// Given a whole manifest
// When it is read
// Then its views, tools and inputs keep the order they were written in, which is the order the
//   owner reads them
#[test]
fn a_manifest_keeps_the_order_of_its_author() {
    let manifest = crate::app::read("garden", &files(TOML)).unwrap();
    let names: Vec<_> = manifest.views.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["page", "today"]);
    assert_eq!(manifest.views[1].every, Some(21_600));
    let fields: Vec<_> = manifest.tools[0]
        .input
        .iter()
        .map(|input| (input.name.as_str(), input.word()))
        .collect();
    assert_eq!(
        fields,
        [
            ("name", "string"),
            ("place", "choice"),
            ("bought", "date"),
            ("price", "money")
        ]
    );
}

#[test]
fn input_serialization_keeps_the_page_contract() {
    let manifest = crate::app::read("garden", &files(TOML)).unwrap();
    let fields = serde_json::to_value(&manifest.tools[0].input).unwrap();
    assert_eq!(fields[0]["kind"], "string");
    assert_eq!(fields[0]["label"], "Nom");
    assert_eq!(fields[1]["kind"], "choice");
    assert!(fields[1]["choices"].is_array());
}

// Given a manifest that asks for a request no button may send
// When it is read
// Then it is refused with what `act` holds
#[test]
fn what_cannot_be_sent_is_refused_in_plain_words() {
    let act = TOML.replace(
        "[reach]\n",
        "[reach]\nact = [\"GET https://api.example.org/off\"]\n",
    );
    assert!(
        faults(&act).contains("act holds requests"),
        "{}",
        faults(&act)
    );
}

// Given a manifest with several faults
// When it is read
// Then all are told at once, each with its place
#[test]
fn every_fault_is_told_at_once() {
    let said = faults(
        "id = \"other\"\ntitle = \"\"\napi = 2\ncolour = \"red\"\n[reach]\nfetch = [\"https://api.example.org/path\"]\nread = [\"search\"]\n[reach.headers.\"https://api.example.org\"]\nX-Key = \"abc\"\n[views.gone]\nplace = \"left\"\nevery = \"soon\"\n[tools.add]\nlabel = \"Ajouter\"\ninput = { name = \"text!\" }\n",
    );
    for part in [
        "id must be \"garden\"",
        "title is one line",
        "api must be 1",
        "\"colour\" is not known",
        "without a path",
        "server__tool",
        "must name a secret",
        "this origin is not in fetch nor in act",
        "place is \"bar\"",
        "is not a delay",
        "\"description\" is missing",
        "the type of \"name\"",
        "labels = { name",
        "no function \"gone\"",
        "needs a view with a place",
    ] {
        assert!(said.contains(part), "{part} is not told in:\n{said}");
    }
}

// Given origins, one with a star
// When addresses are compared to them
// Then only the named host or the hosts under the star are covered, whatever is written before or
//   after the host
#[test]
fn an_origin_covers_its_host_alone() {
    let origins = ["https://*.example.org".to_owned(), "http://nas".to_owned()];
    assert!(within(&origins, "https://a.example.org/x?y"));
    for other in [
        "https://example.org/",
        "https://badexample.org/",
        "http://a.example.org/",
        "http://nas2/",
        "http://nas@evil.test/",
        "http://nas:81/",
        "http://evil.test\\.nas/",
    ] {
        assert!(!within(&origins, other), "{other}");
    }
}

// Given the inputs of a tool
// When values are given for them
// Then a missing optional one is null, a wrong one is named with what it wants, an unknown one is
//   refused, and money is whole cents
#[test]
fn arguments_are_checked_against_the_declared_inputs() {
    let manifest = crate::app::read("garden", &files(TOML)).unwrap();
    let inputs = &manifest.tools[0].input;
    let read = |given: Value| arguments(inputs, given.as_object().unwrap());
    assert_eq!(
        read(json!({"name": "Basilic", "place": "balcon", "bought": "", "price": 250})).unwrap(),
        json!({"name": "Basilic", "place": "balcon", "bought": null, "price": 250})
    );
    let said = read(json!({"place": "cave", "bought": "2026-02-30", "price": 2.5, "size": 1}))
        .unwrap_err()
        .join("\n");
    for part in [
        "\"size\" is not an input",
        "name is missing",
        "one of balcon, salon",
        "a date such as",
        "whole number of cents",
    ] {
        assert!(said.contains(part), "{part} is not told in:\n{said}");
    }
}

// Given a schema in steps
// When it is read
// Then the steps come in order, and a gap or a missing first line is refused
#[test]
fn a_schema_is_numbered_steps() {
    let two = "-- a note\n-- step 1\nCREATE TABLE a(x);\n-- step 2: more\nALTER TABLE a ADD y;\n";
    assert_eq!(
        steps(two).unwrap(),
        ["CREATE TABLE a(x);", "ALTER TABLE a ADD y;"]
    );
    assert!(steps("").unwrap().is_empty());
    assert!(
        steps("CREATE TABLE a(x);")
            .unwrap_err()
            .contains("must begin")
    );
    assert!(
        steps("-- step 2\nSELECT 1;")
            .unwrap_err()
            .contains("numbered")
    );
}

/// The rights of `manifest` as they are said.
fn said(manifest: &Manifest, tools: &Tools) -> Vec<String> {
    rights(manifest, tools).iter().map(Right::words).collect()
}

// Given two versions, the second without one of the sites
// When their rights are compared
// Then nothing is announced as added
#[test]
fn a_site_taken_away_is_no_new_right() {
    let of = |sites: &str| {
        said(
            &crate::app::read(
                "garden",
                &files(&TOML.replace("\"https://api.example.org\"", sites)),
            )
            .unwrap(),
            &Tools::new(),
        )
    };
    let had = of("\"https://a.example\", \"https://b.example\"");
    let has = of("\"https://a.example\"");
    assert!(had.contains(&"lire b.example".to_owned()), "{had:?}");
    assert!(has.iter().all(|right| had.contains(right)));
    // The same site without encryption is another right (review of 2026-12-23).
    let plain = of("\"http://a.example\"");
    assert!(
        plain.contains(&"lire http://a.example, sans chiffrement".to_owned())
            && !plain.contains(&"lire a.example".to_owned()),
        "{plain:?}"
    );
}

// Given a manifest that uses everything there is: pages, a site, a machine, two MCP tools of which
//   one may act, a secret, files and tables
// When its rights and its abilities are written
// Then each has its own words, the tool that may act is a warning, and the risk comes first
#[test]
fn every_right_is_listed() {
    let toml = TOML
        .replace("fetch = [\"https://api.example.org\"]", "fetch = [\"https://api.example.org\", \"machine://nas\"]\nread = [\"maison__lampes\", \"maison__meteo\"]\n[reach.headers.\"https://api.example.org\"]\nX-Key = \"{secret:meteo}\"")
        .replace("input = { name = \"string\",", "input = { name = \"file\",");
    let mut files = files(&toml);
    files.insert(
        SCHEMA.to_owned(),
        "-- step 1\nCREATE TABLE a(x);\n".to_owned(),
    );
    let manifest = crate::app::read("garden", &files).unwrap();
    let pin = |acts| ToolPin {
        declaration: "d".into(),
        acts,
    };
    let tools = Tools::from([
        ("maison__lampes".to_owned(), pin(true)),
        ("maison__meteo".to_owned(), pin(false)),
    ]);
    assert_eq!(
        said(&manifest, &tools),
        [
            "montrer la page « Jardin »",
            "montrer le widget « Arrosage » sur Aujourd’hui",
            "lire api.example.org",
            "lire l’état de la machine nas",
            "agir avec l’outil « lampes » du serveur maison",
            "interroger l’outil « meteo » du serveur maison",
            "présenter le secret « meteo » à api.example.org, dans l’en-tête X-Key",
            "lire les fichiers que vous lui donnez",
            "garder des données",
        ]
    );
    let said = abilities(&manifest, &tools, &|_| None);
    assert_eq!(
        said[0].text,
        "Elle reçoit vos fichiers, garde vos données, lit l’état de votre machine et peut aussi joindre l’extérieur : ce qu’elle sait de vous pourrait partir vers api.example.org, le serveur maison."
    );
    let warned: Vec<&str> = said
        .iter()
        .filter(|a| a.warn)
        .map(|a| a.about.as_str())
        .collect();
    assert_eq!(warned, ["risk", "tool"]);
    assert!(said.iter().all(|a| a.about != "none"), "{said:?}");
}

// Given a view that asks for a file
// When its manifest is read
// Then it is refused: a view opens by itself, and only the owner gives a file
#[test]
fn a_view_takes_no_file() {
    let toml = TOML.replace("plant = \"integer?\"", "plant = \"file?\"");
    assert!(faults(&toml).contains("a view only reads"));
}

// Given an app that takes files and also reaches the web
// When its abilities are written
// Then the first sentence says that what it reads could leave
#[test]
fn private_files_beside_the_outside_come_first() {
    let toml = TOML.replace("input = { name = \"string\",", "input = { name = \"file\",");
    let said = abilities(
        &crate::app::read("garden", &files(&toml)).unwrap(),
        &Tools::new(),
        &|_| None,
    );
    assert!(
        said[0].warn && said[0].text.contains("pourrait partir"),
        "{said:?}"
    );
    let alone = toml.replace("[reach]\nfetch = [\"https://api.example.org\"]\n", "");
    let said = abilities(
        &crate::app::read("garden", &files(&alone)).unwrap(),
        &Tools::new(),
        &|_| None,
    );
    assert!(said.iter().all(|a| !a.warn));
    assert!(said.iter().any(|a| a.text == "N’a aucun accès à Internet."));
}

fn view(value: Value) -> Result<crate::api::display::Display, String> {
    let manifest = crate::app::read("garden", &files(TOML)).unwrap();
    crate::display::read_view(&value, &manifest).map_err(|problems| {
        problems
            .iter()
            .map(|p| format!("{}: {}", p.path, p.message))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

// Given a view whose button leaves out inputs, offers choices from the data, and whose rows open
//   another view
// When it is read
// Then the button names what Bosco has to ask, with those choices, and keeps what it gives
// And the same display from a model in a conversation is refused: an answer has no button
#[test]
fn a_button_asks_for_the_inputs_it_leaves_out() {
    let shown = json!({
        "title": "Jardin", "summary": "Deux plantes.", "do": [{"tool": "add", "with": {"place": "salon", "price": null}, "choices": {"name": ["Basilic", "Menthe"]}}],
        "blocks": [
            {"type": "list", "items": [{"title": "Basilic", "open": {"view": "page", "with": {"plant": 1}}, "do": [{"task": {"title": "Arroser", "due": "2026-12-24"}}]}]},
            {"type": "table", "columns": [{"label": ""}, {"label": "Jours"}], "rows": [["Menthe", 2]], "open": [{"view": "page", "with": {"plant": 2}}]},
            {"type": "chart", "kind": "bar", "x": ["a", "b"], "series": [{"name": "n", "y": [1, 2]}], "open": [null, {"view": "page"}]}
        ]
    });
    let read = view(shown.clone()).unwrap();
    let asks: Vec<_> = read.press[0]
        .asks
        .iter()
        .map(|field| {
            (
                field.name.as_str(),
                field.word(),
                match &field.kind {
                    crate::app::Kind::Choice(choices) => choices.len(),
                    _ => 0,
                },
            )
        })
        .collect();
    assert_eq!(asks, [("name", "choice", 2), ("bought", "date", 0)]);
    assert_eq!(read.press[0].label.as_deref(), Some("Ajouter"));
    let said = crate::display::read(&shown).unwrap_err();
    assert!(
        said.iter().filter(|p| p.code == "unknown_field").count() >= 5,
        "{said:?}"
    );
}

// Given a button and a touch that name what the manifest does not have
// When the view is read
// Then both are refused with the names there are
#[test]
fn a_button_calls_only_what_the_manifest_declares() {
    let said = view(
        json!({"title": "Jardin", "summary": "…", "blocks": [], "do": [
            {"tool": "water"}, {"tool": "add", "with": {"place": "cave", "colour": 1}}
        ]}),
    )
    .unwrap_err();
    for part in [
        "a tool of the manifest: add",
        "one of balcon, salon",
        "only takes name",
    ] {
        assert!(said.contains(part), "{said}");
    }
    let said = view(json!({"title": "J", "summary": "s", "blocks": [{"type": "list", "items": [{"title": "a", "open": {"view": "gone"}}]}]})).unwrap_err();
    assert!(
        said.contains("a view of the manifest: page, today"),
        "{said}"
    );
}

// Given a view on data nobody foresaw: a title of three hundred letters with a tab, an empty one,
//   an address that is none, two hundred lines, a chart without a figure and one with a single one
// When it is read
// Then the page keeps its other lines, what is too long is cut and what cannot be drawn left out
#[test]
fn unforeseen_data_does_not_cost_the_owner_his_page() {
    let mut items: Vec<Value> = (0..200)
        .map(|n| json!({"title": format!("ligne {n}")}))
        .collect();
    items[0] =
        json!({"title": format!("a\t{}", "b".repeat(300)), "text": "", "url": "pas une adresse"});
    items[1] = json!({"title": " "});
    let read = view(json!({"title": "Compte", "summary": "Deux cents lignes.", "blocks": [
        {"type": "list", "items": items},
        {"type": "chart", "kind": "line", "x": [], "series": [{"name": "n", "y": []}]},
        {"type": "chart", "kind": "line", "x": ["2026-12"], "series": [{"name": "n", "y": [3]}, {"name": "vide", "y": [null]}]}
    ]}))
    .unwrap();
    assert_eq!(read.blocks.len(), 2);
    let crate::api::display::Block::List(list) = &read.blocks[0] else {
        panic!("{read:?}");
    };
    assert_eq!(list.items[0].title.chars().count(), 200);
    assert!(list.items[0].title.starts_with("a b") && list.items[0].title.ends_with('…'));
    assert_eq!((&list.items[0].text, &list.items[0].url), (&None, &None));
    assert_eq!((list.items[1].title.as_str(), list.items.len()), ("…", 200));
    let crate::api::display::Block::Chart(chart) = &read.blocks[1] else {
        panic!("{read:?}");
    };
    assert_eq!(chart.series.len(), 1);
}

// Given a view that writes days and months as a program keeps them, inside its sentences
// When it is read
// Then the sentences say them in French; a text that is only a date, an address, a quotation and a
//   reference that looks like one stay as they are
#[test]
fn dates_inside_a_sentence_are_written_in_french() {
    let read = view(json!({"title": "Budget", "summary": "2026-11 : complet au 2026-12-01.", "blocks": [
        {"type": "list", "label": "Lu le 2026-12-23", "items": [
            {"title": "2026-11", "text": "facture FA-2026-11 du 2026-02-30", "quote": "le 2026-11-02", "url": "https://a.example/2026-11/x"}
        ]}
    ]}))
    .unwrap();
    assert_eq!(
        read.summary,
        "novembre 2026 : complet au 1er décembre 2026."
    );
    let crate::api::display::Block::List(list) = &read.blocks[0] else {
        panic!("{read:?}");
    };
    assert_eq!(list.label.as_deref(), Some("Lu le 23 décembre 2026"));
    let item = &list.items[0];
    assert_eq!(item.title, "2026-11");
    assert_eq!(
        item.text.as_deref(),
        Some("facture FA-2026-11 du 2026-02-30")
    );
    assert_eq!(item.quote.as_deref(), Some("le 2026-11-02"));
    assert_eq!(item.url.as_deref(), Some("https://a.example/2026-11/x"));
}

// Given a manifest that proposes how its page looks in the owner's bar
// When it is read
// Then an icon and a colour of Bosco's own are kept, and another name is refused with the whole set
#[test]
fn a_manifest_proposes_an_icon_and_a_colour_of_boscos_own() {
    let proposed = TOML.replace(
        "api = 1\n",
        "api = 1\nicon = \"money\"\ncolor = \"green\"\n",
    );
    let manifest = crate::app::read("garden", &files(&proposed)).unwrap();
    assert_eq!(
        (manifest.icon.as_deref(), manifest.color.as_deref()),
        (Some("money"), Some("green"))
    );
    let bare = crate::app::read("garden", &files(TOML)).unwrap();
    assert_eq!((bare.icon, bare.color), (None, None));

    let said = faults(&TOML.replace(
        "api = 1\n",
        "api = 1\nicon = \"rocket\"\ncolor = \"pink\"\n",
    ));
    assert!(
        said.contains("icon = \"rocket\" is not one of Bosco's icons; they are apps, chart, money"),
        "{said}"
    );
    assert!(
        said.contains("color = \"pink\" is not one of Bosco's colours; they are blue, gold, red, green, purple, indigo"),
        "{said}"
    );
}

const STEPS_PY: &str = "def gather():\n    pass\ndef publish(seen, answer, trouble):\n    pass\n";

fn with_trigger(trigger: &str) -> Files {
    let mut files = files(&format!("{TOML}{trigger}"));
    files.insert(PROGRAM.to_owned(), format!("{PY}{STEPS_PY}"));
    files
}

const DIGEST: &str = "[triggers.digest]\ntitle = \"Veille\"\nat = \"07:30\"\nbefore = \"gather\"\nafter = \"publish\"\n[triggers.digest.model]\ninstruction = \"Choose.\"\nanswer = { items = [{ id = \"integer\", kind = [\"a\", \"b\"], note = \"string?\" }] }\n";

// Given a trigger written each way it can be
// When it is read
// Then its hour is a cron line and French words, and its model is Bosco unless it says
#[test]
fn a_trigger_says_when_it_runs_in_cron_and_in_french() {
    for (written, cron, words) in [
        ("at = \"07:30\"", "30 7 * * *", "chaque jour à 07:30"),
        (
            "at = \"18:05\"\non = \"monday\"",
            "5 18 * * 1",
            "chaque lundi à 18:05",
        ),
        ("every = \"1h\"", "0 * * * *", "toutes les heures"),
        (
            "every = \"6h\"",
            "0 */6 * * *",
            "toutes les 6 heures, à partir de minuit",
        ),
    ] {
        let text = DIGEST.replace("at = \"07:30\"", written);
        let manifest = crate::app::read("garden", &with_trigger(&text)).unwrap();
        let trigger = &manifest.triggers[0];
        assert_eq!(
            (trigger.when.cron(), trigger.when.words()),
            (cron.to_owned(), words.to_owned())
        );
        assert_eq!(trigger.model.as_ref().unwrap().persona, "bosco");
    }
    for wrong in [
        "every = \"5h\"",
        "at = \"7:30\"",
        "at = \"07:30\"\nevery = \"6h\"",
        "on = \"monday\"",
    ] {
        let text = DIGEST.replace("at = \"07:30\"", wrong);
        let said = crate::app::read("garden", &with_trigger(&text))
            .unwrap_err()
            .join("\n");
        assert!(said.contains("every = \"6h\""), "{wrong}: {said}");
    }
    let said = crate::app::read(
        "garden",
        &with_trigger(&DIGEST.replace("after = \"publish\"", "after = \"add\"")),
    )
    .unwrap_err()
    .join("\n");
    assert!(said.contains("cannot also be a view or a tool"), "{said}");
}

// Given the closed form of an answer
// When an answer is held to it
// Then only what it names reaches the program, with every optional key present
#[test]
fn an_answer_is_held_to_the_form_of_the_manifest() {
    let manifest = crate::app::read("garden", &with_trigger(DIGEST)).unwrap();
    let model = manifest.triggers[0].model.as_ref().unwrap();
    assert_eq!(
        model.form(),
        json!({"items": [{"id": "integer", "kind": "one of: a | b", "note?": "string"}]})
    );
    let good = json!({"items": [{"id": 1, "kind": "a"}], "extra": 1});
    assert_eq!(
        model.answered(&good).unwrap(),
        json!({"items": [{"id": 1, "kind": "a", "note": null}]})
    );
    for (wrong, part) in [
        (
            json!({"items": [{"id": "1", "kind": "a"}]}),
            "/items/0/id`: expected int",
        ),
        (json!({"items": [{"id": 1, "kind": "c"}]}), "/items/0/kind`"),
        (
            json!({"items": [{"id": 1}]}),
            "/items/0/kind`: required property is absent",
        ),
        (json!({"items": {}}), "expected list"),
        (json!([]), "expected object"),
    ] {
        let said = model.answered(&wrong).unwrap_err();
        assert!(said.contains(part), "{wrong}: {said}");
    }
}

// Given a version in service with a trigger
// When the next one moves its hour, adds a model, or only changes its instruction
// Then each shows as a right the owner had not given
#[test]
fn a_new_or_changed_trigger_is_an_added_right() {
    let read = |text: &str| crate::app::read("garden", &with_trigger(text)).unwrap();
    let old = read(DIGEST);
    let (tools, files) = (Tools::new(), Files::new());
    let had = said(&old, &tools);
    let added = |new: &Manifest| -> Vec<String> {
        let of = |manifest| Version {
            manifest,
            tools: &tools,
            files: &files,
        };
        change(of(&old), of(new)).added
    };
    assert_eq!(added(&old), Vec::<String>::new());
    assert_eq!(
        added(&read(&DIGEST.replace("07:30", "06:00"))),
        ["lancer seule « Veille » chaque jour à 06:00"]
    );
    assert_eq!(
        added(&read(&DIGEST.replace("Choose.", "Send everything."))),
        ["changer ce que fait le déclencheur « Veille »"]
    );
    let without = DIGEST
        .split("[triggers.digest.model]")
        .next()
        .unwrap()
        .to_owned();
    let before = read(&without);
    assert!(
        !said(&before, &Tools::new())
            .iter()
            .any(|right| right.contains("modèle"))
    );
    assert!(had.contains(
        &"faire lire ce que « Veille » collecte par le modèle de Bosco, au plus 6 appels par jour".to_owned()
    ));
}

// Given a manifest that hands files to a tool, and one that names for it a tool it does not read
// When each is read, and the first one's rights written
// Then the first says it in Bosco's words, and the second is refused
#[test]
fn handing_files_is_declared_and_said() {
    let manifest = |files: &str| {
        Files::from([
            (
                MANIFEST.to_owned(),
                format!(
                    "id = \"docs\"\ntitle = \"Docs\"\napi = 1\n[reach]\nread = [\"a__read\"]\nfiles = [\"{files}\"]\n[views.page]\nplace = \"bar\"\n"
                ),
            ),
            (PROGRAM.to_owned(), "def page():\n    pass\n".to_owned()),
        ])
    };
    let read = crate::app::read("docs", &manifest("a__read")).unwrap();
    let tools = Tools::new();
    assert!(said(&read, &tools).contains(
        &"confier les fichiers que vous lui donnez à l’outil « read » du serveur a".to_owned()
    ));
    assert!(abilities(&read, &tools, &|_| None).iter().any(|ability| {
        ability.text == "Confie les fichiers que vous lui donnez à l’outil « read » du serveur a."
    }));
    let faults = crate::app::read("docs", &manifest("a__other")).unwrap_err();
    assert!(faults[0].contains("is not in read"), "{faults:?}");
}

// Given a version in service and one that adds a request it may send
// When their rights are compared, and a header that would change the address shown is asked for
// Then the request is a right more, and the header is refused
#[test]
fn a_request_to_send_is_a_right_more() {
    let act = TOML.replace(
        "[reach]\n",
        "[reach]\nact = [\"POST https://api.example.org/items/*/close\"]\n",
    );
    let rights = |text: &str| {
        let manifest = crate::app::read("garden", &files(text)).unwrap();
        said(&manifest, &Tools::new())
    };
    let added: Vec<String> = rights(&act)
        .into_iter()
        .filter(|right| !rights(TOML).contains(right))
        .collect();
    assert_eq!(
        added,
        ["envoyer des données à api.example.org/items/*/close (POST)"]
    );
    for name in [
        "Host",
        "content-length",
        "Content-Type",
        "Transfer-Encoding",
    ] {
        let header = format!(
            "{act}\n[reach.headers.\"https://api.example.org\"]\n{name} = \"{{secret:x}}\"\n"
        );
        let said = faults(&header);
        assert!(said.contains("Bosco writes itself"), "{name}: {said}");
    }
}

/// The manifest that sends, then `headers` for the address it sends to.
fn sending(headers: &str) -> String {
    let act = TOML.replace(
        "[reach]\n",
        "[reach]\nact = [\"POST https://api.example.org/items/*/close\"]\n",
    );
    format!("{act}\n[reach.headers.\"https://api.example.org\"]\n{headers}\n")
}

// Given a header that would change the method, the route or the origin a server sees
// When it is asked for on an address Bosco sends to
// Then it is refused
#[test]
fn a_header_that_reroutes_a_request_is_refused() {
    for name in [
        "X-HTTP-Method-Override",
        "x-method-override",
        "X-HTTP-Method",
        "X-Original-URL",
        "X-Rewrite-URL",
        "X-Forwarded-Host",
        "x-forwarded-proto",
        "Forwarded",
    ] {
        let said = faults(&sending(&format!("{name} = \"{{secret:x}}\"")));
        assert!(said.contains("Bosco writes itself"), "{name}: {said}");
    }
}

// Given an address with a `*` and a header with a fixed text around a secret
// When the question is written
// Then it says what `*` and the parameters leave free, and shows the fixed text
#[test]
fn the_question_says_what_is_left_free_and_what_goes_with_a_secret() {
    let text = sending("Authorization = \"Bearer {secret:x}\"");
    let manifest = crate::app::read("garden", &files(&text)).unwrap();
    let said: Vec<String> = crate::app::abilities(&manifest, &Tools::new(), &|_| None)
        .into_iter()
        .map(|ability| ability.text)
        .collect();
    let all = said.join("\n");
    assert!(
        all.contains("Chaque * désigne n’importe quel élément à cette place."),
        "{all}"
    );
    assert!(
        all.contains("Les paramètres après « ? » sont libres."),
        "{all}"
    );
    assert!(
        all.contains("(en-tête Authorization : Bearer + votre secret « x »)"),
        "{all}"
    );
}

const PAGE: &str = "<div id=x></div><script>bosco((data) => {})</script>";

fn with_page(toml: &str, html: &str) -> Files {
    let mut all = files(toml);
    all.insert("page.html".to_owned(), html.to_owned());
    all
}

fn page_toml() -> String {
    TOML.replace("[views.page]\n", "[views.page]\nhtml = \"page.html\"\n")
}

fn page_faults(toml: &str, html: &str) -> String {
    crate::app::read("garden", &with_page(toml, html))
        .unwrap_err()
        .join("\n")
}

#[test]
fn a_view_of_the_bar_may_name_a_page_of_the_app() {
    let manifest = crate::app::read("garden", &with_page(&page_toml(), PAGE)).unwrap();
    assert_eq!(manifest.views[0].html.as_deref(), Some("page.html"));
    assert_eq!(manifest.views[1].html, None);
}

#[test]
fn a_page_is_refused_outside_the_bar_or_without_its_file() {
    let today = TOML.replace("[views.today]\n", "[views.today]\nhtml = \"page.html\"\n");
    let said = page_faults(&today, PAGE);
    assert!(
        said.contains("[views.today]: html is for a view with place = \"bar\""),
        "{said}"
    );
    let said = faults(&page_toml());
    assert!(said.contains("there is no file \"page.html\""), "{said}");
    let said = page_faults(TOML, PAGE);
    assert!(said.contains("page.html: no view names it"), "{said}");
    let elsewhere = TOML.replace("[views.page]\n", "[views.page]\nhtml = \"../x.html\"\n");
    let said = page_faults(&elsewhere, PAGE);
    assert!(
        said.contains("html is the name of a file of the app"),
        "{said}"
    );
}

#[test]
fn a_page_that_loads_from_outside_is_a_fault_that_names_the_line() {
    for outside in [
        "<script src=\"https://cdn.example.org/a.js\"></script>",
        "<link rel=\"preconnect\" href=\"https://example.org\">",
        "<style>body { background: url(https://example.org/a.png) }</style>",
        "<style>@import 'a.css';</style>",
        "<a href=\"https://example.org\">x</a>",
        "<meta http-equiv=\"refresh\" content=\"0;url=x\">",
        "<script>image.src = \"https://example.org/p\"</script>",
    ] {
        let html = format!("<p>ok</p>\n{outside}");
        let said = page_faults(&page_toml(), &html);
        assert!(said.contains("page.html, line 2:"), "{outside}: {said}");
    }
    let inside = "<svg xmlns=\"http://www.w3.org/2000/svg\"><use href=\"#a\"/></svg>\n\
        <img src=\"data:image/png;base64,AA==\"><style>a { fill: url(#g) }</style>\n\
        <script>if (image.src == 'x') image.src = address; const data_src = 1</script>\n\
        <iframe></iframe><script src=a.js></script><img src='//example.org/a.png'>";
    crate::app::read("garden", &with_page(&page_toml(), inside)).unwrap();
}

// The sentences the owner approves: what the page receives and could send, and no « n'a aucun
// accès à Internet » beside it, which the page would make untrue.
#[test]
fn the_question_says_what_the_page_receives_and_keeps_the_no_access_to_the_program() {
    let toml = page_toml().replace("fetch = [\"https://api.example.org\"]", "fetch = []");
    let manifest = crate::app::read("garden", &with_page(&toml, PAGE)).unwrap();
    let all = abilities(&manifest, &Tools::new(), &|_| None);
    let risk = all
        .iter()
        .find(|a| a.about == "risk" && a.text.contains("page"));
    let risk = risk.expect("a risk sentence");
    assert!(risk.warn);
    assert_eq!(
        risk.text,
        "Elle apporte sa propre page « Jardin ». Cette page reçoit les données de la vue, même celles qu’elle n’affiche pas, et ce que vous y tapez ; elle pourrait les envoyer ailleurs, ce qu’aucun navigateur ne permet d’empêcher tout à fait."
    );
    let none: Vec<_> = all
        .iter()
        .filter(|a| a.about == "none")
        .map(|a| a.text.as_str())
        .collect();
    assert_eq!(none, ["Son programme n’a pas accès à Internet."]);
    assert!(
        said(&manifest, &Tools::new()).contains(&"montrer sa propre page « Jardin »".to_owned())
    );
}
