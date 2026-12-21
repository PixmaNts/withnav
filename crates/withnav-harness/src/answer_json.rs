//! The JSON object a model answered with, out of the shapes models actually write around it: the
//! bare object, a code fence, or prose before or after. Shared by every caller that asks a model
//! for a JSON-only answer (the editor's remark model, the goal completion check, the parallel
//! permission review, the root watchdog reviewer), so they all accept the same shapes.

/// Every answer-shaped object of `raw`, in order: the whole answer alone when it is one JSON
/// object, otherwise each balanced object for which `is_answer` holds. A caller that wants the
/// final answer takes the last one, so an explanatory example earlier in the text never wins
/// over it; a caller that compares them all keeps a quoted example from deciding alone.
pub fn answer_objects(raw: &str, is_answer: impl Fn(&serde_json::Value) -> bool) -> Vec<&str> {
    let trimmed = raw.trim();
    // Direct hit first.
    if trimmed.starts_with('{') && serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
        return vec![trimmed];
    }
    let bytes = trimmed.as_bytes();
    let mut start = 0;
    let mut objects = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if depth == 0 && b != b'{' {
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let object = &trimmed[start..=i];
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(object)
                        && is_answer(&value)
                    {
                        objects.push(object);
                    }
                }
            }
            _ => {}
        }
    }
    objects
}

#[cfg(test)]
mod tests {
    use super::answer_objects;

    #[test]
    fn every_answer_shaped_object_in_order() {
        let any = |_: &serde_json::Value| true;
        assert_eq!(answer_objects(" {\"a\":1} ", any), ["{\"a\":1}"]);
        assert_eq!(
            answer_objects("x {\"a\":\"}\"} y ```json\n{\"b\":{\"c\":2}}\n```", any),
            ["{\"a\":\"}\"}", "{\"b\":{\"c\":2}}"]
        );
        let decision = |v: &serde_json::Value| v.get("decision").is_some();
        assert_eq!(
            answer_objects("{\"other\":1} then {\"decision\":\"stop\"}", decision),
            ["{\"decision\":\"stop\"}"]
        );
        assert!(answer_objects("no json", any).is_empty());
    }
}
