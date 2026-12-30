//! What the administration documents accept and refuse: a proxy connection, an opaque model id with
//! slashes, variant rules, header values, and the role assignments that name the models.

use serde_json::json;

use crate::admin::assignments::{Assignments, DEFAULT_AGENT, LAYERS};
use crate::admin::{Api, CatalogFormat, Catalogue, Model, Provider};

fn proxy_catalogue() -> serde_json::Value {
    json!({
        "version": 1,
        "providers": {
            "omniroute": {
                "base_url": "https://omniroute.example/v1",
                "api_key_env": "BOSCO_OMNIROUTE_KEY",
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

fn catalogue(document: serde_json::Value) -> Catalogue {
    serde_json::from_value(document).unwrap()
}

fn assignments(document: serde_json::Value) -> Assignments {
    serde_json::from_value(document).unwrap()
}

/// Every diagnostic a document earns.
fn refuse(document: serde_json::Value) -> Vec<crate::api::web::Diagnostic> {
    catalogue(document).validate()
}

fn codes(errors: Vec<crate::api::web::Diagnostic>) -> Vec<(String, String)> {
    errors
        .into_iter()
        .map(|error| (error.code, error.path))
        .collect()
}

// Given a catalogue naming a proxy connection, an id with slashes, a decision model and a disabled
//   local connection
// When it is checked
// Then it is accepted and the enabled aliases are exactly the proxy's
#[test]
fn a_proxy_catalogue_is_accepted_with_only_the_enabled_aliases() {
    let catalogue = catalogue(proxy_catalogue());
    assert_eq!(catalogue.validate(), vec![]);
    assert_eq!(
        catalogue.enabled_aliases(),
        [
            "omniroute/combo/claude-opus-5-5",
            "omniroute/openrouter/typesafe/jev-1.14"
        ]
        .map(str::to_owned)
        .into()
    );
    assert!(catalogue.usable_as("omniroute/openrouter/typesafe/jev-1.14", Api::SystemOne));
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
    ];
    for (document, code, path) in cases {
        let errors = refuse(document);
        assert!(
            codes(errors.clone()).contains(&(code.to_owned(), path.to_owned())),
            "{code} {path}: {errors:?}"
        );
    }
    // Two connections of the same product are ordinary.
    let two = patch_with(
        &base,
        vec![(
            "/providers/omniroute-pro",
            json!({"base_url": "https://other.example/v1"}),
        )],
    );
    assert_eq!(codes(refuse(two)), vec![]);
}

// Given an assignments document naming a chat model for the decision layer, an unknown alias and a
//   dead default role
// When it is checked against the catalogue
// Then the wrong api for the layer, the unknown alias and the unknown role are each refused
#[test]
fn assignments_are_checked_against_the_catalogue_and_the_layers_api() {
    let catalogue = catalogue(proxy_catalogue());
    let valid = assignments(json!({
        "default_agent": "bosco",
        "agents": {"bosco": {"model": "omniroute/combo/claude-opus-5-5", "variant": "high"}},
        "layers": {"instinct": "omniroute/openrouter/typesafe/jev-1.14"},
        "tui": {"theme": "dark"}
    }));
    assert_eq!(valid.validate_against(&catalogue), vec![]);
    assert_eq!(
        valid.layers["instinct"].model, "omniroute/openrouter/typesafe/jev-1.14",
        "the runtime's shorthand, the alias alone, is read"
    );
    let refused = |document: serde_json::Value, code: &str, path: &str| {
        let errors = assignments(document).validate_against(&catalogue);
        assert!(
            codes(errors.clone()).contains(&(code.to_owned(), path.to_owned())),
            "{code} {path}: {errors:?}"
        );
    };
    refused(
        json!({
            "agents": {"bosco": {"model": "omniroute/combo/claude-opus-5-5"}},
            "layers": {"instinct": {"model": "omniroute/combo/claude-opus-5-5"}}
        }),
        "wrong_api",
        "/layers/instinct/model",
    );
    refused(
        json!({"agents": {"bosco": {"model": "omniroute/absent"}}}),
        "unknown_model",
        "/agents/bosco/model",
    );
    refused(
        json!({"default_agent": "coordinateur", "agents": {"bosco": {"model": "omniroute/combo/claude-opus-5-5"}}}),
        "unknown_role",
        "/default_agent",
    );
    refused(
        json!({"layers": {"telepathy": {"model": "x/y"}}}),
        "unknown_layer",
        "/layers/telepathy",
    );
    // The default agent may be omitted entirely: the runtime's own fallback applies.
    assert_eq!(assignments(json!({})).default_agent, DEFAULT_AGENT);
    assert_eq!(LAYERS.len(), 3);
}

/// A catalogue of one connection, `openrouter`, with these headers.
fn with_headers(headers: serde_json::Value) -> Catalogue {
    catalogue(json!({
        "providers": {"openrouter": {"base_url": "https://openrouter.example/v1", "headers": headers}},
        "models": []
    }))
}

// Given a stored connection with two headers
// When the page, which never sees a value, keeps one by name, drops the other and adds one
// Then the kept one takes its stored value; a name with no stored value (a renamed connection, say)
//   is refused instead of being lost quietly
#[test]
fn a_header_without_a_value_keeps_the_stored_one() {
    let mut stored = with_headers(json!({"X-Keep": "kept-value", "X-Drop": "dropped-value"}));
    let mut written = with_headers(json!({"X-Keep": null, "X-New": "new-value"}));
    written.keep_headers(&stored);
    assert_eq!(written.validate(), vec![]);
    assert_eq!(
        written,
        with_headers(json!({"X-Keep": "kept-value", "X-New": "new-value"}))
    );

    let mut unknown = with_headers(json!({"X-Gone": null}));
    unknown.keep_headers(&stored);
    let errors = unknown.validate();
    assert_eq!(
        codes(errors),
        [(
            "unknown_kept_header".to_owned(),
            "/providers/openrouter/headers/X-Gone".to_owned()
        )]
    );

    stored.redact_headers();
    let shown = serde_json::to_string(&stored).unwrap();
    assert!(
        shown.contains("X-Keep") && !shown.contains("value"),
        "{shown}"
    );
}

// Given a header stated twice in two cases
// When the catalogue is checked
// Then it is refused: HTTP sees one header
#[test]
fn header_names_are_one_whatever_their_case() {
    let errors = with_headers(json!({"X-Auth": "old", "x-auth": "older"})).validate();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "duplicate_header_name");
}

// Given a disabled model and a catalogue where its provider is off
// When a role names it
// Then the assignment is refused: a role never runs on something switched off
#[test]
fn a_role_never_names_a_disabled_model() {
    let catalogue = catalogue(json!({
        "providers": {"p": {"base_url": "https://p.example/v1"}},
        "models": [{"provider": "p", "model": "m", "enabled": false}]
    }));
    let assignments = assignments(json!({"agents": {"bosco": {"model": "p/m"}}}));
    assert!(
        codes(assignments.validate_against(&catalogue))
            .contains(&("unknown_model".to_owned(), "/agents/bosco/model".to_owned()))
    );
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
// When the catalogue is read
// Then the flag or the format marks a proxy
#[test]
fn a_flag_or_the_omniroute_format_marks_a_proxy() {
    let catalogue = catalogue(json!({
        "providers": {
            "plain": {"base_url": "http://plain/v1"},
            "flagged": {"base_url": "http://flagged/v1", "proxy": true},
            "format": {"base_url": "http://format/v1", "catalog_format": "omniroute"}
        },
        "models": []
    }));
    let proxies: Vec<_> = catalogue
        .providers
        .iter()
        .map(|(id, provider)| (id.as_str(), provider.is_proxy()))
        .collect();
    assert_eq!(
        proxies,
        [("flagged", true), ("format", true), ("plain", false)]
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
// Then it is accepted, as the runtime accepts it: the tiers are discovered from the connection
#[test]
fn a_default_variant_discovered_from_the_connection_is_accepted() {
    let mut document = proxy_catalogue();
    document["models"][1] = json!({"provider": "omniroute", "model": "combo/gpt-6-astra",
                                   "supports_tools": true, "default_variant": "high"});
    assert_eq!(codes(refuse(document)), vec![]);
}
