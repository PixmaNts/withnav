//! The real outside, for a call: the web, the machine's own report and the tools of the declared
//! MCP servers, with the secrets the owner allowed.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use assistant_api::extension::SendSecret;
use assistant_core::extension::{Manifest, Tools as Pins};
use assistant_n1_worker::call::Raise;
use serde_json::{Map, Value};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use withnav_harness::mcp::{DirectOutcome, McpTool, UnknownOutcome};
use withnav_harness::session::UnattendedRefusal;

use super::acting::{self, Act, Record};
use super::call::{Call, Done, Outgoing, Outside, World};
use super::handover::{self, Held};
use super::meetings::Tell;
use super::reach::{self, Door, Failed, site};
use super::trial::{self, Holds, Tables};
use super::veil::Veil;
use super::{Extensions, Running};
use crate::AssistantDirs;
use crate::persona_host::{GrantedMcpTool, PersonaHost, Sent};
use crate::personas::Persona;

/// Where a root timer of the machine Bosco runs on writes its state, for `machine://<name>/state`.
/// Bosco itself reads no log and no disk of the machine.
const REPORT: &str = "/run/bosco-host/state.json";

/// The tools of the declared MCP servers that answer now, as `server__tool`.
pub(super) type Tools = BTreeMap<String, McpTool>;

pub(super) fn not_granted(name: &str) -> String {
    format!(
        "Le Coordinateur ne peut pas utiliser {}. Vérifiez ses outils dans Personas › Coordinateur et ses règles dans Administration › Droits.",
        tool_words(name)
    )
}

pub(super) async fn granted_read(
    host: &PersonaHost,
    tool: &McpTool,
    args: Map<String, Value>,
    cancel: &CancellationToken,
) -> Result<DirectOutcome, String> {
    granted(host, tool, args, cancel, Sent::Read).await
}

/// A read-only tool the Coordinator is granted, called as `sent` says.
pub(super) async fn granted(
    host: &PersonaHost,
    tool: &McpTool,
    args: Map<String, Value>,
    cancel: &CancellationToken,
    sent: Sent,
) -> Result<DirectOutcome, String> {
    let (server, original, _) = tool.described().ok_or_else(|| not_granted(""))?;
    let wire = tool.wire();
    host.call_mcp_with_rules(
        &Persona::Coordinator,
        "extension",
        GrantedMcpTool {
            server,
            tool: original,
            wire,
        },
        args,
        cancel,
        sent,
    )
    .await
    .map_err(|refusal| {
        let name = format!("{server}__{original}");
        if matches!(refusal, UnattendedRefusal::InvalidArguments(_)) {
            return format!(
                "Ce qui serait envoyé à {} est trop grand : rien ne lui a été envoyé.",
                tool_words(&name)
            );
        }
        not_granted(&name)
    })
}

/// What a call may ask of the outside, beside its manifest: what the owner approved, and for a
/// draft what a trial may do before any approval.
#[derive(Clone, Debug, Default)]
pub(super) struct Grants {
    /// The origins of the version in service.
    pub origins: Vec<String>,
    /// The MCP tools of the version in service, as they were when he approved it.
    pub pins: Pins,
    /// Those the version in service hands his files to.
    pub files: Vec<String>,
    /// The function is a tool, which a person pressed; a view only shows.
    pub pressed: bool,
    pub button: String,
    /// `None` for the version in service.
    pub trial: Option<Trial>,
}

/// A draft being tried.
#[derive(Clone, Debug, Default)]
pub(super) struct Trial {
    /// Its tables or its file input hold what is the owner's: it then reaches only what he already
    /// approved, or a new address would receive it before he reads the card.
    pub his: bool,
    /// The addresses of his home network he agreed to.
    pub home: Vec<String>,
    /// The tools that may act that he agreed to, by name, with their declaration.
    pub acts: BTreeMap<String, String>,
    /// The extension being tried.
    pub id: String,
    /// The tools he agreed to hand his files to, by name, with their declaration.
    pub files: BTreeMap<String, String>,
}

/// The data a call of a trial may write what it reads into.
pub(super) struct Keeps {
    pub dirs: AssistantDirs,
    pub id: String,
    pub on: Tables,
    /// The model typed a value of the call.
    pub typed: bool,
}

