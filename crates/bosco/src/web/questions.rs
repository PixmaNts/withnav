//! What waits for the owner's answer, in one list and answered one way: a workflow's question, an
//! app's send, an outside agent's call. Each stays with its work, which alone settles it.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bosco_core::api::app::SendAsk;
use bosco_core::api::web::{
    AgentAsk, Question, QuestionDetail, Questions, Reply, RunQuestionQuery, RunQuestionSubject,
};
use bosco_core::display::visible;
use bosco_engine::run_questions::{Answer, Answering, Client};
use bosco_engine::{Engine, EngineError, QuestionAnswered};
use serde::Deserialize;
use serde_json::json;
use withnav_harness::session::store::{WaitingConversation, WaitingFor};

use super::HostState;
use super::apps::{came, refused};
use super::problem::{self, Refusal};
use super::request::{Object, PathOf, QueryOf, engine_read, off_runtime};
use crate::agent_asks::NotAnswered;
use crate::persona_host::HostCore;
use crate::telegram::settled_question_fr;

#[derive(Deserialize)]
pub(super) struct Of {
    task: Option<String>,
}

/// With `?task=`, that task's agent questions and what it was answered.
pub(super) async fn list(
    State(state): State<HostState>,
    QueryOf(Of { task }): QueryOf<Of>,
) -> Result<Json<Questions>, Refusal> {
    let host = state.conversations.as_ref().map(|chats| &chats.host);
    let (asks, decided) = host
        .map(|host| host.agent_runs.asks.list(task.as_deref()))
        .unwrap_or_default();
    let mut items = Vec::new();
    if task.is_none() {
        items = engine_read(state.engine.clone(), runs).await?;
        if let Some(host) = host {
            items.extend(waiting_in_apps_and_conversations(host).await?);
        }
    }
    items.extend(asks.into_iter().map(agent));
    Ok(Json(Questions { items, decided }))
}

async fn waiting_in_apps_and_conversations(host: &Arc<HostCore>) -> Result<Vec<Question>, Refusal> {
    let apps = Arc::clone(&host.apps);
    let sends = off_runtime(move || apps.questions())
        .await?
        .map_err(refused)?;
    let mut items: Vec<_> = sends
        .into_iter()
        .map(|(ask, expires)| app(ask, Some(expires)))
        .collect();
    for (persona, service) in host.services() {
        let waiting = service.history().waiting().await;
        let waiting = waiting.map_err(problem::failed("waiting conversations were not read"))?;
        let persona = persona.id();
        items.extend(waiting.into_iter().map(|one| conversation(persona, one)));
    }
    Ok(items)
}

/// The pending questions of workflows, the soonest to expire first.
fn runs(engine: &Engine) -> Result<Vec<Question>, EngineError> {
    let pending = engine.run_questions(&RunQuestionQuery {
        state: Some("pending".into()),
        limit: Some(200),
        ..RunQuestionQuery::default()
    })?;
    let mut questions = Vec::new();
    for question in pending.items {
        let RunQuestionSubject::Step {
            run_id, node_id, ..
        } = &question.subject;
        let Some(run) = engine.run(run_id)? else {
            continue;
        };
        let workflow = run.item.workflow_id;
        // The step and its options are the approved definition's words; the context may quote a
        // stranger and stays in the box.
        let asked = match question.request.get("choose") {
            Some(_) => "choisir un élément, ou aucun".to_owned(),
            None => visible(&question.options.join(" ou ")),
        };
        let text = format!("Étape {node_id} : {asked}");
        questions.push(Question {
            id: format!("run:{}", question.id),
            href: Some(format!("#workflows/{workflow}")),
            from: workflow,
            text,
            expires_at: Some(question.expires_at.clone()),
            detail: QuestionDetail::Run(Box::new(question)),
        });
    }
    questions.sort_by(|a, b| a.expires_at.cmp(&b.expires_at));
    Ok(questions)
}

fn conversation(persona: &str, waiting: WaitingConversation) -> Question {
    let session = waiting.session;
    let text = match waiting.waits_for {
        WaitingFor::Answer(question) => question,
        WaitingFor::Secret(label) => format!("Secret demandé : {label}"),
        WaitingFor::Permission(Some(summary)) => format!("Autorisation demandée. {summary}"),
        WaitingFor::Permission(None) => {
            let title = waiting.title.unwrap_or_default();
            format!("Autorisation demandée : {title}")
        }
    };
    Question {
        id: format!("conversation:{persona}:{session}"),
        from: persona.to_owned(),
        text,
        href: Some(format!("#conversation/{persona}/{session}")),
        expires_at: None,
        detail: QuestionDetail::Conversation,
    }
}

