//! A request of the extension's own on the real outside: told to a trial, else sent through the
//! press's gate, once, and what came of it recorded.

use std::time::Instant;

use assistant_core::extension::origin;
use assistant_engine::extensions::ActionState;
use assistant_n1_worker::call::Raise;
use serde_json::json;

use super::acting::Record;
use super::call::{Outgoing, Outside};
use super::reach::{self, Posted, site};
use super::real::Real;

impl Real {
    pub(super) fn post(&mut self, request: &Outgoing, until: Instant) -> Outside {
        let said = self.post_once(request, until);
        self.veil.outside(said)
    }

    fn post_once(&mut self, request: &Outgoing, until: Instant) -> Outside {
        let origin = origin(&request.url).unwrap_or_default();
        let secrets = self.secrets.get(origin).cloned().unwrap_or_default();
        if self.grants.trial.is_some() {
            let carried: String = secrets
                .iter()
                .map(|carried| {
                    format!(
                        ", header {} with his secret {}",
                        carried.header, carried.secret
                    )
                })
                .collect();
            let body = request.body.as_ref().map_or_else(
                || "no body".to_owned(),
                |(kind, body)| {
                    let start: String = body.chars().take(2_000).collect();
                    format!("{kind} body {start}")
                },
            );
            return Err((
                Raise::Permission,
                format!(
                    "a trial never sends. It would have sent {} {}{carried}, {body}",
                    request.method, request.url
                ),
            ));
        }
        let headers = match self.headers.get(origin) {
            None => Vec::new(),
            Some(Ok(headers)) => headers.clone(),
            Some(Err(why)) => return Err((Raise::Os, why.clone())),
        };
        let Some(act) = self.act.as_mut() else {
            return Err((
                Raise::Permission,
                format!(
                    "La demande n’a pas été envoyée. Elle ne le sera que si le propriétaire appuie sur le bouton « {} ».",
                    self.grants.button
                ),
            ));
        };
        act.leave(&self.runtime, Record::request(request, secrets, &headers))?;
        let body = request
            .body
            .as_ref()
            .map(|(kind, body)| (*kind, body.clone().into_bytes()));
        let posted = self.runtime.block_on(async {
            let sent = reach::send(&request.method, &request.url, &headers, body);
            tokio::time::timeout_at(until.into(), sent)
                .await
                .unwrap_or_else(|_| Posted::Unknown("l’appel a trop duré".to_owned()))
        });
        let state = match &posted {
            Posted::NotSent(_) => None,
            Posted::Unknown(_) => Some(ActionState::Unknown),
            Posted::Answered { status, .. } => Some(match status {
                200..300 => ActionState::Done,
                300..400 => ActionState::Moved,
                _ => ActionState::Error,
            }),
        };
        let status = match &posted {
            Posted::Answered { status, .. } => Some(*status),
            _ => None,
        };
        act.came(&self.runtime, state, status);
        let name = site(&request.url);
        match posted {
            Posted::NotSent(why) => Err((
                Raise::Os,
                format!("nothing was sent: pas de connexion à {name} ({why})"),
            )),
            Posted::Unknown(why) => Err((
                Raise::Timeout,
                format!(
                    "pas de réponse de {name} ({why}) : la demande est partie, son résultat est inconnu"
                ),
            )),
            Posted::Answered {
                status: status @ 300..400,
                location,
                ..
            } => Ok(json!({"status": status, "location": location}).to_string()),
            Posted::Answered {
                status: 200..300,
                body,
                ..
            } => {
                let body = body.map_err(|why| {
                    (
                        Raise::Os,
                        format!("{name} a reçu la demande, mais sa réponse est illisible : {why}"),
                    )
                })?;
                reach::decode(&self.veil.text(&reach::letters(&body)), None)
                    .map_err(|why| (Raise::Value, why))
            }
            Posted::Answered { status, .. } => Err((Raise::Os, format!("HTTP {status} de {name}"))),
        }
    }
}
