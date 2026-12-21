//! PROTOTYPE: the application services behind the assistant-poc server: the state and its
//! persistence, manual runs, proposals and their approval, mail reading and replay, the morning
//! digest and questions about the saved mails.
//!
//! Nothing here speaks HTTP. Each service answers a [`Reply`]: the JSON body of a success, or a
//! [`Failure`] whose [`ErrorKind`] the server maps to a status and whose body it sends as is.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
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
    /// The request conflicts with the current state (operation already running, superseded
    /// proposal, disabled workflow, ambiguous workflow id).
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
pub const CAPABILITIES: &[&str] = &[
    "task_actions",
    "workflow_toggle",
    "conversation",
    "ask",
    "busy_state",
    "mail_reclassify",
];

/// The long operations that run one at a time each: a second request for an operation already
/// running is refused with [`ErrorKind::Conflict`], while different operations may run together.
/// Every state response says which are running, under `busy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// `POST /api/read-mail`: reads Thunderbird, then classifies each mail with the model.
    ReadMail,
    /// `POST /api/ask`.
    Ask,
    /// `POST /api/digest`.
    Digest,
    /// `POST /api/propose`, a first request or a refinement alike.
    Propose,
}

impl Operation {
    const ALL: [Operation; 4] = [
        Operation::ReadMail,
        Operation::Ask,
        Operation::Digest,
        Operation::Propose,
    ];

    /// The name the page reads, in `busy` and in the `operation` of a refusal.
    pub fn name(self) -> &'static str {
        match self {
            Operation::ReadMail => "read_mail",
            Operation::Ask => "ask",
            Operation::Digest => "digest",
            Operation::Propose => "propose",
        }
    }

    fn busy_message(self) -> &'static str {
        match self {
            Operation::ReadMail => {
                "Une lecture des mails est déjà en cours ; réessayez quand elle sera terminée."
            }
            Operation::Ask => {
                "Une question est déjà en cours ; réessayez quand la réponse sera arrivée."
            }
            Operation::Digest => {
                "Un résumé est déjà en préparation ; réessayez quand il sera prêt."
            }
            Operation::Propose => {
                "Une proposition est déjà en préparation ; réessayez quand elle sera prête."
            }
        }
    }
}

/// One flag per [`Operation`], set while a request for it runs. Plain atomics rather than a lock:
/// nothing waits on them, and reading them never blocks a request.
#[derive(Default)]
struct Busy([AtomicBool; 4]);

impl Busy {
    fn flag(&self, operation: Operation) -> &AtomicBool {
        &self.0[operation as usize]
    }

    fn view(&self) -> JsonValue {
        let mut busy = serde_json::Map::new();
        for operation in Operation::ALL {
            busy.insert(
                operation.name().into(),
                json!(self.flag(operation).load(Ordering::Acquire)),
            );
        }
        JsonValue::Object(busy)
    }
}

/// Marks its operation as running until dropped, so the flag is cleared however the request
/// ends: answered, failed, cancelled by a client that went away (the server drops the request's
/// future), or panicked.
pub(crate) struct OperationGuard {
    busy: Arc<Busy>,
    operation: Operation,
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        self.busy
            .flag(self.operation)
            .store(false, Ordering::Release);
    }
}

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
    busy: Arc<Busy>,
    pub model: Option<Model>,
    pub mail_config: Option<assistant_poc_mail::MailConfig>,
}

struct ServerState {
    app: AppState,
    generation: u64,
    pending: Option<Pending>,
    /// The latest replacements, `(old, new)` proposal ids, newest last and at most
    /// [`SUPERSEDED_KEPT`]: a decision or a correction aimed at an old id is then refused with
    /// the id that replaced it. Not saved: after a restart no proposal is pending at all.
    superseded: std::collections::VecDeque<(u64, u64)>,
    /// The latest invalid proposals, at most [`SUPERSEDED_KEPT`]: never pending, so a decision
    /// on one is refused as invalid rather than as unknown. Not saved.
    invalid: std::collections::VecDeque<u64>,
    processed: HashSet<(u64, String)>,
    latest_approved: Option<(String, u64)>,
    /// `None` only in tests that do not exercise persistence; [`App::open`] always has a store.
    store: Option<assistant_poc_store::Store>,
    /// The time stamped on logged events and used as the end of the digest window; the system
    /// clock outside tests.
    clock: Clock,
}

type Clock = Arc<dyn Fn() -> time::OffsetDateTime + Send + Sync>;

