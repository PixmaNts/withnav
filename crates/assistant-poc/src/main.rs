use std::{
    collections::{HashMap, HashSet},
    env,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use assistant_poc_model::Model;
use assistant_poc_store::Role;
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

use assistant_poc_engine::{self as engine, Workflow};

#[cfg(test)]
mod api_tests;
mod ask;
mod digest;
mod mail;
mod persist;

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

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<ServerState>>,
    model: Option<Model>,
    mail_config: Option<assistant_poc_mail::MailConfig>,
}

struct ServerState {
    app: AppState,
    generation: u64,
    pending: Option<Pending>,
    processed: HashSet<(u64, String)>,
    latest_approved: Option<(String, u64)>,
    /// `None` only in tests that do not exercise persistence; `main` always opens the store.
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
struct RunRequest {
    kind: String,
    payload: JsonValue,
}

async fn state(State(shared): State<Shared>) -> Json<JsonValue> {
    Json(shared.state.lock().expect("state lock poisoned").app.view())
}

async fn run(
    State(shared): State<Shared>,
    Json(request): Json<RunRequest>,
) -> (StatusCode, Json<JsonValue>) {
    if shared
        .model
        .as_ref()
        .is_some_and(|model| model.leaks(&request.kind) || model.leaks_json(&request.payload))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"L'événement contient une donnée confidentielle."})),
        );
    }
    let mut state = shared.state.lock().expect("state lock poisoned");
    let checkpoint = state.checkpoint();
    let mut runs = Vec::new();
    match engine::run(&mut state.app.engine, &request.kind, &request.payload) {
        engine::Outcome::Disabled => return workflow_disabled(),
        engine::Outcome::Ran => runs.push(state.app.run_event(&request.kind)),
        engine::Outcome::NoWorkflow => {}
    }
    if let Err(error) = state.persist(checkpoint, "manual", runs) {
        return persist_failed(error);
    }
    (StatusCode::OK, Json(state.app.view()))
}

/// `POST /api/tasks/{id}/done` and `/reopen`: the owner closes or reopens a task by hand. Asking
/// for the status the task already has changes and logs nothing, so the first close keeps its
/// time; each real change is saved with its time, tagged `owner`.
async fn set_task(shared: Shared, id: String, done: bool) -> (StatusCode, Json<JsonValue>) {
    let mut state = shared.state.lock().expect("state lock poisoned");
    let checkpoint = state.checkpoint();
    match engine::set_task_done(&mut state.app.engine, &id, done) {
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"Cette tâche n'existe pas."})),
        ),
        Some(false) => (StatusCode::OK, Json(state.app.view())),
        Some(true) => {
            if let Err(error) = state.persist(checkpoint, "owner", Vec::new()) {
                return persist_failed(error);
            }
            (StatusCode::OK, Json(state.app.view()))
        }
    }
}

async fn task_done(State(shared): State<Shared>, Path(id): Path<String>) -> impl IntoResponse {
    set_task(shared, id, true).await
}

async fn task_reopen(State(shared): State<Shared>, Path(id): Path<String>) -> impl IntoResponse {
    set_task(shared, id, false).await
}

#[derive(Deserialize)]
struct ProposeRequest {
    message: String,
}

