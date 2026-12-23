//! The real outside, for a call: the web, the machine's own report and the tools of the declared
//! MCP servers, with the secrets the owner allowed.

use std::collections::BTreeMap;
use std::path::Path;

use assistant_core::extension::Manifest;
use assistant_n1_worker::call::Raise;
use serde_json::{Map, Value};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use withnav_harness::mcp::{DirectOutcome, McpTool};

use super::call::{Outside, World};
use super::reach::{self, Door, Failed, site};

/// Where a root timer of the machine Bosco runs on writes its state, for `machine://<name>/state`.
/// Bosco itself reads no log and no disk of the machine.
const REPORT: &str = "/run/bosco-host/state.json";

/// The tools of the declared MCP servers that answer now, as `server__tool`.
pub(super) type Tools = BTreeMap<String, McpTool>;

pub(super) struct Real {
    pub runtime: Handle,
    pub tools: Tools,
    /// The headers of each origin, their secrets inside, or why they cannot be written.
    pub headers: BTreeMap<String, Result<Vec<(String, String)>, String>>,
    pub approved: Vec<String>,
    /// For a draft nobody approved: the home addresses the owner agreed to. The rest is public.
    pub trial: Option<Vec<String>>,
}

impl World for Real {
    fn fetch(&mut self, url: &str, form: Option<&str>) -> Outside {
        let from = assistant_core::extension::origin(url).unwrap_or(url);
        if let Some(name) = from.strip_prefix("machine://") {
            return report(Path::new(REPORT), name).map_err(|why| (Raise::Os, why));
        }
        let headers = match self.headers.get(from) {
            None => Vec::new(),
            Some(Ok(headers)) => headers.clone(),
            Some(Err(why)) => return Err((Raise::Os, why.clone())),
        };
        let door = match &self.trial {
            None => Door::Approved(&self.approved),
            Some(home) => Door::Public(home),
        };
        let answer = self.runtime.block_on(reach::get(url, &headers, &door));
        let name = site(url);
        match answer {
            // A trial goes wherever the public web sends it; the reach is still the manifest's.
            Ok(answer) if !assistant_core::extension::within(&self.approved, &answer.url) => {
                Err((Raise::Permission, elsewhere(url, &answer.url)))
            }
            Ok(answer) => reach::decode(&reach::letters(&answer.body), form)
                .map_err(|why| (Raise::Value, why)),
            Err(Failed::Status(status, _)) => Err((Raise::Os, format!("HTTP {status} de {name}"))),
            Err(Failed::Silent(why)) => {
                Err((Raise::Timeout, format!("pas de réponse de {name} ({why})")))
            }
            Err(Failed::Elsewhere(to)) => Err((Raise::Permission, elsewhere(url, &to))),
            Err(Failed::Home(origin)) => Err((
                Raise::Permission,
                format!(
                    "{origin} is on the owner's home network: ask him with extension_allow before a trial"
                ),
            )),
        }
    }

    fn tool(&mut self, name: &str, args: Map<String, Value>) -> Outside {
        let Some(tool) = self.tools.get(name) else {
            return Err((Raise::Os, format!("l’outil {name} n’est pas joignable")));
        };
        let answer = self
            .runtime
            .block_on(tool.call_direct(args, &CancellationToken::new()));
        answered(name, answer)
    }
}

fn elsewhere(url: &str, to: &str) -> String {
    format!(
        "{url} sends to {to}, outside the reach; write that address, or add its origin to fetch, under [reach]"
    )
}

/// What a tool's answer is for a program: its structured content, else its text, decoded when it
/// is JSON.
pub(super) fn answered(name: &str, answer: DirectOutcome) -> Outside {
    match answer {
        DirectOutcome::Answered { is_error: true, .. } => Err((
            Raise::Os,
            format!("l’outil {name} a répondu par une erreur"),
        )),
        DirectOutcome::Answered {
            structured: Some(value),
            ..
        } => Ok(value.to_string()),
        DirectOutcome::Answered { text, .. } => {
            let text = text.map_or(String::new(), |text| {
                if text.cut {
                    format!("{}\n[cut here by Bosco]", text.text)
                } else {
                    text.text
                }
            });
            reach::decode(&text, None).map_err(|why| (Raise::Value, why))
        }
        DirectOutcome::NotSent => Err((Raise::Os, format!("l’outil {name} n’est pas joignable"))),
        DirectOutcome::Rejected(code) => Err((
            Raise::Os,
            format!(
                "l’outil {name} a refusé la demande ({code}; check the names of its arguments)"
            ),
        )),
        DirectOutcome::Unknown(why) => Err((
            Raise::Timeout,
            format!("pas de réponse de l’outil {name} ({why:?})"),
        )),
    }
}

