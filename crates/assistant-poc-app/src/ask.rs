//! `POST /api/ask`: the configured model answers a question about the saved mails, citing the
//! mails it used by their public ids.
//!
//! The mails come from the state file, never from memory or the mailbox, and only their headers,
//! account and classification are sent (see [`assistant_poc_model::ask`]). Nothing is saved by
//! this service: neither the question nor the answer joins the conversation.

use assistant_poc_model::ask;
use serde::Deserialize;
use serde_json::json;

use crate::{App, ErrorKind, Failure, Operation, Reply, mail::MailResult};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    question: String,
}

impl App {
    /// Answers the question in `body`, the raw request body (`{"question": "…"}` only, checked
    /// after the model so that no model answers 503 whatever the body).
    pub async fn ask(&self, body: &[u8]) -> Reply {
        let _running = self.begin(Operation::Ask)?;
        let error = |kind, message: &str| Err(Failure::new(kind, message));
        let Some(model) = &self.model else {
            return error(ErrorKind::Unavailable, "Aucun modèle configuré.");
        };
        let Ok(request) = serde_json::from_slice::<Request>(body) else {
            return error(
                ErrorKind::BadRequest,
                "Corps invalide : {\"question\": \"…\"} attendu.",
            );
        };
        let question = request.question.trim();
        if question.is_empty() {
            return error(ErrorKind::BadRequest, "Écrivez une question.");
        }
        if model.leaks(question) {
            return error(
                ErrorKind::BadRequest,
                "La question contient une donnée confidentielle.",
            );
        }
        let collected = {
            let state = self.lock();
            let now =
                assistant_poc_model::digest::rfc3339(crate::persist::unix_ms((state.clock)()));
            state
                .store
                .as_ref()
                .map(|store| store.load().map(|snapshot| (now, snapshot.mails)))
        };
        let (now, stored) = match collected {
            Some(Ok(collected)) => collected,
            Some(Err(e)) => {
                return error(
                    ErrorKind::Internal,
                    &format!("L'état enregistré n'a pas pu être lu : {e}"),
                );
            }
            None => return error(ErrorKind::Internal, "Aucun état enregistré."),
        };
        let mut mails = Vec::new();
        for stored in stored {
            match MailResult::from_stored(stored) {
                Ok(mail) => mails.extend(mail.ask_entry()),
                Err(e) => {
                    return error(
                        ErrorKind::Internal,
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
                ErrorKind::Internal,
                "Les mails enregistrés contiennent une donnée confidentielle ; rien n'est envoyé.",
            );
        }
        let sent: Vec<&str> = mails.iter().map(|m| m.id.as_str()).collect();
        let failed = |message: &str| {
            Err(Failure {
                kind: ErrorKind::BadGateway,
                body: json!({"error": message, "sent_to_model": request}),
            })
        };
        match model.send(&request).await {
            Ok(content) => match ask::parse_answer(&content, &sent) {
                Ok((answer, sources)) => {
                    Ok(json!({"answer": answer, "sources": sources, "sent_to_model": request}))
                }
                Err(message) => failed(message),
            },
            Err(message) => failed(&message),
        }
    }
}