#[derive(Deserialize)]
struct Decision {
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

/// `POST /api/propose`. A valid request (a model is configured, the message is not empty and
/// holds no credential) is appended to the conversation as the owner's message before the model
/// is asked, in the same lock as the generation that supersedes older requests, so messages keep
/// the order of the requests. The reply is appended once the model answered, only if no newer
/// request superseded this one: the proposal's explanation with its `proposal_id`, or the
/// model's error message (fixed French text that never quotes the model). A request refused
/// before reaching the model stores nothing. A failed write answers 500 and changes nothing more.
async fn propose(
    State(shared): State<Shared>,
    Json(request): Json<ProposeRequest>,
) -> (StatusCode, Json<JsonValue>) {
    let refused = match &shared.model {
        None => Some((StatusCode::SERVICE_UNAVAILABLE, "Aucun modèle configuré.")),
        Some(_) if request.message.trim().is_empty() => {
            Some((StatusCode::BAD_REQUEST, "Écrivez une demande."))
        }
        Some(model) if model.leaks(&request.message) => Some((
            StatusCode::BAD_REQUEST,
            "La demande contient une donnée confidentielle.",
        )),
        Some(_) => None,
    };
    let (id, previous) = {
        let mut state = shared.state.lock().expect("state lock poisoned");
        if refused.is_none()
            && let Err(error) = state.say(Role::Owner, &request.message, None)
        {
            return persist_failed(error);
        }
        // Any request, even a refused one, supersedes the pending proposal, as before the
        // conversation was kept.
        state.generation += 1;
        let previous = state.pending.take().and_then(|pending| pending.workflow);
        (state.generation, previous)
    };
    if let Some((status, error)) = refused {
        return (status, Json(json!({ "error": error })));
    }
    let model = shared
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
                let state = shared.state.lock().expect("state lock poisoned");
                if state.generation == id
                    && !model.leaks(&error)
                    && let Err(failure) = state.say(Role::Assistant, &error, None)
                {
                    return persist_failed(failure);
                }
                return (StatusCode::BAD_GATEWAY, Json(json!({"error":error})));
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
    let mut state = shared.state.lock().expect("state lock poisoned");
    if state.generation != id {
        return (
            StatusCode::CONFLICT,
            Json(
                json!({"error":"Cette proposition a été remplacée par une demande plus récente."}),
            ),
        );
    }
    // The model's answers were already checked for the credential; the explanation is the only
    // part kept, never the workflow or the messages sent.
    let reply = if explanation.trim().is_empty() {
        INVALID_REPLY
    } else {
        explanation.as_str()
    };
    if let Err(error) = state.say(Role::Assistant, reply, Some(id)) {
        return persist_failed(error);
    }
    state.pending = Some(Pending {
        id,
        workflow: workflow.clone(),
        valid: errors.is_empty(),
    });
    (
        StatusCode::OK,
        Json(
            json!({"explanation":explanation,"workflow":workflow,"errors":errors,"proposal_id":id}),
        ),
    )
}

/// The assistant's message for a proposal that came without an explanation.
const INVALID_REPLY: &str = "Proposition sans explication ; voir les erreurs de la proposition.";

/// `GET /api/conversation`: every message, oldest first, as the state file holds them.
async fn conversation(State(shared): State<Shared>) -> (StatusCode, Json<JsonValue>) {
    let state = shared.state.lock().expect("state lock poisoned");
    let Some(store) = &state.store else {
        return (StatusCode::OK, Json(json!({"messages": []})));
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
            (StatusCode::OK, Json(json!({ "messages": messages })))
        }
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("La conversation n'a pas pu être lue : {error}")})),
        ),
    }
}

async fn decide(
    shared: Shared,
    decision: Decision,
    approve: bool,
) -> (StatusCode, Json<JsonValue>) {
    let mut state = shared.state.lock().expect("state lock poisoned");
    let Some(pending) = state
        .pending
        .as_ref()
        .filter(|p| p.id == decision.proposal_id)
    else {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":"Cette proposition n'est plus disponible."})),
        );
    };
    if approve && !pending.valid {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Cette proposition est invalide et ne peut pas être activée."})),
        );
    }
    let pending = state.pending.take().expect("pending proposal was checked");
    if approve && let Some(workflow) = pending.workflow {
        let checkpoint = state.checkpoint();
        let kind = workflow.kind.clone();
        engine::install(&mut state.app.engine, workflow.clone());
        state.app.revisions.insert(kind.clone(), pending.id);
        state.latest_approved = Some((kind, pending.id));
        if let Err(error) = state.persist(checkpoint, "approval", Vec::new()) {
            // Keep the proposal so that approval can be retried once the file is writable again.
            state.pending = Some(Pending {
                id: pending.id,
                workflow: Some(workflow),
                valid: pending.valid,
            });
            return persist_failed(error);
        }
    }
    (StatusCode::OK, Json(state.app.view()))
}

/// The answer to a request that would run a workflow the owner disabled: nothing ran.
pub(crate) fn workflow_disabled() -> (StatusCode, Json<JsonValue>) {
    (
        StatusCode::CONFLICT,
        Json(json!({"error":"Ce workflow est désactivé ; activez-le pour l'exécuter."})),
    )
}