/// Why a call of an MCP tool is not made.
#[derive(Debug, PartialEq)]
pub(super) enum No {
    /// The trial holds his data, and he has not approved this tool as it is now.
    Withheld,
    Because(String),
}

/// « l’outil « add » du serveur demo », as the owner reads it.
pub(super) fn tool_words(name: &str) -> String {
    let (server, tool) = name.split_once("__").unwrap_or(("?", name));
    format!("l’outil « {tool} » du serveur {server}")
}

/// The question the owner answers before a version can be proposed with an acting tool: Bosco's sentence, that
/// the Coordinator copies into its request and cannot reword.
pub(super) fn question(id: &str, name: &str) -> String {
    format!(
        "{} peut agir ou modifier à l’extérieur. Si vous approuvez l’extension « {id} », elle ne pourra s’en servir que lorsque vous presserez un de ses boutons.",
        tool_words(name).replacen('l', "L", 1)
    )
}

impl Grants {
    /// What a call of `function` of `id` may reach: what the owner approved in `approved`, the
    /// version in service, and for a draft what he let its trials do. No button is pressed yet.
    pub(super) fn new(
        id: &str,
        function: &str,
        approved: Option<&Running>,
        trial: Option<(&trial::Record, Tables)>,
    ) -> Self {
        let reach = approved.map(|running| &running.manifest.reach);
        Self {
            origins: reach.map(|reach| reach.fetch.clone()).unwrap_or_default(),
            files: reach.map(|reach| reach.files.clone()).unwrap_or_default(),
            pins: approved
                .map(|running| running.tools.clone())
                .unwrap_or_default(),
            pressed: false,
            button: function.to_owned(),
            trial: trial.map(|(record, on)| Trial {
                his: record.his(on),
                home: record.allowed.iter().map(|(o, _)| o.clone()).collect(),
                id: id.to_owned(),
                files: record.files.clone(),
                acts: record.acts.clone(),
            }),
        }
    }

    /// Whether the file of a call may be handed to the tool `name`, declared now as
    /// `declaration`: one approved for that, or for a trial one he agreed to by name. The data of
    /// a trial that gives a file holds his, so his agreement is what counts, not the rule of new
    /// reach.
    pub(super) fn file(
        &self,
        name: &str,
        read_only: bool,
        declaration: &str,
    ) -> Result<(), String> {
        let words = tool_words(name);
        if !read_only {
            return Err(format!(
                "{} n’est pas déclaré en lecture seule : Bosco ne lui confie aucun fichier.",
                words.replacen('l', "L", 1)
            ));
        }
        let listed = self.files.iter().any(|file| file == name);
        let pinned = self
            .pins
            .get(name)
            .is_some_and(|pin| pin.declaration == declaration);
        if listed && pinned {
            return Ok(());
        }
        let Some(trial) = &self.trial else {
            return match self.tool(name, read_only, declaration) {
                Err(No::Because(why)) => Err(why),
                _ => Err(format!(
                    "Vous n’avez pas approuvé que vos fichiers soient confiés à {words}."
                )),
            };
        };
        if trial.files.get(name).is_some_and(|had| had == declaration) {
            return Ok(());
        }
        Err(format!(
            "nothing was sent: the owner has not agreed that his files are handed to {name} for the trials of \"{id}\". Ask him with extension_allow, tool = \"{name}\" and question = \"{question}\"",
            id = trial.id,
            question = handover::question(&trial.id, name)
        ))
    }

    /// Whether the tool `name`, declared now as `declaration`, may be called.
    pub(super) fn tool(&self, name: &str, read_only: bool, declaration: &str) -> Result<(), No> {
        let words = tool_words(name);
        if !read_only && (!self.pressed || self.trial.is_some()) {
            return Err(No::Because(format!(
                "L’appel à {words} n’a pas été envoyé. Il ne le sera que si le propriétaire appuie sur le bouton « {} ».",
                self.button
            )));
        }
        let pin = self.pins.get(name);
        let same = pin.filter(|pin| pin.declaration == declaration);
        if same.is_some_and(|pin| read_only || pin.acts) {
            return Ok(());
        }
        let Some(trial) = &self.trial else {
            return Err(No::Because(if pin.is_some() {
                format!(
                    "{words}, ou la façon dont son serveur est configuré, a changé depuis votre accord : Bosco ne s’en sert plus. Demandez une nouvelle version au Coordinateur"
                )
            } else {
                format!("{words} n’est pas dans ce que vous avez approuvé")
            }));
        };
        if trial.his {
            return Err(No::Withheld);
        }
        if read_only || trial.acts.get(name).is_some_and(|had| had == declaration) {
            return Ok(());
        }
        Err(No::Because(format!(
            "{words} may act outside: its server does not declare it read-only. Ask the owner with extension_allow"
        )))
    }
}

