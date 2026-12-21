//! What the administration document accepts, refuses, and materialises: a proxy connection, an
//! opaque model id with slashes, variant rules, and the role assignments that name them.

use serde_json::json;
use std::collections::BTreeMap;

use super::assignments::{Assignments, DEFAULT_AGENT, LAYERS};
use super::{Api, CatalogFormat, Catalogue, Checked, Model, Provider};

fn proxy_catalogue() -> serde_json::Value {
    json!({
        "version": 1,
        "providers": {
            "omniroute": {
                "base_url": "https://omniroute.example/v1",
                "api_key_env": "ASSISTANT_OMNIROUTE_KEY",
                "catalog_format": "omniroute"
            },
            "local": {
                "label": "llama.cpp sur le poste",
                "base_url": "http://127.0.0.1:8080/v1",
                "connect_timeout_ms": 2000,
                "enabled": false
            }
        },
        "models": [
            {"provider": "omniroute", "model": "combo/claude-opus-5-5", "context_window": 1000000,
             "max_output_tokens": 128000, "supports_tools": true,
             "variants": {"high": {"reasoning_effort": "high"}, "low": {"reasoning_effort": "low"}},
             "default_variant": "high"},
            {"provider": "omniroute", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"},
            {"provider": "local", "model": "qwen3-coder"}
        ]
    })
}

/// Every diagnostic a document earns, shape or semantics: what a write path runs before storing.
fn refuse(document: serde_json::Value) -> Vec<assistant_api::web::Diagnostic> {
    match Catalogue::check(document) {
        Checked::Invalid(errors) => errors,
        Checked::Ok(catalogue) => catalogue.validate(),
    }
}

fn codes(errors: Vec<assistant_api::web::Diagnostic>) -> Vec<(String, String)> {
    errors
        .into_iter()
        .map(|error| (error.code, error.path))
        .collect()
}

// Given a catalogue naming a proxy connection, an id with slashes, a decision model and a disabled
//   local connection
// When it is checked
// Then it is accepted, the enabled aliases are exactly the proxy's, and the materialised document
//   is the runtime's own shape: no label, no enable flag, no disabled entry
#[test]
fn a_proxy_catalogue_is_accepted_and_materialises_the_runtimes_shape() {
    let Checked::Ok(catalogue) = Catalogue::check(proxy_catalogue()) else {
        panic!("refused");
    };
    assert_eq!(
        catalogue.enabled_aliases(),
        [
            "omniroute/combo/claude-opus-5-5",
            "omniroute/openrouter/typesafe/jev-1.14"
        ]
        .map(str::to_owned)
        .into()
    );
    assert_eq!(
        catalogue.aliases_with_api(Api::SystemOne),
        ["omniroute/openrouter/typesafe/jev-1.14".to_owned()].into()
    );
    let materialised = catalogue.materialised();
    assert_eq!(
        materialised["providers"]["omniroute"]["catalog_format"],
        json!("omniroute")
    );
    assert!(
        materialised["providers"]["local"].is_null(),
        "a disabled connection is not materialised"
    );
    assert!(
        materialised["providers"]["omniroute"]["label"].is_null(),
        "a display label never reaches the runtime"
    );
    assert!(
        materialised["models"]["local/qwen3-coder"].is_null(),
        "a model of a disabled connection is not materialised"
    );
    let opus = &materialised["models"]["omniroute/combo/claude-opus-5-5"];
    assert_eq!(opus["provider"], json!("omniroute"));
    assert_eq!(opus["model"], json!("combo/claude-opus-5-5"));
    assert_eq!(opus["variants"]["high"]["reasoning_effort"], json!("high"));
    assert_eq!(opus["default_variant"], json!("high"));
    assert_eq!(
        materialised["models"]["omniroute/openrouter/typesafe/jev-1.14"]["api"],
        json!("systemone")
    );
}

// Given documents with a bad URL, a credential inside the URL, an unknown provider, a duplicate
//   alias, a reserved variant key, a dangling default variant and a timeout out of bounds
// When each is checked
// Then each is refused with its own code at the pointer of the culprit
#[test]
fn every_shape_problem_is_named_at_its_field() {
    let base = proxy_catalogue();
    let cases: Vec<(serde_json::Value, &str, &str)> = vec![
        (
            patch(&base, "/providers/omniroute/base_url", json!("ftp://x")),
            "invalid_base_url",
            "/providers/omniroute/base_url",
        ),
        (
            patch(
                &base,
                "/providers/omniroute/base_url",
                json!("https://user:secret@proxy.example/v1"),
            ),
            "invalid_base_url",
            "/providers/omniroute/base_url",
        ),
        (
            patch(&base, "/providers/omniroute/api_key_env", json!("1BAD")),
            "invalid_key_env",
            "/providers/omniroute/api_key_env",
        ),
        (
            patch(&base, "/providers/local/request_timeout_ms", json!(0)),
            "invalid_timeout",
            "/providers/local/request_timeout_ms",
        ),
        (
            patch(&base, "/models/2/model", json!("a b")),
            "invalid_model_id",
            "/models/2/model",
        ),
        (
            patch(&base, "/models/2/provider", json!("elsewhere")),
            "unknown_provider",
            "/models/2/provider",
        ),
        (
            patch(
                &base,
                "/models/2",
                json!({"provider": "omniroute", "model": "combo/claude-opus-5-5"}),
            ),
            "duplicate_model",
            "/models/2",
        ),
        (
            patch(&base, "/models/0/variants/high/temperature", json!(0.2)),
            "reserved_variant_key",
            "/models/0/variants/high/temperature",
        ),
        (
            patch(&base, "/models/0/default_variant", json!("maximal")),
            "unknown_default_variant",
            "/models/0/default_variant",
        ),
        (
            patch(&base, "/models/2/default_variant", json!("high")),
            "unknown_default_variant",
            "/models/2/default_variant",
        ),
        (
            patch(&base, "/models/0/max_output_tokens", json!(2000000)),
            "invalid_context",
            "/models/0/max_output_tokens",
        ),
        (
            patch(
                &base,
                "/providers/omniroute",
                json!({"base_url": "https://x.example"}),
            ),
            "",
            "",
        ),
    ];
    for (document, code, path) in cases {
        let errors = refuse(document.clone());
        if code.is_empty() {
            continue;
        }
        assert!(
            codes(errors.clone()).contains(&(code.to_owned(), path.to_owned())),
            "{code} {path}: {errors:?}"
        );
    }
    // An unknown field anywhere is refused by the closed shape, never silently dropped.
    let Checked::Invalid(errors) = Catalogue::check(patch(
        &base,
        "/providers/omniroute",
        json!({"base_url": "https://x.example/v1", "secret": "leak"}),
    )) else {
        panic!("accepted an unknown field");
    };
    assert_eq!(errors[0].code, "admin_shape", "{errors:?}");
    // Two connections of the same product are ordinary.
    let Checked::Ok(two) = Catalogue::check(patch_with(
        &base,
        vec![(
            "/providers/omniroute-pro",
            json!({"base_url": "https://other.example/v1"}),
        )],
    )) else {
        panic!("two connections to one product were refused");
    };
    assert_eq!(two.providers.len(), 3);
}

// Given an assignments document naming a chat model for the decision layer, an unknown alias and a
//   dead default role
// When it is checked against the catalogue
// Then the wrong api for the layer, the unknown alias and the unknown role are each refused
#[test]
fn assignments_are_checked_against_the_catalogue_and_the_layers_api() {
    let Checked::Ok(catalogue) = Catalogue::check(proxy_catalogue()) else {
        panic!("refused");
    };
    let document = json!({
        "version": 1,
        "default_agent": "assistant",
        "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5", "variant": "high"}},
        "layers": {"instinct": {"model": "omniroute/openrouter/typesafe/jev-1.14"}}
    });
    let Checked::Ok(assignments) = Assignments::check(document) else {
        panic!("refused");
    };
    assert_eq!(assignments.validate_against(&catalogue), vec![]);
    assert_eq!(
        assignments.materialised(),
        json!({
            "default_agent": "assistant",
            "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5", "variant": "high"}},
            "layers": {"instinct": "omniroute/openrouter/typesafe/jev-1.14"}
        }),
        "a layer with no variant is the runtime's own shorthand",
    );

    let chat_for_decision = json!({
        "default_agent": "assistant",
        "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5"}},
        "layers": {"instinct": {"model": "omniroute/combo/claude-opus-5-5"}}
    });
    let Checked::Ok(assignments) = Assignments::check(chat_for_decision) else {
        panic!("refused");
    };
    assert!(
        codes(assignments.validate_against(&catalogue))
            .contains(&("wrong_api".to_owned(), "/layers/instinct/model".to_owned()))
    );

    let unknown_alias = json!({
        "default_agent": "assistant",
        "agents": {"assistant": {"model": "omniroute/absent"}}
    });
    let Checked::Ok(assignments) = Assignments::check(unknown_alias) else {
        panic!("refused");
    };
    assert!(codes(assignments.validate_against(&catalogue)).contains(&(
        "unknown_model".to_owned(),
        "/agents/assistant/model".to_owned()
    )));

    let dead_role = json!({"default_agent": "coordinateur", "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5"}}});
    let Checked::Ok(assignments) = Assignments::check(dead_role) else {
        panic!("refused");
    };
    assert!(
        codes(assignments.validate())
            .contains(&("unknown_role".to_owned(), "/default_agent".to_owned()))
    );

    let unknown_layer = json!({"agents": {}, "layers": {"telepathy": {"model": "x/y"}}});
    let Checked::Ok(assignments) = Assignments::check(unknown_layer) else {
        panic!("refused");
    };
    assert!(
        codes(assignments.validate())
            .contains(&("unknown_layer".to_owned(), "/layers/telepathy".to_owned()))
    );
    // The default agent may be omitted entirely: the runtime's own fallback applies.
    let Checked::Ok(empty) = Assignments::check(json!({"agents": {}})) else {
        panic!("refused");
    };
    assert_eq!(empty.default_agent, DEFAULT_AGENT);
    assert_eq!(LAYERS.len(), 3);
}

