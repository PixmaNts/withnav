//! A workflow's step on an extension: it reads or writes the extension's own data through a tool
//! the manifest opened, and nothing else. The program gets no outside at all, whatever its code
//! says. A write and the name of the engine's call are kept in one transaction, so a step made
//! again after a stop answers the same and writes nothing more.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use assistant_api::extension::Ability;
use assistant_core::extension::{
    Access, Input, Kind, Manifest, WORKFLOW_SERVER, arguments, fit, workflow_schema,
};
use assistant_engine::ports::tools::ToolRequest;
use assistant_n1_worker::call::Raise;
use serde_json::{Map, Value, json};

use super::call::{Call, Outgoing, Outside, PATIENCE, Then, World, Writes, run};
use super::{Extensions, PROGRAM, blocking, holding};

/// Why a step's call gave no answer.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The extension no longer offers the tool as the step expects it, in the owner's words.
    Unfit(String),
    /// What the step gives, or what the program did with it.
    Failed(String),
}

/// The type each input takes, by name.
fn kinds(inputs: &[Input]) -> BTreeMap<String, Kind> {
    inputs
        .iter()
        .map(|input| (input.name.clone(), input.kind.clone()))
        .collect()
}

/// No outside: a call that asks for it is over, nothing of it kept.
#[derive(Default)]
struct Closed {
    asked: bool,
}

impl Closed {
    fn refuse(&mut self) -> Outside {
        self.asked = true;
        Err((
            Raise::Permission,
            "nothing outside a workflow's call".to_owned(),
        ))
    }
}

impl World for Closed {
    fn fetch(&mut self, _: &str, _: Option<&str>, _: Instant) -> Outside {
        self.refuse()
    }

    fn tool(&mut self, _: &str, _: Map<String, Value>, _: Instant) -> Outside {
        self.refuse()
    }

    fn send(&mut self, _: &Outgoing, _: Instant) -> Outside {
        self.refuse()
    }

    fn halted(&self) -> bool {
        self.asked
    }
}

impl Extensions {
    /// Which workflows in service use `manifest`'s data, and those whose step no longer fits it:
    /// for its page, `manifest` being the version in service, and for a card, the one proposed
    /// (`None` for a removal).
    pub(super) fn used_by(
        &self,
        id: &str,
        manifest: Option<&Manifest>,
        before: Option<&Manifest>,
    ) -> Vec<Ability> {
        // A card compares with the version in service, `before`.
        let proposed = before.is_some();
        let callers = self.engine.extension_callers(id).unwrap_or_default();
        let mut out: Vec<Ability> = Vec::new();
        for (workflow, step) in callers {
            let name = step["name"].as_str().unwrap_or_default();
            let inputs = |of: Option<&Manifest>| {
                let tool = of.and_then(|manifest| manifest.tool(name));
                kinds(tool.map_or(&[][..], |tool| &tool.input))
            };
            let changed = proposed && inputs(before) != inputs(manifest);
            let ability = match fit(manifest, id, &step) {
                Ok(()) if changed => Ability {
                    about: "workflow".to_owned(),
                    text: format!(
                        "Le workflow « {workflow} » pourrait ne plus fonctionner : l’action « {name} » change ce qu’elle attend."
                    ),
                    warn: true,
                },
                Ok(()) => Ability {
                    about: "workflow".to_owned(),
                    text: format!(
                        "Le workflow « {workflow} » {} ses données (action « {name} »).",
                        if step["access"] == "write" {
                            "écrit dans"
                        } else {
                            "lit"
                        }
                    ),
                    warn: false,
                },
                Err(why) => Ability {
                    about: "workflow".to_owned(),
                    text: format!(
                        "Le workflow « {workflow} » {} tant qu’il n’aura pas été revu. {why}",
                        if proposed {
                            "ne fonctionnera plus"
                        } else {
                            "ne fonctionne pas"
                        }
                    ),
                    warn: true,
                },
            };
            if !out.contains(&ability) {
                out.push(ability);
            }
        }
        out
    }

    /// The input schema of the tool `name` of `id`, when a workflow may call it now.
    pub(crate) fn opened(&self, id: &str, name: &str) -> Option<Value> {
        let version = self.serving(id).ok()?;
        workflow_schema(version.manifest.tool(name)?)
    }

    /// Why the `tool` object of a step cannot run; `None` when it can, or when it calls no
    /// extension.
    pub(crate) fn unfit(&self, step: &Value) -> Option<String> {
        let id = step["server"].as_str()?.strip_prefix(WORKFLOW_SERVER)?;
        match self.serving(id) {
            Ok(version) => fit(Some(&version.manifest), id, step).err(),
            Err(why) => {
                let known = self.engine.known_extensions().unwrap_or_default();
                let suspended = known.iter().any(|k| k.id == id && k.reason.is_some());
                Some(if suspended {
                    format!("L’extension « {id} » ne sert pas : {why}")
                } else {
                    fit(None, id, step).err().unwrap_or(why)
                })
            }
        }
    }

    /// One call of a tool of `id` for the step whose call is `effect`.
    pub(crate) async fn workflow_call(
        self: &Arc<Self>,
        id: &str,
        request: &ToolRequest,
        effect: &str,
    ) -> Result<Value, Refused> {
        let (name, given) = (request.name.as_str(), &request.arguments);
        // An approval not finished yet is finished first, as for any other call.
        self.catch_up(id).await.map_err(Refused::Failed)?;
        let until = Instant::now() + request.timeout.min(PATIENCE);
        let locks = self.locks(id);
        let write = locks.write.lock_owned().await;
        let file = locks.file.read_owned().await;
        holding((write, file), async {
            let version = self.serving(id).map_err(Refused::Unfit)?;
            // Looked at again under the locks: another version may have taken over since.
            let step = json!({"name": name, "access": request.access, "arguments": given});
            fit(Some(&version.manifest), id, &step).map_err(Refused::Unfit)?;
            let found = version.manifest.tool(name);
            let Some((tool, access)) = found.and_then(|t| Some((t, t.workflow?))) else {
                return Err(Refused::Unfit(format!(
                    "L’action « {name} » n’est plus là."
                )));
            };
            // A type that changed under a name that stayed: the step cannot tell until it gives.
            let args = arguments(&tool.input, given).map_err(|faults| {
                tracing::warn!(extension = id, faults = faults.join(" ; "), "a step's arguments");
                Refused::Unfit(format!(
                    "L’action « {name} » de l’extension « {} » n’accepte pas ce que le workflow lui donne.",
                    version.manifest.title
                ))
            })?;
            let worker = self.worker().map_err(Refused::Failed)?.to_owned();
            // Under the step's own name, whatever its arguments: once per step and iteration.
            let writes = (access == Access::Write).then(|| Writes {
                then: Some(Then::Step),
                ..Writes::new(format!("workflow:{effect}"), name, &Value::Null)
            });
            let (function, now, path) = (name.to_owned(), self.now(), self.data(id));
            let root = self.root();
            let done = blocking(move || {
                let call = Call {
                    worker: &worker,
                    manifest: &version.manifest,
                    source: version.files.get(PROGRAM).map_or("", String::as_str),
                    function: &function,
                    args,
                    now: &now,
                    writes: writes.as_ref(),
                    root,
                    until,
                };
                let mut world = Closed::default();
                run(&call, &path, &mut world)
            })
            .await
            .map_err(|_| Refused::Failed("the call stopped".to_owned()))?;
            done.result.map_err(Refused::Failed)
        })
        .await
    }
}
