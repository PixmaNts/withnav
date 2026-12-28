//! Questions put to the owner on Telegram and the press that answers them: a persona's call in a
//! conversation, a workflow step, an outside agent's request. One message shape and one outcome
//! of a press; what answers a press still belongs to the conversation, the engine or the agent.

use std::sync::Arc;

use serde_json::{Value, json};

use super::place::Target;
use super::run_questions::deadline_text;
use super::{CHUNK, ChannelError, Inner, phone_question};
use crate::agent_asks::{NotAnswered, Untold};

/// The start of the `callback_data` of an outside agent's question button.
pub(super) const PREFIX: &str = "agent:";

/// A part of the text Telegram draws apart: a code block or a quotation.
#[derive(Debug, Clone, Copy)]
struct Span {
    kind: &'static str,
    offset: usize,
    length: usize,
}

impl Span {
    fn entity(self) -> Value {
        json!({"type": self.kind, "offset": self.offset, "length": self.length})
    }
}

/// One button under a question: its label and the data Telegram sends back.
#[derive(Debug, Clone)]
pub(super) struct Button {
    pub text: String,
    pub data: String,
}

impl Button {
    pub(super) fn new(text: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            data: data.into(),
        }
    }

    fn json(&self) -> Value {
        json!({"text": self.text, "callback_data": self.data})
    }
}

/// A question put to the owner: its words, the parts Telegram marks apart, and its buttons.
pub(super) struct Question {
    pub text: String,
    spans: Vec<Span>,
    pub rows: Vec<Vec<Button>>,
}

impl Question {
    pub(super) fn new(written: Written, rows: Vec<Vec<Button>>) -> Self {
        Self {
            text: written.text,
            spans: written.spans,
            rows,
        }
    }

    /// The `sendMessage` body of the question in `target`.
    pub(super) fn body(&self, target: &Target) -> Value {
        let keyboard: Vec<Vec<Value>> = self
            .rows
            .iter()
            .map(|row| row.iter().map(Button::json).collect())
            .collect();
        let mut body = json!({
            "chat_id": target.chat_id,
            "text": self.text,
            "reply_markup": {"inline_keyboard": keyboard},
            "link_preview_options": {"is_disabled": true},
        });
        let entities = self.entities();
        if !entities.is_empty() {
            body["entities"] = json!(entities);
        }
        if let Some(topic) = target.topic {
            body["message_thread_id"] = json!(topic);
        }
        body
    }

    pub(super) fn entities(&self) -> Vec<Value> {
        self.spans.iter().map(|span| span.entity()).collect()
    }
}

/// What becomes of a question's message after a press.
pub(super) enum Reply {
    /// Only the toast answers the press; the message stays as it is.
    Toast(Option<String>),
    /// A toast answers the press and the buttons leave the message.
    Cleared(Option<String>),
    /// The outcome is written under the question and its buttons leave.
    Written(String),
}

/// The question's words as they are written: Bosco's lines, and the call's or run's own text in
/// blocks that keep every space and line, so no line of it can pass for a sentence of Bosco.
#[derive(Default)]
pub(super) struct Written {
    pub text: String,
    spans: Vec<Span>,
    pub misleading: bool,
}