// Given a stored catalogue whose connection carries headers, as a hand-written file states them
// When the document a screen sends omits `headers` (it only ever knows the names), and another
//   document clears them explicitly
// Then the omitted field keeps the stored values, and an explicit empty object clears them
#[test]
fn a_connection_that_omits_its_headers_keeps_the_stored_ones() {
    let stored = json!({
        "providers": {
            "openrouter": {
                "base_url": "https://openrouter.example/v1",
                "headers": {"HTTP-Referer": "https://example.test", "X-Title": "assistant"}
            }
        },
        "models": [{"provider": "openrouter", "model": "vendor/model"}]
    });
    let Checked::Ok(stored) = Catalogue::check(stored) else {
        panic!("refused");
    };
    assert_eq!(
        stored.providers["openrouter"]
            .headers
            .as_ref()
            .unwrap()
            .len(),
        2
    );
    // The screen shows the names only, so its document carries none of them.
    let from_screen = json!({
        "providers": {"openrouter": {"base_url": "https://openrouter.example/v1", "label": "OR"}},
        "models": [{"provider": "openrouter", "model": "vendor/model"}]
    });
    let Checked::Ok(from_screen) = Catalogue::check(from_screen) else {
        panic!("refused");
    };
    let kept = from_screen.clone().with_kept_headers(&stored);
    assert_eq!(
        kept.providers["openrouter"].headers.as_ref().unwrap().len(),
        2,
        "a save that never saw the values keeps them"
    );
    assert_eq!(
        kept.materialised()["providers"]["openrouter"]["headers"]["X-Title"],
        json!("assistant")
    );
    // The screen's own document, unsaved, materialises none: nothing invents a header.
    assert!(
        from_screen.materialised()["providers"]["openrouter"]["headers"].is_null(),
        "an omitted field is not a made-up header"
    );
    // Clearing is explicit.
    let mut cleared = from_screen;
    cleared.providers.get_mut("openrouter").unwrap().headers = Some(BTreeMap::new());
    let cleared = cleared.with_kept_headers(&stored);
    assert!(
        cleared.materialised()["providers"]["openrouter"]["headers"].is_null(),
        "an explicit empty object clears the stored headers"
    );
}

