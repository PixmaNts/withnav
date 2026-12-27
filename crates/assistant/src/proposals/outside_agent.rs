//! An outside agent to declare, as `acp_agent_propose` prepares it: declared as the
//! Administration page declares it, tried and corrected by the owner first if he likes.

use std::collections::BTreeMap;
use std::path::Path;

use assistant_core::display::visible;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Change as Accepted, Content, Line, Prepared, Refused, Sheet};
use crate::acp_agents::{
    Agents, Asked, BYPASS, Declared, NotSaved, check_start, check_words, valid_id,
};
use crate::administration::Administration;
use crate::connections::{looks_like_token, named_secret};

const CHANGED: &str = "Les agents ont changé depuis cette proposition : demandez-en une nouvelle.";
const TYPE_IT: &str = "Refusé : un jeton ou un mot de passe ne passe jamais par la conversation, \
    ni dans la commande. Le propriétaire l’enregistre dans Administration › Secrets, et la \
    proposition le désigne : env {\"NOM_DE_VARIABLE\": \"{secret:nom}\"}. S’il l’a collé dans la \
    conversation, dites-lui de le renouveler.";

#[derive(Serialize, Deserialize)]
pub(crate) struct Change {
    agent: Asked,
    /// The declaration of that id as it was: what accepting replaces.
    former: Option<Declared>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    id: String,
    name: Option<String>,
    command: Vec<String>,
    folder: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
    mode: Option<String>,
    replaces: Option<String>,
}

pub(crate) fn prepare(config_dir: &Path, args: Value) -> Result<Prepared, Refused> {
    let invalid = |why: &str| ("invalid_arguments", why.to_owned());
    // No refusal repeats what was sent, so the parser's words are dropped.
    let args: Args = serde_json::from_value(args).map_err(|_| {
        invalid("acp_agent_propose takes id, command (a list of arguments), folder, and optionally name, env, mode and replaces")
    })?;
    let token = || ("token_in_arguments", TYPE_IT.to_owned());
    if !valid_id(&args.id) {
        return Err(invalid("id matches [a-z0-9_-]{1,24}"));
    }
    if looks_like_token(&args.id) {
        return Err(token());
    }
    let name = args.name.unwrap_or_else(|| args.id.clone());
    let mode = args.mode.unwrap_or_else(|| BYPASS.to_owned());
    // A model never proposes reading a variable of Bosco's own environment: secrets only.
    let secret = |value: &str| value.starts_with("{secret:") && named_secret(value).is_some();
    if !args.env.values().all(|value| secret(value)) {
        return Err(token());
    }
    check_start(&args.command, &args.folder, &args.env)
        .and_then(|()| check_words(&name, &mode))
        .map_err(|code| match code {
            "token" | "env_value" | "reference_in_command" => token(),
            "program" => invalid("the program is an absolute path, or a name found in PATH"),
            "folder" => invalid("folder is an absolute path"),
            "loader_name" => invalid("a variable that changes how a program is loaded is refused"),
            _ => invalid("command, name, env or mode is empty or too long"),
        })?;
    let former = Agents::read(config_dir)
        .map_err(|why| ("unavailable", why))?
        .1
        .agents
        .into_iter()
        .find(|agent| agent.id == args.id);
    // Each argument on its own line, nothing invisible: what the process would get.
    let command: Vec<String> = args.command.iter().map(|a| visible(a)).collect();
    let env: Vec<String> = args.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mut lines = vec![
        Line::new("Identifiant", args.id.clone()),
        Line::new("Nom", visible(&name)),
        Line::new("Commande", command.join("\n")),
        Line::new("Dossier", visible(&args.folder)),
    ];
    if !env.is_empty() {
        lines.push(Line::new("Variables", env.join("\n")));
    }
    let said = match mode.as_str() {
        BYPASS => "Bypass : il agit sans demander",
        "own" => "Son propre mode",
        other => other,
    };
    lines.push(Line::new("Mode", visible(said)));
    let (id, label) = match former {
        Some(_) => ("replace", "Remplacer l’agent déclaré"),
        None => ("accept", "Enregistrer"),
    };
    let agent = Asked {
        id: args.id.clone(),
        name,
        command: args.command,
        folder: args.folder,
        env: args.env,
        mode: Some(mode),
        enabled: None,
    };
    let sheet = Sheet {
        lines,
        choices: vec![super::Choice::new(id, label)],
        link: Some("#administration/acp".to_owned()),
        edit: Some(json!(agent)),
        ..Sheet::default()
    };
    Ok(Prepared {
        kind: "outside_agent",
        target: Some(args.id.clone()),
        summary: format!("Agent extérieur « {} »", args.id),
        replaces: args.replaces,
        content: Content {
            sheet,
            change: Accepted::OutsideAgent(Change { agent, former }),
        },
    })
}

impl Change {
    /// Whether the declaration of its id is still the one shown.
    fn current(&self, agents: &Agents) -> bool {
        let now = agents.agents.iter().find(|a| a.id == self.agent.id);
        now == self.former.as_ref()
    }

    pub(super) fn blocked(&self, config_dir: &Path) -> Option<String> {
        match Agents::read(config_dir) {
            Err(why) => Some(why),
            Ok((_, agents)) => (!self.current(&agents)).then(|| CHANGED.to_owned()),
        }
    }

    pub(super) async fn apply(
        self,
        admin: &Administration,
        replace: bool,
        edited: Option<Value>,
    ) -> Result<(), String> {
        let asked = match edited {
            Some(edited) => serde_json::from_value(edited).map_err(|e| e.to_string())?,
            None => self.agent.clone(),
        };
        // Only the agent he was shown is replaced: another id he typed must be free.
        let replace = replace && asked.id == self.agent.id;
        let saved = admin.agents(None, |agents| {
            if !self.current(agents) {
                return Err(NotSaved::Changed);
            }
            agents.put(&admin.tries, asked, replace)
        });
        saved.await.map(drop).map_err(|why| match why {
            NotSaved::Changed | NotSaved::Missing => CHANGED.to_owned(),
            NotSaved::Exists => "Cet identifiant est déjà utilisé.".to_owned(),
            NotSaved::Linked => {
                "acp-agents.json est un lien symbolique : modifiez le fichier qu’il désigne."
                    .to_owned()
            }
            // The page words the code.
            NotSaved::Invalid(why) => why.to_owned(),
            NotSaved::Unreadable(why) | NotSaved::Failed(why) => why,
        })
    }
}