/// `POST /api/workflows/{id}/enable` and `/disable`: the owner turns a workflow on or off. The
/// id must name exactly one approved workflow (404 if none, 409 with `kinds` if several, since
/// ids are not unique). Asking for the current setting changes and logs nothing; a real change
/// is saved with a `workflow_enabled` or `workflow_disabled` event tagged `owner`. The revision
/// and the replay marks stay as they are, so enabling again acts only on mails not yet processed.
async fn set_workflow(shared: Shared, id: String, enabled: bool) -> (StatusCode, Json<JsonValue>) {
    let mut state = shared.state.lock().expect("state lock poisoned");
    let kinds = engine::kinds_with_id(&state.app.engine, &id);
    let kind = match kinds.as_slice() {
        [] => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"Aucun workflow approuvé ne porte cet identifiant."})),
            );
        }
        [kind] => kind.clone(),
        _ => {
            return (
                StatusCode::CONFLICT,
                Json(
                    json!({"error":"Plusieurs workflows portent cet identifiant.",
                    "kinds": kinds}),
                ),
            );
        }
    };
    let checkpoint = state.checkpoint();
    if engine::set_enabled(&mut state.app.engine, &kind, enabled) {
        let event = if enabled {
            "workflow_enabled"
        } else {
            "workflow_disabled"
        };
        let data = json!({"kind": kind, "revision": state.app.revision(&kind), "workflow_id": id});
        if let Err(error) = state.persist(checkpoint, "owner", vec![(event, data)]) {
            return persist_failed(error);
        }
    }
    (StatusCode::OK, Json(state.app.view()))
}

async fn workflow_enable(
    State(shared): State<Shared>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    set_workflow(shared, id, true).await
}

async fn workflow_disable(
    State(shared): State<Shared>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    set_workflow(shared, id, false).await
}

fn persist_failed(error: String) -> (StatusCode, Json<JsonValue>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": error })),
    )
}

async fn approve(
    State(shared): State<Shared>,
    Json(decision): Json<Decision>,
) -> (StatusCode, Json<JsonValue>) {
    decide(shared, decision, true).await
}
async fn refuse(
    State(shared): State<Shared>,
    Json(decision): Json<Decision>,
) -> (StatusCode, Json<JsonValue>) {
    decide(shared, decision, false).await
}

async fn page() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("../web/dist-single/index.html"),
    )
        .into_response()
}

async fn legacy_page() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        include_str!("page.html"),
    )
        .into_response()
}

fn app(shared: Shared) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/legacy", get(legacy_page))
        .route("/api/state", get(state))
        .route("/api/run", post(run))
        .route("/api/propose", post(propose))
        .route("/api/conversation", get(conversation))
        .route("/api/approve", post(approve))
        .route("/api/refuse", post(refuse))
        .route("/api/read-mail", post(mail::read_mail))
        .route("/api/replay", post(mail::replay))
        .route("/api/digest", post(digest::digest))
        .route("/api/ask", post(ask::ask))
        .route("/api/tasks/{id}/done", post(task_done))
        .route("/api/tasks/{id}/reopen", post(task_reopen))
        .route("/api/workflows/{id}/enable", post(workflow_enable))
        .route("/api/workflows/{id}/disable", post(workflow_disable))
        .layer(middleware::from_fn(no_store))
        .with_state(shared)
}

async fn no_store(request: Request, next: Next) -> impl IntoResponse {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[tokio::main]
async fn main() {
    let port = env::var("ASSISTANT_POC_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8790);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind loopback listener");
    let model = Model::from_env();
    // Refuse to start rather than run on state that would vanish or diverge from the file.
    let state = assistant_poc_store::default_path()
        .and_then(|path| {
            eprintln!("assistant-poc: state file {}", path.display());
            assistant_poc_store::Store::open(&path)
        })
        .map_err(|error| error.to_string())
        .and_then(|store| ServerState::restore(store, model.is_some()))
        .unwrap_or_else(|error| {
            eprintln!("assistant-poc: cannot use the state file: {error}");
            std::process::exit(1);
        });
    let shared = Shared {
        state: Arc::new(Mutex::new(state)),
        model,
        mail_config: mail::config_from_env(),
    };
    axum::serve(listener, app(shared))
        .await
        .expect("serve prototype");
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
        let shared = Shared {
            state: Arc::new(Mutex::new(state)),
            model: None,
            mail_config: None,
        };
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
        let (status, Json(body)) = run(State(shared.clone()), Json(request)).await;
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            body["error"].as_str().unwrap().contains("annulée"),
            "{body}"
        );
        let state = shared.state.lock().unwrap();
        assert!(state.app.engine.tasks.is_empty() && state.app.engine.outbox.is_empty());
        assert!(state.app.engine.trace.is_empty());
    }
}