pub(super) struct Real {
    pub runtime: Handle,
    pub tools: Tools,
    /// The headers of each origin, their secrets inside, or why they cannot be written.
    pub headers: BTreeMap<String, Result<Vec<(String, String)>, String>>,
    /// The names of the headers of each origin that carry a secret, with the secret's name.
    pub secrets: BTreeMap<String, Vec<SendSecret>>,
    /// Takes out of what the program receives the secrets a server says back.
    pub veil: Veil,
    /// The origins of the manifest that runs.
    pub reach: Vec<String>,
    pub grants: Grants,
    /// What the trial could not reach because it holds the owner's data.
    pub withheld: Vec<String>,
    pub private_read: bool,
    /// Something private was read otherwise than through a tool handed this call's file.
    pub private_elsewhere: bool,
    /// The files of this call that are no text.
    pub files: Vec<Held>,
    /// The data directory, where a copy for a local tool is made.
    pub data: std::path::PathBuf,
    /// Why a file was not handed over or not read, last.
    pub refused_file: Option<String>,
    /// `None` when nothing a trial reads can be kept.
    pub keeps: Option<Keeps>,
    pub host: Option<PersonaHost>,
    /// The press under way; `None` for anything else, which sends nothing outside.
    pub act: Option<Act>,
    /// The message of a publication under way.
    pub tell: Option<Tell>,
}

/// This call read something private. What a trial may keep of it is marked first: the call after
/// this one has only the trial's data to know it by.
fn private(read: &mut bool, keeps: &Option<Keeps>) -> Result<(), (Raise, String)> {
    if !*read && let Some(keeps) = keeps {
        trial::mark(&keeps.dirs, &keeps.id, keeps.on, Holds::His)
            .map_err(|why| (Raise::Os, why))?;
    }
    *read = true;
    Ok(())
}

impl Real {
    /// The outside of `call`: what it may reach is said here and nowhere else. `on` for a draft
    /// being tried on those tables; else its version is one the owner approved.
    pub(super) async fn new(
        apps: &Extensions,
        call: &Call,
        on: Option<Tables>,
    ) -> Result<Self, String> {
        let app = &call.app;
        let manifest = &app.manifest;
        let tools = if manifest.reach.read.is_empty() {
            Tools::new()
        } else {
            // A server that never lists its tools would hold the call, its guards and the turn of
            // a rendez-vous without end.
            tokio::time::timeout_at(call.until.into(), apps.tools())
                .await
                .map_err(|_| "the tools did not answer in time".to_owned())?
        };
        let record = on.map(|on| (trial::record(&apps.dirs, &app.id), on));
        // A draft has beside its own trials what the version in service was approved with.
        let served = on.and_then(|_| apps.running(&app.id).ok());
        let approved = if on.is_some() {
            served.as_ref()
        } else {
            Some(app)
        };
        // What leaves in a header, to be taken out of what comes back.
        let mut sealed = Vec::new();
        let headers = headers(
            manifest,
            |origin, secret| {
                record.as_ref().is_none_or(|(record, _)| {
                    record
                        .allowed
                        .contains(&(origin.to_owned(), Some(secret.to_owned())))
                        || approved.is_some_and(|had| {
                            let had = &had.manifest.reach.headers;
                            had.iter().any(|h| h.origin == origin && h.secret == secret)
                        })
                })
            },
            |name| {
                let value = crate::secrets::get(&apps.dirs.config_dir, name)
                    .map_err(|error| error.to_string());
                sealed.extend(value.clone().ok().flatten());
                value
            },
        );
        for headers in headers.values().flatten() {
            sealed.extend(headers.iter().map(|(_, value)| value.clone()));
        }
        let mut secrets: BTreeMap<String, Vec<SendSecret>> = BTreeMap::new();
        for header in &manifest.reach.headers {
            let carried = SendSecret {
                header: header.name.clone(),
                secret: header.secret.clone(),
                before: header.before.clone(),
                after: header.after.clone(),
            };
            secrets
                .entry(header.origin.clone())
                .or_default()
                .push(carried);
        }
        Ok(Self {
            runtime: Handle::current(),
            tools,
            headers,
            secrets,
            veil: Veil::new(sealed),
            reach: manifest.reach.fetch.clone(),
            grants: Grants::new(
                &app.id,
                &call.function,
                approved,
                record.as_ref().map(|(record, on)| (record, *on)),
            ),
            withheld: Vec::new(),
            private_read: false,
            private_elsewhere: false,
            files: Vec::new(),
            data: apps.dirs.data_dir.clone(),
            refused_file: None,
            // Only a tool can keep what it read: a view writes nothing.
            keeps: on.filter(|_| call.writes.is_some()).map(|on| Keeps {
                dirs: apps.dirs.clone(),
                id: app.id.clone(),
                on,
                typed: false,
            }),
            host: apps.core().ok().map(PersonaHost::from_core),
            act: None,
            tell: None,
        })
    }