pub(super) fn app(ask: SendAsk, expires_at: Option<String>) -> Question {
    Question {
        id: format!("app:{}", ask.id),
        from: ask.app.clone(),
        text: format!("Envoyer ? « {} » vers {}", ask.button, ask.target),
        href: None,
        expires_at,
        detail: QuestionDetail::App(Box::new(ask)),
    }
}

fn agent(ask: AgentAsk) -> Question {
    Question {
        id: format!("agent:{}", ask.id),
        from: ask.agent.clone(),
        text: format!("Attend votre accord : {}", ask.task_title),
        href: Some(format!("#taches/{}", ask.task_id)),
        expires_at: Some(ask.expires_at.clone()),
        detail: QuestionDetail::Agent(Box::new(ask)),
    }
}

/// `200` with what came of it (`said`, `warn`, `sent`, `display`, or the `question` asked in its
/// place); `409` for one that no longer waits, in words; `422` for a reply this kind of question
/// does not take.
pub(super) async fn answer(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    Object(reply): Object<Reply>,
) -> Result<Response, Refusal> {
    match id.split_once(':') {
        Some(("run", question)) => run(&state, question.to_owned(), reply).await,
        Some(("app", question)) => {
            let (send, never) = match reply {
                Reply::Allow { always } => (true, always),
                Reply::Refuse | Reply::Ignore => (false, false),
                Reply::Option { .. } => return Err(not_offered()),
            };
            let apps = super::apps::apps(&state)?;
            came(apps.answer(question, send, never).await)
        }
        Some(("agent", ask)) => agent_answered(&state, ask, reply),
        _ => Err(problem::not_found().into()),
    }
}

fn agent_answered(state: &HostState, ask: &str, reply: Reply) -> Result<Response, Refusal> {
    let allow = match reply {
        Reply::Allow { always: false } => Some(true),
        Reply::Refuse => Some(false),
        Reply::Ignore => None,
        _ => return Err(not_offered()),
    };
    let done = match &state.conversations {
        Some(chats) => chats.host.agent_runs.asks.answer(ask, allow),
        None => Err(NotAnswered::Gone(None)),
    };
    match done {
        Ok(how) => Ok(said(how.words())),
        Err(why @ NotAnswered::Gone(_)) => Err(gone(why.words())),
        Err(why) => Err(problem::issue(StatusCode::CONFLICT, "allow_refused", why.words()).into()),
    }
}

/// His answer to a workflow's question.
async fn run(state: &HostState, question: String, reply: Reply) -> Result<Response, Refusal> {
    let read = engine_read(state.engine.clone(), move |engine| {
        engine.run_question(&question)
    });
    let question = read
        .await?
        .filter(|question| matches!(question.subject, RunQuestionSubject::Step { .. }))
        .ok_or_else(problem::not_found)?;
    let (answer, words) = match reply {
        Reply::Option { option } => (
            Answer::Option(option),
            "Réponse enregistrée : l’exécution reprend.",
        ),
        Reply::Refuse => (
            Answer::Refuse,
            "Refusée : l’exécution reprend sur le refus.",
        ),
        Reply::Ignore => (Answer::Ignore, "Ignorée : l’exécution reprend sans accord."),
        Reply::Allow { .. } => return Err(not_offered()),
    };
    let answering = Answering {
        question_id: question.id,
        binding: question.binding,
        answer,
        client: Client::Web,
    };
    match state.engine.record_answer(answering).await? {
        QuestionAnswered::Answered(_) => Ok(said(words)),
        QuestionAnswered::NotPending(question) | QuestionAnswered::Withdrawn(question) => {
            Err(gone(settled_question_fr(&question).to_owned()))
        }
        QuestionAnswered::UnknownOption => Err(not_offered()),
        QuestionAnswered::Missing => Err(problem::not_found().into()),
        _ => Err(problem::internal().into()),
    }
}

fn said(words: impl serde::Serialize) -> Response {
    Json(json!({"said": words})).into_response()
}

fn gone(why: String) -> Refusal {
    problem::issue(StatusCode::CONFLICT, "question_gone", why).into()
}

fn not_offered() -> Refusal {
    let why = "this question does not take this reply";
    problem::issue(StatusCode::UNPROCESSABLE_ENTITY, "invalid", why).into()
}