impl ServerState {
    /// The latest proposal that replaced `id`, following the chain of replacements.
    fn replaced_by(&self, id: u64) -> Option<u64> {
        let mut current = id;
        let mut found = None;
        while let Some(&(_, new)) = self.superseded.iter().find(|(old, _)| *old == current) {
            found = Some(new);
            current = new;
        }
        found
    }

    /// Refuses a correction of `old` unless it is the pending proposal; the message tells the
    /// model which id to correct instead.
    fn replaceable(&self, old: u64) -> Result<(), Failure> {
        let pending = self.pending.as_ref().map(|p| p.id);
        if pending == Some(old) {
            return Ok(());
        }
        let instead = match pending {
            Some(id) => format!(
                " La proposition en attente est la n° {id} : corrigez-la avec replaces: {id}."
            ),
            None => " Aucune proposition n'est en attente : proposez sans replaces.".to_owned(),
        };
        let why = match self.replaced_by(old) {
            Some(new) => format!("La proposition n° {old} a déjà été remplacée par la n° {new}."),
            None => format!(
                "La proposition n° {old} n'est pas en attente (déjà approuvée ou refusée, inconnue, ou perdue au redémarrage du serveur)."
            ),
        };
        Err(Failure {
            kind: ErrorKind::Conflict,
            body: json!({"error": format!("{why}{instead}"), "replaces": old}),
        })
    }
}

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
    /// The pending proposal this request corrects. It stays pending, and approvable, until the
    /// correction is saved; it then becomes superseded and only the new one can be decided.
    #[serde(default)]
    replaces: Option<u64>,
}

/// How many replacements [`ServerState::superseded`] remembers.
const SUPERSEDED_KEPT: usize = 64;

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
    // The model's text is never quoted: it may echo mail it was shown.
    let Ok(value) = assistant_poc_model::parse_json(content) else {
        return (
            String::new(),
            None,
            vec![
                "la réponse n'est pas un objet JSON complet ; renvoie uniquement l'objet {\"explanation\": …, \"workflow\": …}".into(),
            ],
        );
    };
    let explanation = value["explanation"].as_str().unwrap_or("").to_string();
    let mut errors = Vec::new();
    if explanation.trim().is_empty() {
        errors.push("explanation manque : une courte explication en français".into());
    }
    if value.get("workflow").is_none_or(JsonValue::is_null) {
        errors.push("workflow manque".into());
        return (explanation, None, errors);
    }
    let shape = engine::shape_errors(&value["workflow"]);
    if !shape.is_empty() {
        errors.extend(shape);
        return (explanation, None, errors);
    }
    let workflow = match serde_json::from_value::<Workflow>(value["workflow"].clone()) {
        Ok(workflow) => {
            errors.extend(engine::validate(&workflow));
            Some(workflow)
        }
        Err(_) => {
            errors.push("workflow illisible au format attendu".into());
            None
        }
    };
    (explanation, workflow, errors)
}

/// The repair request sent once after an answer that is not a valid proposal: every error, and
/// what to send back.
fn repair_request(errors: &[String]) -> String {
    format!(
        "Ta réponse n'est pas une proposition valide. Corrige exactement ces points, garde le reste, \
         et renvoie uniquement l'objet JSON complet {{\"explanation\": …, \"workflow\": …}} :\n- {}",
        errors.join("\n- ")
    )
}

/// What the model is told to do after an invalid proposal; `pending` is the proposal still
/// waiting for the owner, if any.
fn invalid_next_step(id: u64, errors: &[String], pending: Option<u64>) -> String {
    let kept = match pending {
        Some(p) => format!(" La proposition n° {p} reste en attente, inchangée."),
        None => String::new(),
    };
    let again = match pending {
        Some(p) => format!(
            " Pour corriger la proposition n° {p}, rappelle workflow_propose avec replaces: {p} ; sinon, sans replaces."
        ),
        None => " Rappelle workflow_propose sans replaces.".to_owned(),
    };
    format!(
        "La proposition n° {id} est invalide : elle n'est pas en attente et le propriétaire ne peut pas l'approuver.{kept} \
         Décris dans le message de workflow_propose la correction de chacun de ces points : {}.{again}",
        errors.join(" ; ")
    )
}

/// The assistant's message for a proposal that came without an explanation.
const INVALID_REPLY: &str = "Proposition sans explication ; voir les erreurs de la proposition.";

