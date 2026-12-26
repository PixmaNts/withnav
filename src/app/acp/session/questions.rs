//! nav's questions: put to the client, answered, or withdrawn when settled elsewhere.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use withnav_client::client::AnswerError;
use withnav_client_api::command::ContentBlock;
use withnav_client_api::protocol::{PermissionAnswer, SubmitRequest};
use withnav_client_api::tools::AskAnswer;

use super::{Question, Session};

impl Session {
    /// Records a question and, when the history is not being replayed, puts it to the client.
    pub(super) fn question(&mut self, question: Question) {
        if let Question::Ask(_) = question {
            self.drop_asks();
        }
        self.questions.push((None, question));
        if !self.replaying {
            self.ask(self.questions.len() - 1);
        }
    }

    pub(super) fn ask(&mut self, index: usize) {
        let peer = &self.adapter.peer;
        let (slot, question) = &mut self.questions[index];
        match question {
            Question::Permission { always, call, .. } => {
                let mut options = vec![
                    json!({"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"}),
                ];
                if let Some(label) = always {
                    options.push(
                        json!({"optionId": "allow_always", "name": label, "kind": "allow_always"}),
                    );
                }
                options
                    .push(json!({"optionId": "reject", "name": "Reject", "kind": "reject_once"}));
                let (id, request) = peer.request(
                    "session/request_permission",
                    json!({"sessionId": self.id, "toolCall": call, "options": options}),
                    self.to.clone(),
                );
                *slot = Some(id);
                self.outbox.push(request);
            }
            Question::Ask(ask) => {
                let question = ask["question"].as_str().unwrap_or_default().to_string();
                let session = self.id.clone();
                match ask["kind"].as_str() {
                    Some("secret") => self.say(&format!(
                        "{question}\n\nnav asks for a secret, which never travels over this \
                         connection. Give or decline it in nav: nav tui --session {session}\n"
                    )),
                    Some("budget" | "watchdog") => {
                        self.questions.remove(index);
                        self.say(&question);
                    }
                    _ if peer.forms.load(Ordering::Relaxed) => {
                        let (id, request) = peer.request(
                            "elicitation/create",
                            form(&session, ask),
                            self.to.clone(),
                        );
                        *slot = Some(id);
                        self.outbox.push(request);
                    }
                    _ => {
                        let mut text = question;
                        for (number, option) in ask["choices"]["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                        {
                            text.push_str(&format!(
                                "\n{}. {}",
                                number + 1,
                                option["label"].as_str().unwrap_or_default()
                            ));
                        }
                        self.questions.remove(index);
                        self.say(&format!(
                            "{text}\n\nAnswer with your next message, or in nav: \
                             nav tui --session {session}\n"
                        ));
                    }
                }
            }
        }
    }

    pub(super) async fn reply(&mut self, request: u64, result: Option<Value>) {
        let Some(index) = self
            .questions
            .iter()
            .position(|(id, _)| *id == Some(request))
        else {
            return;
        };
        let (_, question) = self.questions.remove(index);
        let result = result.unwrap_or_default();
        match question {
            Question::Permission {
                request_id,
                binding,
                always,
                child,
                call,
            } => {
                // Only an explicit selection of an option offered for this request grants.
                // Anything else allows nothing: the question stays in nav.
                let outcome = &result["outcome"];
                let decision = match (outcome["outcome"].as_str(), outcome["optionId"].as_str()) {
                    (Some("selected"), Some("allow_once")) => "allow_once",
                    (Some("selected"), Some("allow_always")) if always.is_some() => "allow_always",
                    (Some("selected"), Some("reject")) => "reject",
                    // The protocol's answer to a turn the client is cancelling.
                    (Some("cancelled"), None) if self.prompt.is_some() => {
                        return self.cancel_prompt().await;
                    }
                    _ => {
                        self.say("The permission was not answered: it still waits in nav.\n");
                        return self.finish("end_turn");
                    }
                };
                let answer = PermissionAnswer {
                    decision: decision.into(),
                    message: None,
                };
                let settled = match self
                    .client
                    .answer_permission_bound(&self.id, &request_id, answer, binding.as_ref())
                    .await
                {
                    // A subagent's question suspends no turn of ours.
                    Ok(()) if !child => return self.await_next_turn(),
                    Ok(()) => return,
                    Err(AnswerError::Stale) => "The permission was already settled elsewhere",
                    Err(AnswerError::AlreadyStarted) => {
                        "The permission was already allowed and the call ran"
                    }
                    Err(AnswerError::Other(error)) => {
                        tracing::warn!(%error, "permission answer not taken");
                        self.say(&format!(
                            "The permission was not answered: {error}.\nThe permission still \
                             waits in nav.\n"
                        ));
                        if !child {
                            self.finish("end_turn");
                        }
                        return;
                    }
                };
                self.say(&format!("{settled}; this answer changed nothing.\n"));
                // The turn goes on in nav and ends the prompt. The question stays until its
                // `permission.resolved`: the end of the turn that asked it may still be on its
                // way, and would end the prompt if nothing waited.
                self.questions.push((
                    Some(request),
                    Question::Permission {
                        request_id,
                        binding,
                        always,
                        child,
                        call,
                    },
                ));
            }
            Question::Ask(ask) => {
                if let Err(error) = self.answer_ask(&ask, &result).await {
                    self.say(&format!(
                        "{error}\nThe question still waits: answer with your next message.\n"
                    ));
                    self.finish("end_turn");
                }
            }
        }
    }

