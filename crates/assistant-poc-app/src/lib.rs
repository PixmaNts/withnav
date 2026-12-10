//! PROTOTYPE: the application services behind the assistant-poc server: the state and its
//! persistence, manual runs, proposals and their approval, mail reading and replay, the morning
//! digest and questions about the saved mails.
//!
//! Nothing here speaks HTTP. Each service answers a [`Reply`]: the JSON body of a success, or a
//! [`Failure`] whose [`ErrorKind`] the server maps to a status and whose body it sends as is.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use assistant_poc_model::Model;
use assistant_poc_store::Role;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

use assistant_poc_engine::{self as engine, Workflow};

mod ask;
mod digest;
mod mail;
mod persist;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use mail::{CLASSIFICATION_FAILED, MailResult, ReadRequest, config_from_env};

/// What kind of refusal or failure a service answered; the server picks the status from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The request itself is invalid or holds the model credential.
    BadRequest,
    /// The task or workflow named does not exist.
    NotFound,
    /// The request conflicts with the current state (superseded proposal, disabled workflow,
    /// ambiguous workflow id).
    Conflict,
    /// The state file could not be read or written, or saved data holds the credential.
    Internal,
    /// The model or Thunderbird failed.
    BadGateway,
    /// No model or no mail configuration.
    Unavailable,
}

/// A refused or failed request: its kind and the exact JSON body to answer, which always has an
/// `error` text and may carry more (`sent_to_model`, `kinds`).
#[derive(Debug)]
pub struct Failure {
    pub kind: ErrorKind,
    pub body: JsonValue,
}

impl Failure {
    pub fn new(kind: ErrorKind, message: &str) -> Self {
        Self {
            kind,
            body: json!({ "error": message }),
        }
    }
}

/// The answer of a service: the body of a success or a [`Failure`].
pub type Reply = Result<JsonValue, Failure>;

#[derive(Clone, Default, Serialize)]
pub struct AppState {
    /// Flattened so that `/api/state` keeps `workflows`, `outbox`, `tasks` and `trace` at the top
    /// level, where the page and the smoke tests read them.
    #[serde(flatten)]
    pub engine: engine::State,
    pub model_configured: bool,
    pub mails: Vec<mail::MailResult>,
    /// Kept beside the entries rather than in them, so that the saved tasks and notifications
    /// (which the digest reads) stay as the engine wrote them; [`AppState::view`] adds them.
    #[serde(skip)]
    pub times: assistant_poc_store::Times,
    /// The revision (proposal id) each approved workflow kind was approved under: it keys the
    /// replay marks and the run counts, since workflow ids are not unique.
    #[serde(skip)]
    pub revisions: HashMap<String, u64>,
}

/// The optional features this server implements, listed in every state response so the page shows
/// a control only when the server behind it supports it (an older server sends no list, which the
/// page reads as none). Only ever extended: removing an entry hides a control existing pages rely on.
pub const CAPABILITIES: &[&str] = &["task_actions", "workflow_toggle", "conversation", "ask"];

impl AppState {
    /// The state as every route returns it: the saved entries, the owner's switch on each
    /// workflow, the times the event log recorded for them (see [`assistant_poc_store::Times`])
    /// and the server's [`CAPABILITIES`].
    pub fn view(&self) -> JsonValue {
        let mut view = serde_json::to_value(self).expect("state is serializable");
        let ids: Vec<&str> = self.mails.iter().map(mail::MailResult::id).collect();
        let revisions: Vec<u64> = self
            .engine
            .workflows
            .iter()
            .map(|w| self.revision(&w.kind))
            .collect();
        if let Some(workflows) = view["workflows"].as_array_mut() {
            for (workflow, served) in self.engine.workflows.iter().zip(workflows) {
                served["enabled"] = json!(engine::is_enabled(&self.engine, &workflow.kind));
            }
        }
        self.times.annotate(&mut view, &ids, &revisions);
        if let Some(mails) = view["mails"].as_array_mut() {
            for (mail, served) in self.mails.iter().zip(mails) {
                served["id"] = json!(mail.public_id());
                served["classification_failed"] = json!(mail.classification_failed());
            }
        }
        // Tasks created by a manual run, or saved before mails were linked, have no source.
        if let Some(tasks) = view["tasks"].as_array_mut() {
            for task in tasks {
                if task.get("source_mail_id").is_none() {
                    task["source_mail_id"] = JsonValue::Null;
                }
            }
        }
        view["capabilities"] = json!(CAPABILITIES);
        view
    }