/// The assistant's message for a proposal still invalid after the repair round: it is never
/// pending, and the model's explanation of a rule that does not hold is not kept.
const INVALID_PROPOSAL_REPLY: &str =
    "Proposition invalide : elle n'a pas été soumise à approbation ; voir ses erreurs.";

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
            busy: Arc::default(),
            model,
            mail_config,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ServerState> {
        self.state.lock().expect("state lock poisoned")
    }

    /// `GET /api/state`: the current view (see [`App::view_of`]).
    pub fn view(&self) -> JsonValue {
        self.view_of(&self.lock().app)
    }

    /// The state as every route answers it: [`AppState::view`] plus `busy`, which operations are
    /// running at this moment.
    fn view_of(&self, app: &AppState) -> JsonValue {
        let mut view = app.view();
        view["busy"] = self.busy.view();
        view
    }

    /// Marks `operation` as running, or refuses with [`ErrorKind::Conflict`] and the operation's
    /// name if it already is. Taken before anything else the request does, so a refused request
    /// changes nothing, reads nothing and calls no model.
    pub(crate) fn begin(&self, operation: Operation) -> Result<OperationGuard, Failure> {
        self.busy
            .flag(operation)
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Failure {
                kind: ErrorKind::Conflict,
                body: json!({"error": operation.busy_message(), "operation": operation.name()}),
            })?;
        Ok(OperationGuard {
            busy: self.busy.clone(),
            operation,
        })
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
        Ok(self.view_of(&state.app))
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
            Some(false) => Ok(self.view_of(&state.app)),
            Some(true) => {
                state
                    .persist(checkpoint, "owner", Vec::new())
                    .map_err(persist_failed)?;
                Ok(self.view_of(&state.app))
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
    /// answers [`ErrorKind::Internal`] and changes nothing more. A request made while another
    /// runs is refused as busy before any of this (see [`App::begin`]).
    ///
    /// The pending proposal stays pending until a valid proposal is saved in its place: a
    /// refused request, a model or write failure, or an answer still invalid after the one repair
    /// round leaves it as it was. An invalid answer is returned with `status: "invalid"` and a
    /// `next_step` for the model, its id written with its message, and is never pending.
    /// With `replaces`, the request must name the pending proposal ([`ErrorKind::Conflict`]
    /// otherwise, naming the id that replaced it when known, and nothing is stored); if the
    /// owner decides on that proposal meanwhile, the correction is refused. A valid correction
    /// supersedes it and the answer carries `replaces`.
    pub async fn propose(&self, request: ProposeRequest) -> Reply {
        let _running = self.begin(Operation::Propose)?;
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
            if let Some(old) = request.replaces {
                state.replaceable(old)?;
            }
            if let Some((kind, error)) = refused {
                return Err(Failure::new(kind, error));
            }
            state
                .say(Role::Owner, &request.message, None)
                .map_err(persist_failed)?;
            state.generation += 1;
            // The pending proposal stays pending until a valid proposal is saved in its place.
            let previous = state.pending.as_ref().map(|p| (p.id, p.workflow.clone()));
            (state.generation, previous)
        };
        let model = self
            .model
            .as_ref()
            .expect("a refused request returned above");
        let mut messages = vec![json!({"role":"system","content":SYSTEM_PROMPT})];
        if let Some((_, Some(previous))) = &previous {
            messages.push(json!({"role":"user","content":format!(
                "Voici la proposition actuelle : {}\nModifie-la selon cette demande, en conservant le reste : {}",
                serde_json::to_string(previous).expect("workflow is serializable"), request.message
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
            messages.push(json!({"role":"user","content":repair_request(&result.2)}));
        }
        let (explanation, workflow, errors) = result;
        let mut state = self.lock();
        // Unreachable while the busy guard keeps proposals one at a time; kept so that an answer
        // can never install a proposal that a newer request replaced.
        if state.generation != id {
            return Err(Failure::new(
                ErrorKind::Conflict,
                "Cette proposition a été remplacée par une demande plus récente.",
            ));
        }
        // The owner may have approved or refused the proposal being corrected while the model
        // answered: the correction then replaces nothing and is not kept.
        if let Some(old) = request.replaces
            && state.pending.as_ref().map(|p| p.id) != Some(old)
        {
            return Err(Failure::new(
                ErrorKind::Conflict,
                &format!(
                    "La proposition n° {old} a été décidée pendant sa correction ; rien n'a été remplacé."
                ),
            ));
        }
        if !errors.is_empty() {
            // Never pending: the owner is never offered an invalid rule, and the proposal it was
            // meant to replace stays as it was. Its id is still written with its message, so it
            // is never handed out again.
            state
                .say_proposal(INVALID_PROPOSAL_REPLY, id)
                .map_err(persist_failed)?;
            state.invalid.push_back(id);
            while state.invalid.len() > SUPERSEDED_KEPT {
                state.invalid.pop_front();
            }
            let pending = state.pending.as_ref().map(|p| p.id);
            return Ok(
                json!({"explanation": explanation, "workflow": workflow, "errors": errors,
                "proposal_id": id, "status": "invalid",
                "next_step": invalid_next_step(id, &errors, pending)}),
            );
        }
        // The model's answers were already checked for the credential; the explanation is the
        // only part kept, never the workflow or the messages sent.
        let reply = if explanation.trim().is_empty() {
            INVALID_REPLY
        } else {
            explanation.as_str()
        };
        state.say_proposal(reply, id).map_err(persist_failed)?;
        // The proposal this one follows is superseded, unless the owner decided on it meanwhile.
        if let Some((old, _)) = previous
            && state.pending.as_ref().is_some_and(|p| p.id == old)
        {
            state.superseded.push_back((old, id));
            while state.superseded.len() > SUPERSEDED_KEPT {
                state.superseded.pop_front();
            }
        }
        state.pending = Some(Pending {
            id,
            workflow: workflow.clone(),
            valid: true,
        });
        let mut body = json!({"explanation":explanation,"workflow":workflow,"errors":errors,
            "proposal_id":id,"status":"pending"});
        if let Some(old) = request.replaces {
            body["replaces"] = json!(old);
        }
        Ok(body)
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
            if state.invalid.contains(&decision.proposal_id) {
                return Err(Failure::new(
                    ErrorKind::Conflict,
                    "Cette proposition est invalide : elle n'a jamais été en attente et ne peut être ni approuvée ni refusée.",
                ));
            }
            return Err(match state.replaced_by(decision.proposal_id) {
                Some(new) => Failure::new(
                    ErrorKind::Conflict,
                    &format!(
                        "Cette proposition a été remplacée par la proposition n° {new} ; elle ne peut plus être décidée."
                    ),
                ),
                None => Failure::new(
                    ErrorKind::Conflict,
                    "Cette proposition n'est plus disponible.",
                ),
            });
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
        Ok(self.view_of(&state.app))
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
        Ok(self.view_of(&state.app))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn bare() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let store = assistant_poc_store::Store::open(&dir.path().join("s.sqlite3")).unwrap();
        let app = App::open(store, None, None).unwrap();
        (dir, app)
    }

    #[test]
    fn an_operation_runs_once_at_a_time_and_others_run_beside_it() {
        let (_dir, app) = bare();
        let all_idle = json!({"read_mail": false, "ask": false, "digest": false, "propose": false});
        assert_eq!(app.view()["busy"], all_idle);
        let reading = app.begin(Operation::ReadMail).unwrap();
        let refused = app.begin(Operation::ReadMail).err().unwrap();
        assert_eq!(refused.kind, ErrorKind::Conflict);
        assert_eq!(refused.body["operation"], "read_mail");
        assert!(
            refused.body["error"]
                .as_str()
                .unwrap()
                .contains("déjà en cours")
        );
        // A clone shares the flags, as every request does.
        assert!(app.clone().begin(Operation::ReadMail).is_err());
        let asking = app.begin(Operation::Ask).unwrap();
        assert_eq!(
            app.view()["busy"],
            json!({"read_mail": true, "ask": true, "digest": false, "propose": false})
        );
        drop(reading);
        assert_eq!(app.view()["busy"]["read_mail"], false);
        assert_eq!(app.view()["busy"]["ask"], true);
        drop(asking);
        assert_eq!(app.view()["busy"], all_idle);
        assert!(
            app.view()["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("busy_state"))
        );
    }

    #[test]
    fn a_panic_while_running_clears_the_flag() {
        let (_dir, app) = bare();
        let held = app.clone();
        let result = std::thread::spawn(move || {
            let _running = held.begin(Operation::Digest).unwrap();
            panic!("the digest failed");
        })
        .join();
        assert!(result.is_err());
        assert_eq!(app.view()["busy"]["digest"], false);
        assert!(app.begin(Operation::Digest).is_ok());
    }

    #[cfg(unix)]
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
