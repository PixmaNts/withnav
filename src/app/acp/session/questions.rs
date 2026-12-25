//! nav's questions: put to the client, answered, or withdrawn when settled elsewhere.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use withnav_client_api::command::ContentBlock;
use withnav_client_api::protocol::{PermissionAnswer, SubmitRequest};
use withnav_client_api::tools::AskAnswer;

use super::{Msg, Question, Session};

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
                *slot = Some(peer.request(
                    "session/request_permission",
                    json!({"sessionId": self.id, "toolCall": call, "options": options}),
                    self.to.clone(),
                ));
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
                        self.say(&question);
                        self.questions.remove(index);
                    }
                    _ if peer.forms.load(Ordering::Relaxed) => {
                        *slot = Some(peer.request(
                            "elicitation/create",
                            form(&session, ask),
                            self.to.clone(),
                        ));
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
                        self.say(&format!(
                            "{text}\n\nAnswer with your next message, or in nav: \
                             nav tui --session {session}\n"
                        ));
                        self.questions.remove(index);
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
                ..
            } => {
                // Anything that is not one of the options offered allows nothing: the
                // question stays in nav.
                let decision = match result["outcome"]["optionId"].as_str() {
                    Some("allow_once") => "allow_once",
                    Some("allow_always") if always.is_some() => "allow_always",
                    Some("reject") => "reject",
                    // The protocol's answer to a turn the client is cancelling.
                    _ if result["outcome"]["outcome"] == "cancelled" => {
                        if self.prompt.is_some() {
                            let _ = self.to.send(Msg::Cancel);
                        }
                        return;
                    }
                    _ => {
                        self.say("The permission was not answered: it still waits in nav.\n");
                        self.finish("end_turn");
                        return;
                    }
                };
                let answer = PermissionAnswer {
                    decision: decision.into(),
                    message: None,
                };
                match self
                    .client
                    .answer_permission_bound(&self.id, &request_id, answer, binding.as_ref())
                    .await
                {
                    Ok(()) => self.await_next_turn(),
                    Err(error) => tracing::warn!(?error, "permission answer not taken"),
                }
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
        if result["action"] != "accept" {
            return Err("The question was not answered.".into());
        }
        let content = &result["content"];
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
                self.adapter.peer.withdraw(*request);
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
