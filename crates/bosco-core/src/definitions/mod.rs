//! Definition envelope normalization, not workflow or expression validation.

pub mod blocks;
pub(crate) mod declarations;
pub(crate) mod expressions;
pub mod origin;
pub mod references;
pub mod rights;
pub(crate) mod schema_validation;
pub(crate) mod scope;
pub(crate) mod shape;
pub mod source;
pub mod validator;
pub mod workflow;

use crate::canonical::{self, Canonical};
use serde_json::Value;

pub const DEFAULT_DECISION_MODEL: &str = "omniroute/openrouter/typesafe/jev-1.14";

#[derive(Debug)]
pub enum Error {
    Json(serde_json::Error),
    Invalid(&'static str),
}

/// Write into each `decide` step of the workflow `definition` the model `model_of` gives for the
/// one it names now. A definition that does not read is left as it is: it is refused anyway.
pub fn set_decide_models(definition: &mut Value, model_of: impl Fn(&str) -> Option<String>) {
    let Ok(workflow) = workflow::Workflow::read(definition) else {
        return;
    };
    for (path, step) in blocks::located(&workflow.steps, "/steps") {
        if let workflow::StepKind::Decide(decide) = &step.kind
            && let Some(model) = model_of(&decide.model)
            && let Some(step) = definition.pointer_mut(&path)
        {
            step["model"] = model.into();
        }
    }
}

/// Parse the envelope and fill the known workflow mode default before hashing.
/// The returned value is the input to future schema, lexical-scope and N0 validation.
/// Other language defaults must be added when their schemas are defined; this function
/// does not establish that a definition is valid or safe to execute.
pub fn parse(bytes: &[u8]) -> Result<(Value, Canonical), Error> {
    parse_deciding_on(bytes, DEFAULT_DECISION_MODEL)
}

/// [`parse`], with `decision_model` filled into every `decide` step that names no model. A
/// proposal is parsed this way with the owner's configured decision model, so the model becomes
/// part of the canonical version the owner approves; a stored version already names its models
/// and parses the same with any default.
pub fn parse_deciding_on(bytes: &[u8], decision_model: &str) -> Result<(Value, Canonical), Error> {
    let mut value = canonical::parse(bytes).map_err(Error::Json)?;
    fn integers_only(value: &Value) -> bool {
        match value {
            Value::Number(number) => number.is_i64() || number.is_u64(),
            Value::Array(items) => items.iter().all(integers_only),
            Value::Object(items) => items.values().all(integers_only),
            _ => true,
        }
    }
    if !integers_only(&value) {
        return Err(Error::Invalid("definition numbers must be integers"));
    }
    let object = value
        .as_object_mut()
        .ok_or(Error::Invalid("definition must be an object"))?;
    if object.get("lang").and_then(Value::as_u64) != Some(1) {
        return Err(Error::Invalid("unsupported definition language"));
    }
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid("missing definition kind"))?;
    let is_workflow = kind == "workflow";
    if object
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(Error::Invalid("missing definition id"));
    }
    if is_workflow {
        object
            .entry("mode")
            .or_insert_with(|| Value::String("parallel".into()));
        set_decide_models(&mut value, |model| {
            model.is_empty().then(|| decision_model.to_owned())
        });
    }
    let canonical = canonical::encode(&value).map_err(Error::Json)?;
    Ok((value, canonical))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_canonical_hash_equivalence() {
        let a = br#"{"lang":1,"kind":"workflow","id":"a","steps":[{"id":"s","prompt":"a"}]}"#;
        let b = br#"{"steps":[{"prompt":"a","id":"s"}],"id":"a","mode":"parallel","kind":"workflow","lang":1}"#;
        assert_eq!(parse(a).unwrap().1, parse(b).unwrap().1);
        let changed = br#"{"lang":1,"kind":"workflow","id":"a","steps":[{"id":"s","prompt":"b"}]}"#;
        assert_ne!(parse(a).unwrap().1.sha256, parse(changed).unwrap().1.sha256);
        let queued = br#"{"lang":1,"kind":"workflow","id":"a","mode":"queued","steps":[{"id":"s","prompt":"a"}]}"#;
        assert_ne!(parse(a).unwrap().1.sha256, parse(queued).unwrap().1.sha256);
        let reordered = br#"{"lang":1,"kind":"workflow","id":"a","steps":[{"id":"s"},{"id":"t"}]}"#;
        let reverse = br#"{"lang":1,"kind":"workflow","id":"a","steps":[{"id":"t"},{"id":"s"}]}"#;
        assert_ne!(
            parse(reordered).unwrap().1.sha256,
            parse(reverse).unwrap().1.sha256
        );
    }

    #[test]
    fn an_event_only_definition_without_callable_keeps_its_canonical_bytes_and_hash() {
        let input = br#"{"lang":1,"kind":"workflow","id":"matin","persona":"budget","mode":"parallel","sensitivity":"private","inputs":[],"subscribe":[{"event":"demo.reading@1"}],"limits":{"allowance_s":60},"outputs":{"morning":{"type":"boolean"}},"steps":[{"id":"morning_check","output":{"morning":"dates.hour(now) < 12"}}]}"#;
        let (value, canonical) = parse(input).unwrap();
        assert!(
            value.get("callable").is_none(),
            "parsing must add no callable contract"
        );
        assert_eq!(
            String::from_utf8(canonical.bytes).unwrap(),
            r#"{"id":"matin","inputs":[],"kind":"workflow","lang":1,"limits":{"allowance_s":60},"mode":"parallel","outputs":{"morning":{"type":"boolean"}},"persona":"budget","sensitivity":"private","steps":[{"id":"morning_check","output":{"morning":"dates.hour(now) < 12"}}],"subscribe":[{"event":"demo.reading@1"}]}"#
        );
        let hex: String = canonical
            .sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            hex,
            "b07dc267d8dad58caedd526744506d84a24c3172342f9c9b5fb1b75708d53f52"
        );
    }

    // Given a definition whose tool step declares structured fields, as versions approved before
    //   text answers and native tools were accepted do
    // When it is parsed
    // Then its canonical bytes and hash are the ones its approval was bound to
    #[test]
    fn a_tool_step_with_structured_fields_keeps_its_canonical_bytes_and_hash() {
        let input = br#"{"lang":1,"kind":"workflow","id":"stock","persona":"budget","mode":"parallel","sensitivity":"private","inputs":[],"subscribe":[{"event":"owner.note@1"}],"limits":{"allowance_s":60},"outputs":{"label":{"type":"string"}},"steps":[{"id":"stock","tool":{"server":"catalogue","name":"stock","arguments":{"item":"event.payload.text"},"result":{"label":{"type":"string"}}}},{"id":"say","output":{"label":"stock.label"}}]}"#;
        let (_, canonical) = parse(input).unwrap();
        assert_eq!(
            String::from_utf8(canonical.bytes).unwrap(),
            r#"{"id":"stock","inputs":[],"kind":"workflow","lang":1,"limits":{"allowance_s":60},"mode":"parallel","outputs":{"label":{"type":"string"}},"persona":"budget","sensitivity":"private","steps":[{"id":"stock","tool":{"arguments":{"item":"event.payload.text"},"name":"stock","result":{"label":{"type":"string"}},"server":"catalogue"}},{"id":"say","output":{"label":"stock.label"}}],"subscribe":[{"event":"owner.note@1"}]}"#
        );
        let hex: String = canonical
            .sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            hex,
            "453f84f2feebbc6800628b86dd9eec448254b5945f6272b79cab9c2c4416d4db"
        );
    }

    // Given decide steps inside the arms of an `ask` and of a `find_tasks` step
    // When the definition is parsed for a proposal
    // Then each takes the decision model, wherever it stands
    #[test]
    fn every_decide_step_takes_the_decision_model_in_any_arm() {
        let decide = |id: &str| {
            format!(r#"{{"id":"{id}","decide":{{"question":"?","answers":{{"unsure":[]}}}}}}"#)
        };
        let input = format!(
            r#"{{"lang":1,"kind":"workflow","id":"w","persona":"p","sensitivity":"private","inputs":[],"subscribe":[],"limits":{{"allowance_s":1}},"outputs":{{}},"steps":[
                {{"id":"a","ask":{{"context":"1","options":["y"],"on_answer":{{"y":[{}]}},"on_refused":[{}]}}}},
                {{"id":"f","find_tasks":{{"category":"'c'","none":[{}],"one":[{}],"several":[{}]}}}}]}}"#,
            decide("chosen"),
            decide("refused"),
            decide("none"),
            decide("one"),
            decide("several"),
        );
        let (value, _) = parse_deciding_on(input.as_bytes(), "local/judge").unwrap();
        assert_eq!(
            value
                .to_string()
                .matches(r#""model":"local/judge""#)
                .count(),
            5
        );
    }

    #[test]
    fn definition_duplicate_keys_and_fractional_numbers_rejected() {
        for input in [
            br#"{"lang":1,"kind":"workflow","id":"a","id":"b"}"#.as_slice(),
            br#"{"lang":1,"kind":"workflow","id":"a","steps":[{"x":1,"x":2}]}"#,
            br#"{"lang":1,"kind":"workflow","id":"a","limit":1.5}"#,
            br#"{"lang":2,"kind":"workflow","id":"a"}"#,
            br#"{"lang":1,"kind":"workflow"}"#,
        ] {
            assert!(parse(input).is_err(), "{}", String::from_utf8_lossy(input));
        }
    }
}