// Given a stored connection with two headers
// When a screen, which never sees a value, keeps one by name, replaces nothing else and adds one
// Then the named one keeps its stored value, the new one is added and the other is dropped; naming a
//   header that is not stored (a renamed connection, say) is refused instead of losing it quietly
#[test]
fn a_connection_keeps_the_stored_headers_it_names() {
    let read = |headers: serde_json::Value| {
        let mut provider = json!({"base_url": "https://openrouter.example/v1"});
        provider
            .as_object_mut()
            .unwrap()
            .extend(headers.as_object().unwrap().clone());
        let Checked::Ok(catalogue) =
            Catalogue::check(json!({"providers": {"openrouter": provider}, "models": []}))
        else {
            panic!("refused");
        };
        catalogue
    };
    let stored = read(json!({"headers": {"X-Keep": "kept-value", "X-Drop": "dropped-value"}}));

    let kept = read(json!({"keep_headers": ["X-Keep"], "headers": {"X-New": "new-value"}}))
        .with_kept_headers(&stored);
    assert_eq!(kept.validate(), vec![]);
    assert_eq!(
        kept.materialised()["providers"]["openrouter"]["headers"],
        json!({"X-Keep": "kept-value", "X-New": "new-value"})
    );
    assert!(
        !serde_json::to_string(&kept)
            .unwrap()
            .contains("keep_headers"),
        "the choice is applied, never stored"
    );

    let only_kept = read(json!({"keep_headers": ["X-Keep"]})).with_kept_headers(&stored);
    assert_eq!(
        only_kept.materialised()["providers"]["openrouter"]["headers"],
        json!({"X-Keep": "kept-value"})
    );

    let unknown = read(json!({"keep_headers": ["X-Gone"]})).with_kept_headers(&stored);
    let errors = unknown.validate();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "unknown_kept_header");
    assert_eq!(errors[0].path, "/providers/openrouter/keep_headers/X-Gone");
}