    /// The revision the workflow of `kind` was approved under; 0 only for a workflow saved
    /// without one, which no proposal id can equal.
    pub fn revision(&self, kind: &str) -> u64 {
        self.revisions.get(kind).copied().unwrap_or(0)
    }

    /// The `workflow_run` event for the run of the workflow of `kind` that just ended: it counts
    /// every invocation, failed or not, and `error` says which.
    pub fn run_event(&self, kind: &str) -> (&'static str, JsonValue) {
        let id = self
            .engine
            .workflows
            .iter()
            .find(|w| w.kind == kind)
            .map(|w| w.id.clone());
        let error = self.engine.trace.iter().any(|e| e["status"] == "error");
        (
            "workflow_run",
            json!({"kind": kind, "revision": self.revision(kind), "workflow_id": id,
                "error": error}),
        )
    }
}

/// The application: the state shared by every request, the model and the mail configuration.
/// Cheap to clone; clones share the same state. The state lock is never held across an await.
#[derive(Clone)]
pub struct App {
    state: Arc<Mutex<ServerState>>,
    pub model: Option<Model>,
    pub mail_config: Option<assistant_poc_mail::MailConfig>,
}

struct ServerState {
    app: AppState,
    generation: u64,
    pending: Option<Pending>,
    processed: HashSet<(u64, String)>,
    latest_approved: Option<(String, u64)>,
    /// `None` only in tests that do not exercise persistence; [`App::open`] always has a store.
    store: Option<assistant_poc_store::Store>,
    /// The time stamped on logged events and used as the end of the digest window; the system
    /// clock outside tests.
    clock: Clock,
}

type Clock = Arc<dyn Fn() -> time::OffsetDateTime + Send + Sync>;

struct Pending {
    id: u64,
    workflow: Option<Workflow>,
    valid: bool,
}

#[derive(Deserialize)]
pub struct RunRequest {
    kind: String,
    payload: JsonValue,
}

#[derive(Deserialize)]
pub struct ProposeRequest {
    message: String,
}

#[derive(Deserialize)]
pub struct Decision {
    proposal_id: u64,
}

