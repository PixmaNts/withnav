//! `POST /api/ask`: the configured model answers a question about the saved mails, citing the
//! mails it used by their public ids.
//!
//! The mails come from the state file, never from memory or the mailbox, and only their headers,
//! account and classification are sent (see [`assistant_poc_model::ask`]). Nothing is saved by
//! this route: neither the question nor the answer joins the conversation.

use assistant_poc_model::ask;
use axum::{Json, body::Bytes, extract::State, http::StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Shared, mail::MailResult};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    question: String,
}

pub async fn ask(State(shared): State<Shared>, body: Bytes) -> (StatusCode, Json<Value>) {
    let error = |status, message: &str| (status, Json(json!({ "error": message })));
    let Some(model) = &shared.model else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Aucun modèle configuré.");
    };
    let Ok(request) = serde_json::from_slice::<Request>(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Corps invalide : {\"question\": \"…\"} attendu.",
        );
    };
    let question = request.question.trim();
    if question.is_empty() {
        return error(StatusCode::BAD_REQUEST, "Écrivez une question.");
    }
    if model.leaks(question) {
        return error(
            StatusCode::BAD_REQUEST,
            "La question contient une donnée confidentielle.",
        );
    }
    let collected = {
        let state = shared.state.lock().expect("state lock poisoned");
        let now = assistant_poc_model::digest::rfc3339(crate::persist::unix_ms((state.clock)()));
        state
            .store
            .as_ref()
            .map(|store| store.load().map(|snapshot| (now, snapshot.mails)))
    };
    let (now, stored) = match collected {
        Some(Ok(collected)) => collected,
        Some(Err(e)) => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("L'état enregistré n'a pas pu être lu : {e}"),
            );
        }
        None => return error(StatusCode::INTERNAL_SERVER_ERROR, "Aucun état enregistré."),
    };
    let mut mails = Vec::new();
    for stored in stored {
        match MailResult::from_stored(stored) {
            Ok(mail) => mails.extend(mail.ask_entry()),
            Err(e) => {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("L'état enregistré n'a pas pu être lu : {e}"),
                );
            }
        }
    }
    let mails = ask::select(mails);
    let request = model.request_named(
        &ask::messages(question, &now, &mails),
        "mail_answer",
        ask::schema(),
    );
    if model.leaks_json(&request) {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Les mails enregistrés contiennent une donnée confidentielle ; rien n'est envoyé.",
        );
    }
    let sent: Vec<&str> = mails.iter().map(|m| m.id.as_str()).collect();
    let failed = |message: &str| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": message, "sent_to_model": request})),
        )
    };
    match model.send(&request).await {
        Ok(content) => match ask::parse_answer(&content, &sent) {
            Ok((answer, sources)) => (
                StatusCode::OK,
                Json(json!({"answer": answer, "sources": sources, "sent_to_model": request})),
            ),
            Err(message) => failed(message),
        },
        Err(message) => failed(&message),
    }
}