// Given a connection whose stored headers hold a name twice in two cases, as a hand-written file can
// When it is read, written untouched, or written with a new value under one of those names
// Then it still reads, the untouched write is refused since HTTP sees one header, and the new value
//   replaces both old ones
#[test]
fn header_names_are_one_whatever_their_case() {
    let read = |headers: serde_json::Value| {
        let mut provider = json!({"base_url": "https://openrouter.example/v1"});
        provider
            .as_object_mut()
            .unwrap()
            .extend(headers.as_object().unwrap().clone());
        let Checked::Ok(catalogue) =
            Catalogue::check(json!({"providers": {"openrouter": provider}, "models": []}))
        else {
            panic!("refused");
        };
        catalogue
    };
    let stored = read(json!({"headers": {"X-Auth": "old", "x-auth": "older"}}));

    for untouched in [json!({}), json!({"keep_headers": ["X-Auth", "x-auth"]})] {
        let errors = read(untouched).with_kept_headers(&stored).validate();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, "duplicate_header_name");
    }

    let replaced =
        read(json!({"headers": {"X-AUTH": "new"}, "keep_headers": ["X-Auth", "x-auth"]}))
            .with_kept_headers(&stored);
    assert_eq!(replaced.validate(), vec![]);
    assert_eq!(
        replaced.materialised()["providers"]["openrouter"]["headers"],
        json!({"X-AUTH": "new"})
    );
}

// Given a disabled model and a catalogue where its provider is off
// When a role names it
// Then the assignment is refused: a role never runs on something switched off
#[test]
fn a_role_never_names_a_disabled_model() {
    let Checked::Ok(catalogue) = Catalogue::check(json!({
        "providers": {"p": {"base_url": "https://p.example/v1"}},
        "models": [{"provider": "p", "model": "m", "enabled": false}]
    })) else {
        panic!("refused");
    };
    let Checked::Ok(assignments) = Assignments::check(json!({
        "agents": {"assistant": {"model": "p/m"}}
    })) else {
        panic!("refused");
    };
    assert!(codes(assignments.validate_against(&catalogue)).contains(&(
        "unknown_model".to_owned(),
        "/agents/assistant/model".to_owned()
    )));
}

/// `document` with `pointer` replaced by `value`.
fn patch(
    document: &serde_json::Value,
    pointer: &str,
    value: serde_json::Value,
) -> serde_json::Value {
    patch_with(document, vec![(pointer, value)])
}

fn patch_with(
    document: &serde_json::Value,
    changes: Vec<(&str, serde_json::Value)>,
) -> serde_json::Value {
    let mut document = document.clone();
    for (pointer, value) in changes {
        let mut target = &mut document;
        let parts: Vec<&str> = pointer.trim_start_matches('/').split('/').collect();
        for part in &parts[..parts.len() - 1] {
            target = match part.parse::<usize>() {
                Ok(index) if target.is_array() => &mut target[index],
                _ => &mut target[*part],
            };
        }
        let last = parts[parts.len() - 1];
        match last.parse::<usize>() {
            Ok(index) if target.is_array() => target[index] = value,
            _ => target[last] = value,
        }
    }
    document
}