const SYSTEM_PROMPT: &str = r#"Tu es l'assistant d'un prototype. Réponds uniquement avec un objet JSON {"explanation":"courte explication en français","workflow":{...}} sans markdown.
Un workflow a id, name, kind (chaînes), schema (JSON Schema objet de l'événement) et steps (liste non vide). Chaque étape a id, when (expression N0 booléenne ou null), tool et args (objet).
Les seuls types d'événement émis sont mail, invoice, receipt. Pour tout mail, utilise kind mail, dont les champs sont sender, subject, date, body_excerpt (chaînes), is_invoice, is_payment_receipt (booléens ou null), amount (nombre ou null), currency, vendor, due_date (chaînes ou null). Une facture émet aussi invoice avec amount (nombre), vendor (chaîne), currency (chaîne ou null), subject et sender (chaînes). Un reçu émet aussi receipt avec task_id (chaîne), amount, vendor, currency, subject et sender ; task_id vaut une chaîne vide si aucun paiement ne correspond. Pour les montants utilise le type JSON Schema number. Déclare dans schema les propriétés utilisées et leurs vrais types. Pour filtrer un mail, par exemple "'Relevé de compte disponible' in fields.subject" ou "'banque' in fields.sender.lower()".
Outils simulés seulement : notify(owner: chaîne, text: chaîne), create_task(title: chaîne, amount: nombre optionnel, vendor: chaîne optionnelle), complete_task(task_id: chaîne). N'invente jamais amount ou vendor lorsqu'ils sont inconnus : omets-les. Les arguments sont des valeurs JSON littérales ou {"n0":"expression"} pour lire l'événement. Exemple : {"n0":"fields.amount"}. Les conditions sont des expressions N0, par exemple fields.amount > 100. Les propriétés utilisées doivent être déclarées et requises dans schema. Les chaînes N0 s'écrivent entre apostrophes. Chaque étape a sa propre condition ; une condition ne s'applique pas aux étapes suivantes.
Ne prétends pas envoyer, payer ou enregistrer quoi que ce soit : tout est simulé."#;

fn parse_proposal(content: &str) -> (String, Option<Workflow>, Vec<String>) {
    let value = match assistant_poc_model::parse_json(content) {
        Ok(v) => v,
        Err(e) => {
            return (
                String::new(),
                None,
                vec![format!("Réponse JSON invalide : {e}")],
            );
        }
    };
    let explanation = value["explanation"].as_str().unwrap_or("").to_string();
    let mut errors = Vec::new();
    if explanation.trim().is_empty() {
        errors.push("L'explication est absente.".into());
    }
    let workflow = match serde_json::from_value::<Workflow>(value["workflow"].clone()) {
        Ok(workflow) => {
            errors.extend(engine::validate(&workflow));
            Some(workflow)
        }
        Err(e) => {
            errors.push(format!("Workflow invalide : {e}"));
            None
        }
    };
    (explanation, workflow, errors)
}

/// The assistant's message for a proposal that came without an explanation.
const INVALID_REPLY: &str = "Proposition sans explication ; voir les erreurs de la proposition.";

/// The answer to a request that would run a workflow the owner disabled: nothing ran.
fn workflow_disabled() -> Failure {
    Failure::new(
        ErrorKind::Conflict,
        "Ce workflow est désactivé ; activez-le pour l'exécuter.",
    )
}

fn persist_failed(error: String) -> Failure {
    Failure::new(ErrorKind::Internal, &error)
}

impl App {
    /// Restores the state saved in `store` (see [`ServerState::restore`]); an error means the
    /// file holds data the server must not run on.
    pub fn open(
        store: assistant_poc_store::Store,
        model: Option<Model>,
        mail_config: Option<assistant_poc_mail::MailConfig>,
    ) -> Result<Self, String> {
        let state = ServerState::restore(store, model.is_some())?;
        Ok(Self::from_state(state, model, mail_config))
    }

    fn from_state(
        state: ServerState,
        model: Option<Model>,
        mail_config: Option<assistant_poc_mail::MailConfig>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
            model,
            mail_config,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ServerState> {
        self.state.lock().expect("state lock poisoned")
    }

    /// `GET /api/state`: the current view (see [`AppState::view`]).
    pub fn view(&self) -> JsonValue {
        self.lock().app.view()
    }

    /// `POST /api/run`: runs the approved workflow of the event's kind on its payload, by hand.
    pub fn run(&self, request: RunRequest) -> Reply {
        if self
            .model
            .as_ref()
            .is_some_and(|model| model.leaks(&request.kind) || model.leaks_json(&request.payload))
        {
            return Err(Failure::new(
                ErrorKind::BadRequest,
                "L'événement contient une donnée confidentielle.",
            ));
        }
        let mut state = self.lock();
        let checkpoint = state.checkpoint();
        let mut runs = Vec::new();
        match engine::run(&mut state.app.engine, &request.kind, &request.payload) {
            engine::Outcome::Disabled => return Err(workflow_disabled()),
            engine::Outcome::Ran => runs.push(state.app.run_event(&request.kind)),
            engine::Outcome::NoWorkflow => {}
        }
        state
            .persist(checkpoint, "manual", runs)
            .map_err(persist_failed)?;
        Ok(state.app.view())
    }

    /// `POST /api/tasks/{id}/done` and `/reopen`: the owner closes or reopens a task by hand.
    /// Asking for the status the task already has changes and logs nothing, so the first close
    /// keeps its time; each real change is saved with its time, tagged `owner`.
    pub fn set_task(&self, id: &str, done: bool) -> Reply {
        let mut state = self.lock();
        let checkpoint = state.checkpoint();
        match engine::set_task_done(&mut state.app.engine, id, done) {
            None => Err(Failure::new(
                ErrorKind::NotFound,
                "Cette tâche n'existe pas.",
            )),
            Some(false) => Ok(state.app.view()),
            Some(true) => {
                state
                    .persist(checkpoint, "owner", Vec::new())
                    .map_err(persist_failed)?;
                Ok(state.app.view())
            }
        }
    }

    /// `POST /api/propose`. A valid request (a model is configured, the message is not empty
    /// and holds no credential) is appended to the conversation as the owner's message before
    /// the model is asked, in the same lock as the generation that supersedes older requests, so
    /// messages keep the order of the requests. The reply is appended once the model answered,
    /// only if no newer request superseded this one: the proposal's explanation with its
    /// `proposal_id`, or the model's error message (fixed French text that never quotes the
    /// model). A request refused before reaching the model stores nothing. A failed write
    /// answers [`ErrorKind::Internal`] and changes nothing more.
    pub async fn propose(&self, request: ProposeRequest) -> Reply {
        let refused = match &self.model {
            None => Some((ErrorKind::Unavailable, "Aucun modèle configuré.")),
            Some(_) if request.message.trim().is_empty() => {
                Some((ErrorKind::BadRequest, "Écrivez une demande."))
            }
            Some(model) if model.leaks(&request.message) => Some((
                ErrorKind::BadRequest,
                "La demande contient une donnée confidentielle.",
            )),
            Some(_) => None,
        };
        let (id, previous) = {
            let mut state = self.lock();
            if refused.is_none() {
                state
                    .say(Role::Owner, &request.message, None)
                    .map_err(persist_failed)?;
            }
            // Any request, even a refused one, supersedes the pending proposal, as before the
            // conversation was kept.
            state.generation += 1;
            let previous = state.pending.take().and_then(|pending| pending.workflow);
            (state.generation, previous)
        };
        if let Some((kind, error)) = refused {
            return Err(Failure::new(kind, error));
        }
        let model = self
            .model
            .as_ref()
            .expect("a refused request returned above");
        let mut messages = vec![json!({"role":"system","content":SYSTEM_PROMPT})];
        if let Some(previous) = previous {
            messages.push(json!({"role":"user","content":format!(
                "Voici la proposition actuelle : {}\nModifie-la selon cette demande, en conservant le reste : {}",
                serde_json::to_string(&previous).expect("workflow is serializable"), request.message
            )}));
        } else {
            messages.push(json!({"role":"user","content":request.message}));
        }
        let mut result = (String::new(), None, Vec::new());
        for attempt in 0..2 {
            let content = match model.completion(&messages).await {
                Ok(content) => content,
                Err(error) => {
                    let state = self.lock();
                    if state.generation == id && !model.leaks(&error) {
                        state
                            .say(Role::Assistant, &error, None)
                            .map_err(persist_failed)?;
                    }
                    return Err(Failure::new(ErrorKind::BadGateway, &error));
                }
            };
            result = parse_proposal(&content);
            if result.2.is_empty() || attempt == 1 {
                break;
            }
            messages.push(json!({"role":"assistant","content":content}));
            messages.push(json!({"role":"user","content":format!("Corrige le workflow. Erreurs : {}", result.2.join("; "))}));
        }
        let (explanation, workflow, errors) = result;
        let mut state = self.lock();
        if state.generation != id {
            return Err(Failure::new(
                ErrorKind::Conflict,
                "Cette proposition a été remplacée par une demande plus récente.",
            ));
        }
        // The model's answers were already checked for the credential; the explanation is the
        // only part kept, never the workflow or the messages sent.
        let reply = if explanation.trim().is_empty() {
            INVALID_REPLY
        } else {
            explanation.as_str()
        };
        state
            .say(Role::Assistant, reply, Some(id))
            .map_err(persist_failed)?;
        state.pending = Some(Pending {
            id,
            workflow: workflow.clone(),
            valid: errors.is_empty(),
        });
        Ok(json!({"explanation":explanation,"workflow":workflow,"errors":errors,"proposal_id":id}))
    }

    /// `GET /api/conversation`: every message, oldest first, as the state file holds them.
    pub fn conversation(&self) -> Reply {
        let state = self.lock();
        let Some(store) = &state.store else {
            return Ok(json!({"messages": []}));
        };
        match store.conversation() {
            Ok(messages) => {
                let messages: Vec<JsonValue> = messages
                    .into_iter()
                    .map(|m| {
                        let mut message = json!({"role": m.role.as_str(), "text": m.text,
                            "at": assistant_poc_model::digest::rfc3339(m.at_ms)});
                        if let Some(id) = m.proposal_id {
                            message["proposal_id"] = json!(id);
                        }
                        message
                    })
                    .collect();
                Ok(json!({ "messages": messages }))
            }
            Err(error) => Err(Failure::new(
                ErrorKind::Internal,
                &format!("La conversation n'a pas pu être lue : {error}"),
            )),
        }
    }

    /// `POST /api/approve` (`approve`) and `/api/refuse`: decides on the pending proposal.
    pub fn decide(&self, decision: Decision, approve: bool) -> Reply {
        let mut state = self.lock();
        let Some(pending) = state
            .pending
            .as_ref()
            .filter(|p| p.id == decision.proposal_id)
        else {
            return Err(Failure::new(
                ErrorKind::Conflict,
                "Cette proposition n'est plus disponible.",
            ));
        };
        if approve && !pending.valid {
            return Err(Failure::new(
                ErrorKind::BadRequest,
                "Cette proposition est invalide et ne peut pas être activée.",
            ));
        }
        let pending = state.pending.take().expect("pending proposal was checked");
        if approve && let Some(workflow) = pending.workflow {
            let checkpoint = state.checkpoint();
            let kind = workflow.kind.clone();
            engine::install(&mut state.app.engine, workflow.clone());
            state.app.revisions.insert(kind.clone(), pending.id);
            state.latest_approved = Some((kind, pending.id));
            if let Err(error) = state.persist(checkpoint, "approval", Vec::new()) {
                // Keep the proposal so that approval can be retried once the file is writable
                // again.
                state.pending = Some(Pending {
                    id: pending.id,
                    workflow: Some(workflow),
                    valid: pending.valid,
                });
                return Err(persist_failed(error));
            }
        }
        Ok(state.app.view())
    }

    /// `POST /api/workflows/{id}/enable` and `/disable`: the owner turns a workflow on or off.
    /// The id must name exactly one approved workflow ([`ErrorKind::NotFound`] if none,
    /// [`ErrorKind::Conflict`] with `kinds` if several, since ids are not unique). Asking for
    /// the current setting changes and logs nothing; a real change is saved with a
    /// `workflow_enabled` or `workflow_disabled` event tagged `owner`. The revision and the
    /// replay marks stay as they are, so enabling again acts only on mails not yet processed.
    pub fn set_workflow(&self, id: &str, enabled: bool) -> Reply {
        let mut state = self.lock();
        let kinds = engine::kinds_with_id(&state.app.engine, id);
        let kind = match kinds.as_slice() {
            [] => {
                return Err(Failure::new(
                    ErrorKind::NotFound,
                    "Aucun workflow approuvé ne porte cet identifiant.",
                ));
            }
            [kind] => kind.clone(),
            _ => {
                return Err(Failure {
                    kind: ErrorKind::Conflict,
                    body: json!({"error":"Plusieurs workflows portent cet identifiant.",
                        "kinds": kinds}),
                });
            }
        };
        let checkpoint = state.checkpoint();
        if engine::set_enabled(&mut state.app.engine, &kind, enabled) {
            let event = if enabled {
                "workflow_enabled"
            } else {
                "workflow_disabled"
            };
            let data =
                json!({"kind": kind, "revision": state.app.revision(&kind), "workflow_id": id});
            state
                .persist(checkpoint, "owner", vec![(event, data)])
                .map_err(persist_failed)?;
        }
        Ok(state.app.view())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn failed_save_is_reported_and_undone() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("state");
        let store = assistant_poc_store::Store::open(&folder.join("state.sqlite3")).unwrap();
        let mut state = ServerState::restore(store, false).unwrap();
        let checkpoint = state.checkpoint();
        state.app.engine.workflows = engine::examples();
        state.persist(checkpoint, "manual", Vec::new()).unwrap();
        let app = App::from_state(state, None, None);
        // SQLite cannot create its rollback journal in a read-only directory, so the save fails.
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::write(folder.join("probe"), b"").is_ok() {
            // Running as root: directory permissions do not apply, nothing to observe.
            return;
        }
        let request = RunRequest {
            kind: "invoice".into(),
            payload: json!({"amount": 125, "vendor": "Acme"}),
        };
        let result = app.run(request);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Internal);
        assert!(
            failure.body["error"].as_str().unwrap().contains("annulée"),
            "{}",
            failure.body
        );
        let state = app.lock();
        assert!(state.app.engine.tasks.is_empty() && state.app.engine.outbox.is_empty());
        assert!(state.app.engine.trace.is_empty());
    }
}
