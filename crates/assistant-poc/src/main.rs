use std::{
    collections::{HashMap, HashSet},
    env,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::Request,
    extract::State,
    http::{StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

mod engine;
mod mail;
mod persist;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub schema: JsonValue,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub when: Option<String>,
    pub tool: String,
    pub args: JsonValue,
}

#[derive(Clone, Default, Serialize)]
pub struct AppState {
    pub workflows: Vec<Workflow>,
    pub outbox: Vec<JsonValue>,
    pub tasks: Vec<JsonValue>,
    pub trace: Vec<JsonValue>,
    pub model_configured: bool,
    pub mails: Vec<mail::MailResult>,
}

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<ServerState>>,
    model: Option<Model>,
    mail_config: Option<assistant::mail::ThunderbirdConfig>,
}

struct ServerState {
    app: AppState,
    generation: u64,
    pending: Option<Pending>,
    processed: HashSet<(u64, String)>,
    revisions: HashMap<String, u64>,
    latest_approved: Option<(String, u64)>,
    /// `None` only in tests that do not exercise persistence; `main` always opens the store.
    store: Option<assistant_poc_store::Store>,
}

struct Pending {
    id: u64,
    workflow: Option<Workflow>,
    valid: bool,
}

#[derive(Clone)]
struct Model {
    url: String,
    key: String,
    name: String,
    client: reqwest::Client,
}

impl Model {
    fn from_env() -> Option<Self> {
        let get = |name| env::var(name).ok().filter(|value| !value.trim().is_empty());
        Some(Self {
            url: get("ASSISTANT_POC_MODEL_URL")?,
            key: get("ASSISTANT_POC_API_KEY")?,
            name: get("ASSISTANT_POC_MODEL")?,
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(60))
                .build()
                .ok()?,
        })
    }

    async fn completion(&self, messages: &[JsonValue]) -> Result<String, String> {
        self.completion_schema(messages, None).await
    }

    async fn completion_schema(
        &self,
        messages: &[JsonValue],
        schema: Option<JsonValue>,
    ) -> Result<String, String> {
        let mut request = json!({"model": self.name, "messages": messages});
        if let Some(schema) = schema {
            request["response_format"] = json!({"type":"json_schema", "json_schema":{"name":"mail_extraction","strict":true,"schema":schema}});
        }
        let response = self
            .client
            .post(&self.url)
            .bearer_auth(&self.key)
            .json(&request)
            .send()
            .await
            .map_err(|_| "Impossible de joindre le modèle.".to_owned())?;
        if !response.status().is_success() {
            return Err(format!(
                "Le modèle a refusé la requête (HTTP {}).",
                response.status().as_u16()
            ));
        }
        let value: JsonValue = response
            .json()
            .await
            .map_err(|_| "Réponse du modèle illisible.".to_owned())?;
        let content = value["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("La réponse du modèle ne contient pas de texte.")?;
        // Treat echoed credentials as an error, rather than allowing them into state or the page.
        if content.contains(&self.key)
            || serde_json::from_str::<JsonValue>(content)
                .is_ok_and(|value| contains_secret(&value, &self.key))
        {
            return Err(
                "La réponse du modèle contient une donnée confidentielle et a été rejetée.".into(),
            );
        }
        Ok(content.to_owned())
    }
}

#[derive(Deserialize)]
struct RunRequest {
    kind: String,
    payload: JsonValue,
}

async fn state(State(shared): State<Shared>) -> Json<AppState> {
    Json(
        shared
            .state
            .lock()
            .expect("state lock poisoned")
            .app
            .clone(),
    )
}