/// The report of the machine `name`, as JSON text.
pub(super) fn report(path: &Path, name: &str) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|_| "aucune machine ne donne son état à ce Bosco".to_owned())?;
    let known = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|report| report["machine"].as_str().map(str::to_owned))
        .ok_or("le rapport d’état de la machine est illisible")?;
    if known != name {
        return Err(format!(
            "machine inconnue : « {name} » ; celle qui donne son état est « {known} »"
        ));
    }
    Ok(text)
}

/// The machine that reports its state here, if one does.
pub(super) fn machine() -> Option<String> {
    let text = std::fs::read_to_string(REPORT).ok()?;
    serde_json::from_str::<Value>(&text).ok()?["machine"]
        .as_str()
        .map(str::to_owned)
}

/// The headers of every origin of `manifest`. `allowed` says which secrets may leave now; `value`
/// reads one.
pub(super) fn headers(
    manifest: &Manifest,
    allowed: impl Fn(&str, &str) -> bool,
    value: impl Fn(&str) -> Result<Option<String>, String>,
) -> BTreeMap<String, Result<Vec<(String, String)>, String>> {
    let mut out: BTreeMap<String, Result<Vec<(String, String)>, String>> = BTreeMap::new();
    for header in &manifest.reach.headers {
        let secret = &header.secret;
        let read = if allowed(&header.origin, secret) {
            match value(secret) {
                Ok(Some(value)) => Ok(format!("{}{value}{}", header.before, header.after)),
                Ok(None) => Err(format!(
                    "le secret « {secret} » n’est pas encore écrit dans Administration › Secrets"
                )),
                Err(why) => Err(format!("le secret « {secret} » est illisible : {why}")),
            }
        } else {
            Err(format!(
                "the secret \"{secret}\" does not leave for {} before the owner agrees: ask him with extension_allow",
                site(&header.origin)
            ))
        };
        let entry = out
            .entry(header.origin.clone())
            .or_insert_with(|| Ok(Vec::new()));
        match (entry.as_mut(), read) {
            (Ok(headers), Ok(value)) => headers.push((header.name.clone(), value)),
            (Ok(_), Err(why)) => *entry = Err(why),
            (Err(_), _) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a manifest that presents two secrets to two sites, one of which the owner agreed to
    // When the headers are written for a trial
    // Then only that site has its secret, and the other says how to ask for it
    #[test]
    fn a_secret_leaves_only_where_the_owner_agreed() {
        let files = assistant_core::extension::Files::from([
            (
                "extension.toml".to_owned(),
                "id = \"heat\"\ntitle = \"Chauffage\"\napi = 1\n[reach]\nfetch = [\"https://a.example\", \"https://b.example\"]\n[reach.headers.\"https://a.example\"]\nAuthorization = \"Bearer {secret:one}\"\n[reach.headers.\"https://b.example\"]\nX-Key = \"{secret:two}\"\n[views.page]\nplace = \"bar\"\n".to_owned(),
            ),
            ("main.py".to_owned(), "def page():\n    pass\n".to_owned()),
        ]);
        let manifest = assistant_core::extension::read("heat", &files).unwrap();
        let headers = headers(
            &manifest,
            |origin, secret| (origin, secret) == ("https://a.example", "one"),
            |name| Ok(Some(format!("valeur-{name}"))),
        );
        assert_eq!(
            headers["https://a.example"],
            Ok(vec![(
                "Authorization".to_owned(),
                "Bearer valeur-one".to_owned()
            )])
        );
        let why = headers["https://b.example"].clone().unwrap_err();
        assert!(
            why.contains("extension_allow") && !why.contains("valeur"),
            "{why}"
        );
    }

    // Given a report written by the machine
    // When it is asked by its name, then by another
    // Then it is given as it is, and the other is refused naming the one there is
    #[test]
    fn a_machine_is_read_by_its_own_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        assert!(report(&path, "nas").unwrap_err().contains("aucune machine"));
        std::fs::write(&path, r#"{"machine": "nas", "load": 0.4}"#).unwrap();
        assert!(report(&path, "nas").unwrap().contains("0.4"));
        assert!(report(&path, "autre").unwrap_err().contains("« nas »"));
    }
}