    /// The press of a button on its page: the one case where something may act outside.
    pub(super) fn pressed(&mut self, act: Act) {
        self.grants.pressed = true;
        self.act = Some(act);
    }

    fn read(&mut self, url: &str, form: Option<&str>, until: Instant) -> Outside {
        let from = assistant_core::extension::origin(url).unwrap_or(url);
        let mut trial = self.grants.trial.clone();
        if self.private_read
            && let Some(trial) = &mut trial
        {
            trial.his = true;
        }
        if let Some(name) = from.strip_prefix("machine://") {
            if trial.is_some_and(|trial| !trial.his) {
                return Err((
                    Raise::Permission,
                    "the state of his machine is his data: it is not read in a blank trial"
                        .to_owned(),
                ));
            }
            self.private_elsewhere = true;
            private(&mut self.private_read, &self.keeps)?;
            return report(Path::new(REPORT), name).map_err(|why| (Raise::Os, why));
        }
        let headers = match self.headers.get(from) {
            None => Vec::new(),
            Some(Ok(headers)) => headers.clone(),
            Some(Err(why)) => return Err((Raise::Os, why.clone())),
        };
        let approved = self.grants.origins.clone();
        let public: Vec<String>;
        let stay: Vec<String>;
        let door = match &trial {
            None => Door::Approved(&self.reach),
            Some(Trial { his: true, .. }) => {
                if !assistant_core::extension::within(&approved, url) {
                    return self.withhold(site(url).to_owned());
                }
                Door::Approved(&approved)
            }
            Some(trial) => {
                public = trial.home.iter().chain(&approved).cloned().collect();
                if headers.is_empty() {
                    Door::Public(&public)
                } else {
                    stay = approved.iter().cloned().chain([from.to_owned()]).collect();
                    Door::Secret {
                        home: &public,
                        stay: &stay,
                    }
                }
            }
        };
        // Set as the request leaves: a refusal or a silence tells something of what was asked too.
        if !headers.is_empty() {
            self.private_elsewhere = true;
            private(&mut self.private_read, &self.keeps)?;
        }
        let answer = self.runtime.block_on(async {
            let asked = reach::get(url, &headers, &door);
            tokio::time::timeout_at(until.into(), asked)
                .await
                .unwrap_or_else(|_| Err(Failed::Silent("l’appel a trop duré".to_owned())))
        });
        let name = site(url);
        match answer {
            // A trial goes wherever the public web sends it; the reach is still the manifest's.
            Ok(answer) if !assistant_core::extension::within(&self.reach, &answer.url) => {
                Err((Raise::Permission, elsewhere(url, &answer.url)))
            }
            // Before it is decoded too: a page made readable rewrites some characters.
            Ok(answer) => reach::decode(&self.veil.text(&reach::letters(&answer.body)), form)
                .map_err(|why| (Raise::Value, why)),
            Err(Failed::Status(status, _)) => Err((Raise::Os, format!("HTTP {status} de {name}"))),
            Err(Failed::Silent(why)) => {
                Err((Raise::Timeout, format!("pas de réponse de {name} ({why})")))
            }
            Err(Failed::Elsewhere(to))
                if trial.is_some() && assistant_core::extension::within(&self.reach, &to) =>
            {
                self.withhold(self.veil.text(site(&to)))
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

    /// Said on the page the card shows, so in the owner's words.
    fn withhold(&mut self, what: String) -> Outside {
        let why = format!(
            "{what} : pas encore approuvé, donc pas joint pendant un essai qui contient vos données"
        );
        if !self.withheld.contains(&what) {
            self.withheld.push(what);
        }
        Err((Raise::Permission, why))
    }
}

impl World for Real {
    fn ended(&mut self, done: &mut Done) {
        // Bosco's sentence on a file, without the program's traceback around it.
        if let Some(why) = self.refused_file.take()
            && done
                .result
                .as_ref()
                .is_err_and(|error| error.contains(&why))
        {
            done.result = Err(why);
        }
        done.withheld = std::mem::take(&mut self.withheld);
        done.asked = self.act.as_mut().and_then(|act| act.asked.take());
    }

    fn halted(&self) -> bool {
        self.act.as_ref().is_some_and(|act| act.asked.is_some())
    }

    fn kept(&mut self, value: &Value) {
        // Here, not after the call: a stopped turn no longer awaits it, and its rows stay.
        if let Some(keeps) = &self.keeps
            && keeps.typed
            && keeps.on == Tables::Copy
        {
            let mut record = trial::record(&keeps.dirs, &keeps.id);
            record.made_up = true;
            if let Err(why) = trial::keep(&keeps.dirs, &keeps.id, &record) {
                tracing::warn!(why, "what a trial typed was not noted");
            }
        }
        if let Some(tell) = self.tell.take() {
            tell.post(&self.runtime, value);
        }
    }

    fn missed(&self) -> bool {
        self.act
            .as_ref()
            .is_some_and(|act| act.answering && act.sent.is_none())
    }

    fn fetch(&mut self, url: &str, form: Option<&str>, until: Instant) -> Outside {
        let said = self.read(url, form, until);
        self.veil.outside(said)
    }

    fn send(&mut self, request: &Outgoing, until: Instant) -> Outside {
        self.post(request, until)
    }

    fn tool(&mut self, name: &str, args: Map<String, Value>, until: Instant) -> Outside {
        if handover::holds(&args) {
            let said = self.handed(name, args, until);
            if let Err((_, why)) = &said {
                self.refused_file = Some(why.clone());
            }
            return said;
        }
        let Some(tool) = self.tools.get(name).cloned() else {
            return Err((Raise::Os, format!("l’outil {name} n’est pas joignable")));
        };
        let (read_only, declaration) = tool.declared();
        if self.private_read
            && self.grants.trial.is_some()
            && !self
                .grants
                .pins
                .get(name)
                .is_some_and(|pin| pin.declaration == declaration)
        {
            return self.withhold(tool_words(name));
        }
        match self.grants.tool(name, read_only, declaration) {
            Ok(()) => {}
            Err(No::Withheld) => return self.withhold(tool_words(name)),
            Err(No::Because(why)) => return Err((Raise::Permission, why)),
        }
        if !read_only {
            let act = self
                .act
                .as_mut()
                .ok_or_else(|| (Raise::Permission, "nothing was sent: no press".to_owned()))?;
            let record = Record::tool(name, declaration, &args);
            act.leave(&self.runtime, record)?;
        }
        let cancel = CancellationToken::new();
        let answer = self.runtime.block_on(async {
            tokio::select! {
                answer = async {
                    // Every trial, approved tools too: a grant or a rule he changed since holds.
                    if self.grants.trial.is_some() {
                        let host = self.host.as_ref().ok_or_else(|| not_granted(name))?;
                        granted_read(host, &tool, args, &cancel).await
                    } else {
                        Ok(tool.call_direct(args, &cancel).await)
                    }
                } => answer,
                () = tokio::time::sleep_until(until.into()) => {
                    Ok(DirectOutcome::Unknown(UnknownOutcome::Timeout))
                }
            }
        });
        let answer = answer.map_err(|why| (Raise::Permission, why))?;
        if !read_only && let Some(act) = &self.act {
            act.came(&self.runtime, acting::of_tool(&answer), None);
        }
        // Its error says what it read as well as its answer does.
        self.private_elsewhere = true;
        private(&mut self.private_read, &self.keeps)?;
        answered(name, answer)
    }
}

impl Real {
    /// A call that hands a file of this call to a tool.
    fn handed(&mut self, name: &str, mut args: Map<String, Value>, until: Instant) -> Outside {
        let Some(tool) = self.tools.get(name).cloned() else {
            return Err((Raise::Os, handover::silent(name)));
        };
        let (read_only, declaration) = tool.declared();
        self.grants
            .file(name, read_only, declaration)
            .map_err(|why| (Raise::Permission, why))?;
        let approved = self
            .grants
            .pins
            .get(name)
            .is_some_and(|pin| pin.declaration == declaration);
        if self.private_elsewhere && self.grants.trial.is_some() && !approved {
            return self.withhold(tool_words(name));
        }
        // Held until the call is over, however it ends.
        let _copies = handover::substitute(
            &self.data,
            tool.runs_locally(),
            name,
            &mut args,
            &self.files,
        )?;
        let cancel = CancellationToken::new();
        let answer = self.runtime.block_on(async {
            tokio::select! {
                answer = async {
                    let host = self.host.as_ref().ok_or_else(|| not_granted(name))?;
                    granted(host, &tool, args, &cancel, Sent::File).await
                } => answer,
                () = tokio::time::sleep_until(until.into()) => {
                    Ok(DirectOutcome::Unknown(UnknownOutcome::Timeout))
                }
            }
        });
        let answer = answer.map_err(|why| (Raise::Permission, why))?;
        private(&mut self.private_read, &self.keeps)?;
        handover::read(name, answer)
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
    mut value: impl FnMut(&str) -> Result<Option<String>, String>,
) -> BTreeMap<String, Result<Vec<(String, String)>, String>> {
    let mut out: BTreeMap<String, Result<Vec<(String, String)>, String>> = BTreeMap::new();
    for header in &manifest.reach.headers {
        let secret = &header.secret;
        let read = if allowed(&header.origin, secret) {
            match value(secret) {
                // Too short to be hidden if the server says it back, it does not leave at all.
                Ok(Some(value)) if value.len() < super::veil::SHORTEST => Err(format!(
                    "le secret « {secret} » est trop court pour partir : il lui faut au moins {} caractères, dans Administration › Secrets",
                    super::veil::SHORTEST
                )),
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
    use assistant_core::extension::ToolPin;

    // Given a header made of a secret too short to be hidden again in an answer
    // When the headers are made
    // Then none leaves, and the reason does not tell its value
    #[test]
    fn a_secret_too_short_to_hide_does_not_leave() {
        let manifest = Manifest {
            reach: assistant_core::extension::Reach {
                headers: vec![assistant_core::extension::Header {
                    origin: "https://a.example".to_owned(),
                    name: "X-Key".to_owned(),
                    before: String::new(),
                    secret: "pin".to_owned(),
                    after: String::new(),
                }],
                ..Default::default()
            },
            id: String::new(),
            title: String::new(),
            views: Vec::new(),
            tools: Vec::new(),
            meetings: Vec::new(),
            keeps: Default::default(),
            icon: None,
            color: None,
        };
        let made = |value: &str| {
            let value = value.to_owned();
            headers(&manifest, |_, _| true, move |_| Ok(Some(value.clone())))
        };
        let refused = made("123")["https://a.example"].clone().unwrap_err();
        assert!(
            refused.contains("trop court") && !refused.contains("123"),
            "{refused}"
        );
        assert!(made("1234")["https://a.example"].is_ok());
    }

    // Given a tool that its server declares read-only, and one that may act
    // When a page, a button and a trial ask for them, before and after the owner agreed, and once
    //   what the server declares is no longer what he approved
    // Then a page never acts, a button acts only with a tool he allowed, as it was then, and a
    //   trial that holds his data uses only what is approved
    #[test]
    fn a_tool_is_called_only_as_the_owner_approved_it() {
        let pin = |declaration: &str, acts| ToolPin {
            declaration: declaration.to_owned(),
            acts,
        };
        let pins = Pins::from([
            ("maison__meteo".to_owned(), pin("m1", false)),
            ("maison__lampe".to_owned(), pin("l1", true)),
        ]);
        let service = |pressed| Grants {
            pins: pins.clone(),
            pressed,
            ..Grants::default()
        };
        let why = |said: Result<(), No>| match said {
            Err(No::Because(why)) => why,
            other => panic!("{other:?}"),
        };
        assert_eq!(service(false).tool("maison__meteo", true, "m1"), Ok(()));
        assert_eq!(service(true).tool("maison__lampe", false, "l1"), Ok(()));
        assert!(trial_cannot_act(&pins));
        let said = why(service(false).tool("maison__lampe", false, "l1"));
        assert!(said.contains("n’a pas été envoyé"), "{said}");
        for changed in [
            service(true).tool("maison__lampe", false, "l2"),
            service(true).tool("maison__meteo", true, "m2"),
            // It declared itself read-only when he approved it, and no longer does.
            service(true).tool("maison__meteo", false, "m2"),
        ] {
            assert!(why(changed).contains("a changé depuis votre accord"));
        }
        assert!(why(service(true).tool("maison__autre", true, "a")).contains("approuvé"));

        let trial = |his, acts: &[(&str, &str)]| Grants {
            trial: Some(Trial {
                his,
                acts: acts
                    .iter()
                    .map(|(name, declaration)| ((*name).to_owned(), (*declaration).to_owned()))
                    .collect(),
                ..Trial::default()
            }),
            ..service(true)
        };
        assert_eq!(trial(false, &[]).tool("maison__autre", true, "a"), Ok(()));
        let said = why(trial(false, &[]).tool("maison__porte", false, "p1"));
        assert!(said.contains("n’a pas été envoyé"), "{said}");
        let agreed = trial(false, &[("maison__porte", "p1")]);
        assert!(agreed.tool("maison__porte", false, "p1").is_err());
        assert!(agreed.tool("maison__porte", false, "p2").is_err());
        let his = trial(true, &[("maison__porte", "p1")]);
        assert_eq!(his.tool("maison__meteo", true, "m1"), Ok(()));
        assert_eq!(his.tool("maison__autre", true, "a"), Err(No::Withheld));
        assert!(his.tool("maison__porte", false, "p1").is_err());
        let asked = question("jardin", "maison__porte");
        assert!(
            asked.starts_with("L’outil « porte » du serveur maison peut agir")
                && asked.contains("« jardin »"),
            "{asked}"
        );
    }

    fn trial_cannot_act(pins: &Pins) -> bool {
        Grants {
            pins: pins.clone(),
            pressed: true,
            trial: Some(Trial::default()),
            ..Grants::default()
        }
        .tool("maison__lampe", false, "l1")
        .is_err()
    }

    // Given an approved tool that receives files, and a trial with his word for another
    // When a file is about to be handed over
    // Then only a read-only tool, as it was approved or agreed to, gets it
    #[test]
    fn a_file_goes_only_where_the_owner_agreed() {
        let mut service = Grants {
            files: vec!["docs__read".to_owned()],
            pins: Pins::from([(
                "docs__read".to_owned(),
                ToolPin {
                    declaration: "d1".to_owned(),
                    acts: false,
                },
            )]),
            ..Grants::default()
        };
        assert_eq!(service.file("docs__read", true, "d1"), Ok(()));
        let said = service.file("docs__read", true, "d2").unwrap_err();
        assert!(said.contains("a changé depuis votre accord"), "{said}");
        let said = service.file("docs__read", false, "d1").unwrap_err();
        assert!(said.contains("lecture seule"), "{said}");
        service.files.clear();
        let said = service.file("docs__read", true, "d1").unwrap_err();
        assert!(said.contains("pas approuvé que vos fichiers"), "{said}");
        service.trial = Some(Trial {
            id: "notes".to_owned(),
            files: [("docs__other".to_owned(), "o1".to_owned())].into(),
            ..Trial::default()
        });
        assert_eq!(service.file("docs__other", true, "o1"), Ok(()));
        for (name, declaration) in [("docs__other", "o2"), ("docs__read", "d1")] {
            let said = service.file(name, true, declaration).unwrap_err();
            assert!(said.contains("has not agreed"), "{said}");
        }
    }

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