async fn run(
    State(shared): State<Shared>,
    Json(request): Json<RunRequest>,
) -> (StatusCode, Json<JsonValue>) {
    if shared.model.as_ref().is_some_and(|model| {
        request.kind.contains(&model.key) || contains_secret(&request.payload, &model.key)
    }) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"L'événement contient une donnée confidentielle."})),
        );
    }
    let mut state = shared.state.lock().expect("state lock poisoned");
    let checkpoint = state.checkpoint();
    engine::run(&mut state.app, &request.kind, &request.payload);
    if let Err(error) = state.persist(checkpoint) {
        return persist_failed(error);
    }
    (StatusCode::OK, Json(json!(state.app)))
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
    let text = content.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .unwrap_or(text);
    let text = text.strip_suffix("```").unwrap_or(text).trim();
    let value: JsonValue = match serde_json::from_str(text) {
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

fn contains_secret(value: &JsonValue, secret: &str) -> bool {
    match value {
        JsonValue::String(text) => text.contains(secret),
        JsonValue::Array(items) => items.iter().any(|item| contains_secret(item, secret)),
        JsonValue::Object(items) => items
            .iter()
            .any(|(key, item)| key.contains(secret) || contains_secret(item, secret)),
        _ => false,
    }
}

async fn propose(
    State(shared): State<Shared>,
    Json(request): Json<ProposeRequest>,
) -> (StatusCode, Json<JsonValue>) {
    let (id, previous) = {
        let mut state = shared.state.lock().expect("state lock poisoned");
        state.generation += 1;
        let previous = state.pending.take().and_then(|pending| pending.workflow);
        (state.generation, previous)
    };
    let Some(model) = &shared.model else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"Aucun modèle configuré."})),
        );
    };
    if request.message.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Écrivez une demande."})),
        );
    }
    if request.message.contains(&model.key) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"La demande contient une donnée confidentielle."})),
        );
    }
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
            Err(error) => return (StatusCode::BAD_GATEWAY, Json(json!({"error":error}))),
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
        state.app.workflows.retain(|w| w.kind != workflow.kind);
        state.app.workflows.push(workflow.clone());
        state.revisions.insert(kind.clone(), pending.id);
        state.latest_approved = Some((kind, pending.id));
        if let Err(error) = state.persist(checkpoint) {
            // Keep the proposal so that approval can be retried once the file is writable again.
            state.pending = Some(Pending {
                id: pending.id,
                workflow: Some(workflow),
                valid: pending.valid,
            });
            return persist_failed(error);
        }
    }
    (StatusCode::OK, Json(json!(state.app)))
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
        include_str!("page.html"),
    )
        .into_response()
}

fn app(shared: Shared) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/api/state", get(state))
        .route("/api/run", post(run))
        .route("/api/propose", post(propose))
        .route("/api/approve", post(approve))
        .route("/api/refuse", post(refuse))
        .route("/api/read-mail", post(mail::read_mail))
        .route("/api/replay", post(mail::replay))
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
        state.app.workflows = engine::examples();
        state.persist(checkpoint).unwrap();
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
        assert!(state.app.tasks.is_empty() && state.app.outbox.is_empty());
        assert!(state.app.trace.is_empty());
    }
    #[test]
    fn invoice_then_receipt_smoke() {
        let mut state = AppState {
            workflows: engine::examples(),
            ..AppState::default()
        };
        engine::run(
            &mut state,
            "invoice",
            &json!({"amount": 125, "vendor":"Acme"}),
        );
        let notify = state.trace.iter().find(|e| e["tool"] == "notify").unwrap();
        assert_eq!(notify["condition_result"], true);
        assert_eq!(notify["condition"], "fields.amount >= 100");
        assert_eq!(notify["args"]["owner"], "owner");
        assert_eq!(notify["args"]["text"], "Invoice received");
        assert_eq!(notify["output"]["delivered"], true);
        assert_eq!(notify["condition_result"], true);
        assert_eq!(state.outbox.len(), 1);
        assert_eq!(state.tasks.len(), 1);
        assert_eq!(state.tasks[0]["title"], "Invoice review");
        let create_task = state
            .trace
            .iter()
            .find(|e| e["tool"] == "create_task")
            .unwrap();
        assert_eq!(create_task["args"]["title"], "Invoice review");
        assert_eq!(create_task["output"]["id"], "task-1");
        assert_eq!(create_task["args"]["vendor"], "Acme");
        engine::run(
            &mut state,
            "invoice",
            &json!({"amount": 50, "vendor":"Acme"}),
        );
        assert_eq!(state.trace[0]["condition_result"], false);
        assert_eq!(state.trace[0]["status"], "skipped");
        assert_eq!(state.trace[0]["condition"], "fields.amount >= 100");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
        assert_eq!(state.outbox.len(), 1);
        engine::run(
            &mut state,
            "invoice",
            &json!({"amount":"invalid","vendor":"Acme"}),
        );
        assert_eq!(state.trace[0]["status"], "error");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
        let id = state.tasks[0]["id"].clone();
        engine::run(&mut state, "receipt", &json!({"task_id": id}));
        assert_eq!(state.tasks[0]["status"], "done");
        let complete = state
            .trace
            .iter()
            .find(|e| e["status"] == "completed" && e["tool"] == "complete_task")
            .unwrap();
        assert_eq!(complete["output"]["status"], "done");
        assert_eq!(state.trace.last().unwrap()["status"], "final_state");
    }
}