// Given connections stating `proxy`, an OmniRoute catalogue format, or neither
// When the catalogue is checked and materialised
// Then a legacy document without the flag still parses, the flag or the format marks a proxy, and
//   the flag never reaches the runtime's file
#[test]
fn the_proxy_flag_is_additive_and_never_materialised() {
    let Checked::Ok(catalogue) = Catalogue::check(json!({
        "providers": {
            "plain": {"base_url": "http://plain/v1"},
            "flagged": {"base_url": "http://flagged/v1", "proxy": true},
            "format": {"base_url": "http://format/v1", "catalog_format": "omniroute"}
        },
        "models": []
    })) else {
        panic!("refused");
    };
    let proxies: Vec<_> = catalogue
        .providers
        .iter()
        .map(|(id, provider)| (id.as_str(), provider.is_proxy()))
        .collect();
    assert_eq!(
        proxies,
        [("flagged", true), ("format", true), ("plain", false)]
    );
    assert!(
        catalogue.materialised()["providers"]["flagged"]
            .get("proxy")
            .is_none(),
        "the proxy flag is the host's own and never reaches the runtime file"
    );
    let stored = serde_json::to_value(&catalogue).unwrap();
    assert_eq!(stored["providers"]["flagged"]["proxy"], json!(true));
    assert!(
        stored["providers"]["plain"].get("proxy").is_none(),
        "a connection that is not a proxy keeps its stored document as it was"
    );
}

#[test]
fn a_model_alias_is_the_gateway_then_the_verbatim_id() {
    let model = Model {
        provider: "omniroute".into(),
        model: "combo/deepseek-v4-flash".into(),
        ..Model::default()
    };
    assert_eq!(model.alias(), "omniroute/combo/deepseek-v4-flash");
    let provider = Provider {
        base_url: "https://omniroute.example/v1".into(),
        catalog_format: Some(CatalogFormat::Omniroute),
        ..Provider::default()
    };
    assert!(
        provider.enabled,
        "a connection is on unless it is switched off"
    );
    assert_eq!(provider.connect_timeout_ms, 5_000);
}

// Given a model with no declared variants, on a connection whose catalogue reports effort tiers
// When it names a default variant
// Then it is accepted, as the runtime accepts it: the tiers are discovered from the connection, and
//   an import that refused it would leave a working home's files unimported
#[test]
fn a_default_variant_discovered_from_the_connection_is_accepted() {
    let mut document = proxy_catalogue();
    document["models"][1] = json!({"provider": "omniroute", "model": "combo/gpt-6-astra",
                                   "supports_tools": true, "default_variant": "high"});
    assert_eq!(codes(refuse(document)), vec![]);
}

// Given a runtime catalogue file that states one model cannot call tools (`supports_tools: false`)
// When it is imported and the stored document is materialised again
// Then reading the materialised file gives the same catalogue: a home in sync before the
//   capability could be left unknown stays in sync after (observed 2026-12-21 on a copy of the
//   dev home: an explicit false was dropped, so every save-free start reported unsynced files)
#[test]
fn an_explicit_no_tools_survives_import_and_materialisation() {
    let file = json!({
        "providers": {"omniroute": {
            "api_key_env": "ASSISTANT_OMNIROUTE_KEY",
            "base_url": "https://omniroute.example.test/v1",
            "catalog_format": "omniroute"
        }},
        "models": {
            "omniroute/openrouter/typesafe/jev-1.14": {
                "api": "systemone", "context_window": 64000, "max_output_tokens": 2048,
                "model": "openrouter/typesafe/jev-1.14", "provider": "omniroute",
                "supports_parallel_tool_calls": false, "supports_tools": false
            },
            "omniroute/combo/claude-opus-5-5": {
                "context_window": 1000000, "max_output_tokens": 128000,
                "model": "combo/claude-opus-5-5", "provider": "omniroute", "supports_tools": true
            }
        }
    });
    let imported = Catalogue::from_runtime_file(file).accepted().unwrap();
    let again = Catalogue::from_runtime_file(imported.materialised())
        .accepted()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::to_value(&imported).unwrap()
    );
    assert_eq!(
        imported.materialised()["models"]["omniroute/openrouter/typesafe/jev-1.14"]["supports_tools"],
        json!(false)
    );
}
