//! What waits for the owner's answer, in one list and answered one way: a workflow's question, an
//! app's send, an outside agent's call. Each stays with its work, which alone settles it.

use assistant_api::extension::SendAsk;
use assistant_api::web::{
    AgentAsk, Question, QuestionDetail, Questions, Reply, RunQuestionQuery, RunQuestionSubject,
};
use assistant_core::display::visible;
use assistant_engine::run_questions::{Answer, Answering, Client};
use assistant_engine::{Engine, EngineError, QuestionAnswered};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use withnav_harness::session::store::{WaitingConversation, WaitingFor};

use super::HostState;
use super::extensions::{blocking, came, extensions};
use super::handlers::engine_read;
use super::problem::{self, Refusal};
use super::request::{NO_OWN_LIMIT, object};
use crate::agent_asks::NotAnswered;
use crate::telegram::settled_question_fr;

#[derive(Deserialize)]
pub(super) struct Of {
    task: Option<String>,
}

/// `GET /api/v1/questions`; with `?task=`, that task's agent questions and what it was answered.
pub(super) async fn list(
    State(state): State<HostState>,
    Query(Of { task }): Query<Of>,
) -> Result<Json<Questions>, Refusal> {
    let (asks, decided) = state
        .conversations
        .as_ref()
        .map(|chats| chats.host.agent_runs.asks.list(task.as_deref()))
        .unwrap_or_default();
    let mut items = Vec::new();
    if task.is_none() {
        items = engine_read(state.engine.clone(), runs).await?;
        if let Some(chats) = &state.conversations {
            let sends = blocking(&state, |extensions| extensions.questions()).await?;
            items.extend(
                sends
                    .into_iter()
                    .map(|(ask, expires)| app(ask, Some(expires))),
            );
            for (persona, service) in chats.host.services() {
                let waiting = service.history().waiting().await.map_err(|error| {
                    tracing::error!(%error, "waiting conversations were not read");
                    problem::internal()
                })?;
                let persona = persona.id();
                items.extend(waiting.into_iter().map(|one| conversation(persona, one)));
            }
        }
    }
    items.extend(asks.into_iter().map(agent));
    Ok(Json(Questions { items, decided }))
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
        from: ask.extension.clone(),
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

/// `POST /api/v1/questions/{id}`: `200` with what came of it (`said`, `warn`, `sent`, `display`,
/// or the `question` asked in its place); `409` for one that no longer waits, in words; `422` for
/// a reply this kind of question does not take.
pub(super) async fn answer(
    State(state): State<HostState>,
    Path(id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Refusal> {
    let reply: Reply = object(body, NO_OWN_LIMIT)?;
    match id.split_once(':') {
        Some(("run", question)) => run(&state, question.to_owned(), reply).await,
        Some(("app", question)) => {
            let (send, never) = match reply {
                Reply::Allow { always } => (true, always),
                Reply::Refuse | Reply::Ignore => (false, false),
                Reply::Option { .. } => return Ok(not_offered()),
            };
            Ok(came(
                extensions(&state)?.answer(question, send, never).await,
            ))
        }
        Some(("agent", ask)) => {
            let allow = match reply {
                Reply::Allow { always: false } => Some(true),
                Reply::Refuse => Some(false),
                Reply::Ignore => None,
                _ => return Ok(not_offered()),
            };
            let done = match &state.conversations {
                Some(chats) => chats.host.agent_runs.asks.answer(ask, allow),
                None => Err(NotAnswered::Gone(None)),
            };
            Ok(match done {
                Ok(how) => Json(json!({"said": how.words()})).into_response(),
                Err(why @ NotAnswered::Gone(_)) => gone(why.words()),
                Err(why) => problem::issue(StatusCode::CONFLICT, "allow_refused", why.words()),
            })
        }
        _ => Ok(problem::not_found()),
    }
}

/// His answer to a workflow's question.
async fn run(state: &HostState, question: String, reply: Reply) -> Result<Response, Refusal> {
    let question = engine_read(state.engine.clone(), move |engine| {
        engine.run_question(&question)
    })
    .await?;
    let Some(question) =
        question.filter(|question| matches!(question.subject, RunQuestionSubject::Step { .. }))
    else {
        return Ok(problem::not_found());
    };
    let (answer, said) = match reply {
        Reply::Option { option } => (
            Answer::Option(option),
            "Réponse enregistrée : l’exécution reprend.",
        ),
        Reply::Refuse => (
            Answer::Refuse,
            "Refusée : l’exécution reprend sur le refus.",
        ),
        Reply::Ignore => (Answer::Ignore, "Ignorée : l’exécution reprend sans accord."),
        Reply::Allow { .. } => return Ok(not_offered()),
    };
    let answering = Answering {
        question_id: question.id,
        binding: question.binding,
        answer,
        client: Client::Web,
    };
    let outcome = state.engine.record_answer(answering).await;
    Ok(match outcome {
        Ok(QuestionAnswered::Answered(_)) => Json(json!({"said": said})).into_response(),
        Ok(QuestionAnswered::NotPending(question) | QuestionAnswered::Withdrawn(question)) => {
            gone(settled_question_fr(&question).to_owned())
        }
        Ok(QuestionAnswered::UnknownOption) => not_offered(),
        Ok(QuestionAnswered::Missing) => problem::not_found(),
        Ok(_) => problem::internal(),
        Err(error) => {
            tracing::error!(%error, "answering a question failed");
            problem::internal()
        }
    })
}

fn gone(why: String) -> Response {
    problem::issue(StatusCode::CONFLICT, "question_gone", why)
}

fn not_offered() -> Response {
    let why = "this question does not take this reply";
    problem::issue(StatusCode::UNPROCESSABLE_ENTITY, "invalid", why)
}