    async fn answer_ask(&mut self, ask: &Value, result: &Value) -> Result<(), String> {
        let content = &result["content"];
        if result["action"] != "accept" || !within_form(ask, content) {
            return Err("The question was not answered.".into());
        }
        let custom = content["custom"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_string);
        let options = ask["choices"]["options"].as_array();
        let sent = match (options, ask["question_call_id"].as_str()) {
            (Some(options), Some(call)) => {
                let chosen: Vec<&str> = match &content["answer"] {
                    Value::Array(values) => values.iter().filter_map(Value::as_str).collect(),
                    value => value.as_str().into_iter().collect(),
                };
                let selected = options
                    .iter()
                    .enumerate()
                    .filter(|(_, o)| o["label"].as_str().is_some_and(|l| chosen.contains(&l)))
                    .map(|(index, _)| index)
                    .collect();
                self.client
                    .answer_question(
                        &self.id,
                        AskAnswer {
                            question_call_id: call.into(),
                            selected,
                            custom,
                        },
                    )
                    .await
            }
            _ => {
                let text = content["answer"]
                    .as_str()
                    .map(str::to_string)
                    .or(custom)
                    .ok_or("The answer is empty.")?;
                self.client
                    .send(
                        &self.id,
                        SubmitRequest {
                            answer: None,
                            target_actor_id: "agent:main".into(),
                            mode: "next-turn".into(),
                            content: vec![ContentBlock::Text { text }],
                        },
                    )
                    .await
            }
        }
        .map_err(|error| error.to_string())?;
        self.own.insert(sent.command_id);
        self.await_next_turn();
        Ok(())
    }

    /// An answer was taken: the prompt ends with the turn that follows, not with the end of the
    /// yielded one, which may still be on its way.
    fn await_next_turn(&mut self) {
        if let Some(prompt) = &mut self.prompt {
            prompt.started = false;
        }
    }

    pub(super) fn drop_matching(&mut self, settled: impl Fn(&Question) -> bool) {
        self.questions.retain(|(request, question)| {
            let done = settled(question);
            if done && let Some(request) = request {
                self.outbox.extend(self.adapter.peer.withdraw(*request));
            }
            !done
        });
    }

    pub(super) fn drop_asks(&mut self) {
        self.drop_matching(|question| matches!(question, Question::Ask(_)));
    }

    pub(super) fn drop_questions(&mut self) {
        self.drop_matching(|_| true);
    }
}

/// Whether `content` is an answer the form of `ask` offered: its fields, their types, and
/// only offered options.
fn within_form(ask: &Value, content: &Value) -> bool {
    let choices = &ask["choices"];
    let options = choices["options"].as_array();
    let offered = |value: &Value| {
        value.is_string()
            && options.is_none_or(|all| all.iter().any(|option| option["label"] == *value))
    };
    content.as_object().is_some_and(|fields| {
        fields.iter().all(|(name, value)| match name.as_str() {
            "answer" if choices["multiple"] == true => value
                .as_array()
                .is_some_and(|values| values.iter().all(offered)),
            "answer" => offered(value),
            "custom" => options.is_some() && choices["allow_custom"] == true && value.is_string(),
            _ => false,
        })
    })
}

/// The form of an `ask` question.
fn form(session: &str, ask: &Value) -> Value {
    let choices = &ask["choices"];
    let labels: Vec<&Value> = choices["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|option| &option["label"])
        .collect();
    let mut properties = serde_json::Map::new();
    let answer = if labels.is_empty() {
        json!({"type": "string", "title": "Answer"})
    } else if choices["multiple"] == true {
        json!({"type": "array", "title": "Answer", "items": {"type": "string", "enum": labels}})
    } else {
        json!({"type": "string", "title": "Answer", "enum": labels})
    };
    properties.insert("answer".into(), answer);
    if !labels.is_empty() && choices["allow_custom"] == true {
        properties.insert(
            "custom".into(),
            json!({"type": "string", "title": "Other answer"}),
        );
    }
    json!({
        "sessionId": session,
        "mode": "form",
        "message": ask["question"],
        "requestedSchema": {"type": "object", "properties": properties},
    })
}
