//! The modes an agent announces, and which of them asks for nothing.

use serde_json::Value;

/// Exact ids of the modes that ask for nothing: `nav acp`'s `bypass` option, Claude Code's
/// `bypassPermissions`, and Codex's full access as `@agentclientprotocol/codex-acp`
/// (`agent-full-access`) and `zed-industries/codex-acp` (`full-access`) name it.
const BYPASS: [&str; 4] = [
    "bypass",
    "bypassPermissions",
    "agent-full-access",
    "full-access",
];

const MAX_CHOICES: usize = 64;
const MAX_ID_BYTES: usize = 200;

/// One mode that can be asked for.
pub(super) struct Choice {
    pub id: String,
    /// The config option and value that select it; a session mode (`session/set_mode`) otherwise.
    pub option: Option<(String, String)>,
}

/// What the session last said of its modes.
#[derive(Default)]
pub(super) struct Modes {
    modes: Value,
    options: Value,
    /// Updates of the agent that told its mode.
    pub updates: u64,
}

impl Modes {
    /// From the answer to `session/new`, or to `session/set_config_option`.
    pub fn read(&mut self, result: &Value) {
        if result["modes"].is_object() {
            self.modes = result["modes"].clone();
        }
        if result["configOptions"].is_array() {
            self.options = result["configOptions"].clone();
        }
    }

    /// From a `session/update`.
    pub fn update(&mut self, update: &Value) {
        let told = match update["sessionUpdate"].as_str() {
            Some("current_mode_update") => {
                self.set_current(&update["currentModeId"]);
                update["currentModeId"].is_string()
            }
            // One about the model, say, tells nothing of the mode.
            Some("config_option_update") => {
                self.read(update);
                list(&update["configOptions"]).any(|o| o["category"] == "mode")
            }
            _ => false,
        };
        self.updates += u64::from(told);
    }

    pub fn set_current(&mut self, id: &Value) {
        if self.modes.is_object() {
            self.modes["currentModeId"] = id.clone();
        }
        // An agent with config options may still tell its mode the older way.
        for option in self.options.as_array_mut().into_iter().flatten() {
            if option["category"] == "mode"
                && option["id"] != "bypass"
                && id
                    .as_str()
                    .is_some_and(|id| values(option).any(|v| v == id))
            {
                option["currentValue"] = id.clone();
            }
        }
    }

    /// Whether `choice` is what the session is in.
    pub fn is(&self, choice: &Choice) -> bool {
        match &choice.option {
            Some((config, value)) => self
                .options()
                .any(|o| o["id"] == config.as_str() && o["currentValue"] == value.as_str()),
            None => self.modes["currentModeId"] == choice.id.as_str(),
        }
    }

    /// The config options that are about modes.
    fn options(&self) -> impl Iterator<Item = &Value> {
        list(&self.options).filter(|o| o["category"] == "mode" && o["type"] == "select")
    }

    pub fn choices(&self) -> Vec<Choice> {
        let mut choices: Vec<Choice> = Vec::new();
        // nav's bypass is a switch of its own, not one value of a list of modes.
        if self
            .options()
            .any(|o| o["id"] == "bypass" && values(o).any(|v| v == "on"))
        {
            choices.push(Choice {
                id: "bypass".into(),
                option: Some(("bypass".into(), "on".into())),
            });
        }
        // Config options that offer modes replace `modes`, which is then ignored.
        let older = !self.options().any(|o| o["id"] != "bypass");
        let modes = list(&self.modes["availableModes"])
            .filter(|_| older)
            .filter_map(|m| m["id"].as_str())
            .map(|id| (id, None));
        let options = self
            .options()
            .filter(|o| o["id"] != "bypass")
            .filter_map(|o| Some((o["id"].as_str()?, o)))
            .flat_map(|(config, o)| values(o).map(move |v| (v, Some(config))));
        let short = |(id, _): &(&str, _)| id.len() <= MAX_ID_BYTES;
        for (id, config) in options.chain(modes).filter(short).take(MAX_CHOICES) {
            if choices.iter().all(|c| c.id != id) {
                choices.push(Choice {
                    id: id.into(),
                    option: config.map(|config| (config.into(), id.into())),
                });
            }
        }
        choices
    }

    pub fn current(&self) -> Option<String> {
        if self
            .options()
            .any(|o| o["id"] == "bypass" && o["currentValue"] == "on")
        {
            return Some("bypass".into());
        }
        self.options()
            .find(|o| o["id"] != "bypass")
            .and_then(|o| o["currentValue"].as_str())
            .or_else(|| self.modes["currentModeId"].as_str())
            .filter(|id| id.len() <= MAX_ID_BYTES)
            .map(str::to_owned)
    }
}

pub(super) fn is_bypass(id: &str) -> bool {
    BYPASS.contains(&id)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// The values of a select option, listed flat or in groups.
fn values(option: &Value) -> impl Iterator<Item = &str> {
    list(&option["options"]).flat_map(|entry| {
        let grouped = list(&entry["options"]).filter_map(|v| v["value"].as_str());
        entry["value"].as_str().into_iter().chain(grouped)
    })
}