impl Written {
    /// Appends trusted text as written.
    pub(super) fn raw(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Appends `text` with every misleading character written out, odd spaces too when `strict`.
    pub(super) fn push(&mut self, text: &str, strict: bool) {
        for c in text.chars() {
            if misleads(c) || strict && odd_space(c) {
                self.misleading = true;
                self.text.push_str(&format!("⟨U+{:04X}⟩", u32::from(c)));
            } else {
                self.text.push(c);
            }
        }
    }

    pub(super) fn line(&mut self, text: &str, strict: bool) {
        self.text.push('\n');
        self.push(text, strict);
    }

    /// A line naming a path: one that runs over lines could pass for Bosco's next one.
    pub(super) fn path(&mut self, label: &str, path: &str) {
        self.misleading |= path.contains(['\n', '\t']);
        self.line(
            &format!("{label} : {}", path.replace('\n', "⟨U+000A⟩")),
            true,
        );
    }

    /// A labelled call field in a `pre` block.
    pub(super) fn block(&mut self, label: &str, text: &str, strict: bool) {
        self.line(&format!("{label} :"), false);
        self.text.push('\n');
        let from = units(&self.text);
        self.push(text, strict);
        self.spans.push(Span {
            kind: "pre",
            offset: from,
            length: units(&self.text) - from,
        });
    }

    /// A passage of data in a quotation of its own.
    pub(super) fn quote(&mut self, text: &str) {
        let from = units(&self.text);
        self.text.push_str(text);
        self.spans.push(Span {
            kind: "blockquote",
            offset: from,
            length: units(text),
        });
    }
}

/// A character the question would not show as it is: what is approved must be what is read.
fn misleads(c: char) -> bool {
    !matches!(c, '\n' | '\t')
        && (bosco_core::display::invisible(c)
            || bosco_core::display::visible(&c.to_string()) != c.to_string())
}

/// A space a reader takes for the plain one, which a shell and a file system do not.
fn odd_space(c: char) -> bool {
    c.is_whitespace() && !matches!(c, ' ' | '\n' | '\t')
}

pub(super) fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A call's question: cut to one message when `refusal` says why it cannot be approved here, its
/// buttons carrying `<prefix><id>:<o|a|r>`.
pub(super) fn call_question(
    id: &str,
    prefix: &str,
    mut written: Written,
    head: usize,
    refusal: Option<String>,
    always: bool,
) -> Question {
    let mut text = written.text;
    if let Some(refusal) = &refusal {
        // Room for the line that says why.
        let mut used = 0;
        text = text
            .chars()
            .take_while(|c| {
                used += c.len_utf16();
                used <= (CHUNK - 200).max(head)
            })
            .collect();
        text.push_str(&format!("\n\n{refusal}"));
    }
    let kept = units(&text);
    written.spans = written
        .spans
        .into_iter()
        .filter(|span| span.offset < kept)
        .map(|span| Span {
            length: span.length.min(kept - span.offset),
            ..span
        })
        .filter(|span| span.length > 0)
        .collect();
    written.text = text;
    let mut row = Vec::new();
    if refusal.is_none() {
        row.push(Button::new("Autoriser une fois", format!("{prefix}{id}:o")));
        if always {
            row.push(Button::new("Toujours", format!("{prefix}{id}:a")));
        }
    }
    row.push(Button::new("Refuser", format!("{prefix}{id}:r")));
    Question::new(written, vec![row])
}

impl Inner {
    /// Sends `question` in `target`.
    pub(super) async fn pose_question(
        &self,
        question: &Question,
        target: &Target,
    ) -> Result<Value, ChannelError> {
        self.send_message(&question.body(target)).await
    }

    /// Answers the press toast and applies what becomes of the question's message.
    pub(super) async fn finish_press(&self, query: &str, message: &Value, reply: Reply) {
        match reply {
            Reply::Toast(said) => self.answer_callback(query, said.as_deref()).await,
            Reply::Cleared(said) => {
                self.answer_callback(query, said.as_deref()).await;
                self.clear_keyboard(message).await;
            }
            Reply::Written(said) => {
                self.answer_callback(query, Some(&said)).await;
                self.settle(message, &said).await;
            }
        }
    }

    /// Puts an outside agent's question before the owner, and rewrites it once it is settled.
    pub(super) async fn ask_agent_question(
        self: &Arc<Self>,
        untold: Untold,
    ) -> Result<(), ChannelError> {
        let Some(chat_id) = self.config.private_chat else {
            return Ok(());
        };
        let question = phone_question::agent_question(
            &untold,
            &deadline_text(&untold.ask.expires_at, self.zone()),
        );
        let target = Target {
            chat_id,
            topic: None,
        };
        let sent = self.pose_question(&question, &target).await?;
        let message = json!({"message_id": sent["message_id"], "chat": {"id": chat_id},
                             "text": question.text, "entities": question.entities()});
        let this = Arc::clone(self);
        let mut settled = untold.settled;
        tokio::spawn(async move {
            let how = settled.wait_for(Option::is_some).await;
            if let Some(how) = how.ok().and_then(|how| *how) {
                this.settle(&message, how.words()).await;
            }
        });
        Ok(())
    }

    /// The owner's press `<question id>:<o|r>`: the first answer of the question counts.
    pub(super) fn press_agent_question(&self, data: &str) -> Reply {
        let (id, choice) = data.rsplit_once(':').unwrap_or((data, ""));
        let Some(host) = self.host.upgrade() else {
            return Reply::Toast(None);
        };
        match host.agent_runs.asks.answer(id, Some(choice == "o")) {
            Ok(how) => Reply::Toast(Some(how.words().to_owned())),
            Err(refused @ NotAnswered::Gone(_)) => Reply::Cleared(Some(refused.words())),
            Err(refused) => Reply::Toast(Some(refused.words())),
        }
    }
}
