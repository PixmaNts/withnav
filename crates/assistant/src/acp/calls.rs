//! The unfinished tool calls of a turn. A permission request names one and may carry nothing but
//! its id (the content came in an earlier `tool_call`), so what was shown of each is kept here.

use serde_json::{Map, Value};

/// Unfinished calls kept at once.
const MAX_CALLS: usize = 32;
/// Serialized bytes kept of one call, and of its id.
const MAX_CALL_BYTES: usize = 64 * 1024;
const MAX_ID_BYTES: usize = 200;
/// The fields of an update that say what the call does.
const SHOWN: [&str; 5] = ["title", "kind", "rawInput", "content", "locations"];

#[derive(Default, Clone)]
struct Call {
    fields: Map<String, Value>,
    /// Something was too big to keep.
    cut: bool,
}

impl Call {
    fn set(&mut self, key: &str, value: &Value) {
        if value.is_null() {
            return;
        }
        self.fields.remove(key);
        let size = |value: &Value| value.to_string().len();
        let held: usize = self.fields.values().map(size).sum();
        if held + size(value) > MAX_CALL_BYTES {
            self.cut = true;
        } else {
            self.fields.insert(key.into(), value.clone());
        }
    }
}

#[derive(Default)]
pub(super) struct Calls {
    open: Vec<(String, Call)>,
    /// A call was left out for lack of room: an unknown one may be only partly shown.
    full: bool,
}

impl Calls {
    fn position(&self, id: &Value) -> Option<usize> {
        let id = id.as_str()?;
        self.open.iter().position(|(held, _)| held == id)
    }

    /// Takes a `tool_call` or `tool_call_update`.
    pub fn update(&mut self, update: &Value) {
        let index = self.position(&update["toolCallId"]);
        if matches!(update["status"].as_str(), Some("completed" | "failed")) {
            if let Some(index) = index {
                self.open.swap_remove(index);
            }
            return;
        }
        let index = match (index, update["toolCallId"].as_str()) {
            (Some(index), _) => index,
            (None, Some(id)) if self.open.len() < MAX_CALLS && id.len() <= MAX_ID_BYTES => {
                self.open.push((id.into(), Call::default()));
                self.open.len() - 1
            }
            _ => {
                self.full = true;
                return;
            }
        };
        for key in SHOWN {
            self.open[index].1.set(key, &update[key]);
        }
    }

    /// The call of a permission request laid over what is held of it, and whether that falls
    /// short of the whole call.
    pub fn whole(&self, request: &Value) -> (Value, bool) {
        let held = self.position(&request["toolCallId"]);
        let mut call = held.map_or_else(Call::default, |index| self.open[index].1.clone());
        for (key, value) in request.as_object().into_iter().flatten() {
            call.set(key, value);
        }
        let shown = SHOWN.iter().any(|key| call.fields.contains_key(*key));
        let incomplete = call.cut || !shown || (held.is_none() && self.full);
        (Value::Object(call.fields), incomplete)
    }
}
