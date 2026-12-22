//! Searches what was said in a workspace's conversations: the Captain's messages, the agent's
//! replies and the questions it asked, and the titles. Tool calls and results, private reasoning,
//! notes of other senders and child sessions are never searched.
//!
//! The words are compared without case or accents. SQLite compares neither here (its `LIKE` folds
//! ASCII case only, and this build has no user functions), so SQL selects the events that hold
//! words, newest first, and Rust compares them. A search is bounded in results and in time and says
//! when it left something out.

use std::sync::Arc;
use std::time::Instant;

use rusqlite::{Transaction, params};
use serde::Deserialize;
use ulid::Ulid;

use super::HistoryStore;
use super::read::{blocking, with_read_tx};
use crate::bus::command::is_captain_source;

/// Characters kept before and after the match in an excerpt.
const BEFORE: usize = 60;
const AFTER: usize = 120;

/// Most words one search holds.
const MAX_TERMS: usize = 8;

/// The words of a search, folded; a text matches when it holds all of them, in any order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTerms(Vec<String>);

impl SearchTerms {
    /// `None` for a query without a visible character, or with too many words.
    pub fn parse(query: &str) -> Option<Self> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(fold)
            .filter(|term| !term.is_empty())
            .collect();
        (1..=MAX_TERMS)
            .contains(&terms.len())
            .then_some(Self(terms))
    }

    /// The part of `text` around the first word, when `text` holds every word.
    fn excerpt(&self, text: &str) -> Option<Excerpt> {
        let folded = fold(text);
        let at = folded.find(self.0.first()?)?;
        if !self.0.iter().all(|term| folded.contains(term)) {
            return None;
        }
        let (start, end) = unfolded(text, at, at + self.0[0].len());
        let before: Vec<char> = one_line(&text[..start]).chars().collect();
        let after: Vec<char> = one_line(&text[end..]).chars().collect();
        let skipped = before.len().saturating_sub(BEFORE);
        let mut kept_before: String = before[skipped..].iter().collect();
        if skipped > 0 {
            kept_before.insert(0, '…');
        }
        let mut kept_after: String = after.iter().take(AFTER).collect();
        if after.len() > AFTER {
            kept_after.push('…');
        }
        Some(Excerpt {
            before: kept_before,
            matched: text[start..end].to_owned(),
            after: kept_after,
        })
    }
}

/// The part of a text around a match, on one line; `matched` is as it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    pub before: String,
    pub matched: String,
    pub after: String,
}

/// What a conversation matched on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchedIn {
    Title,
    /// The Captain's message stored as event `seq`.
    Captain {
        seq: u64,
    },
    /// The agent's words of turn `turn_id`, stored as event `seq`.
    Agent {
        seq: u64,
        turn_id: String,
    },
}

/// One conversation with its newest matching message, or its title when only that matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub session_id: Ulid,
    pub title: Option<String>,
    /// RFC 3339: when the message was stored; the conversation's last activity for a title.
    pub at: String,
    pub matched_in: MatchedIn,
    pub excerpt: Excerpt,
}

/// Why a search stopped before reading everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// More conversations match than were asked for.
    Count,
    /// The time ran out: older conversations were not read.
    Time,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    pub cut: Option<Cut>,
}

impl HistoryStore {
    /// The root conversations of `workspace` (compared exactly) whose words hold every one of
    /// `terms`, by their newest matching message: the `limit` newest matches, newest first, among
    /// what was read until `deadline`. The database itself is interrupted then, whatever it reads.
    pub async fn search(
        &self,
        workspace: &str,
        terms: SearchTerms,
        limit: usize,
        deadline: Instant,
    ) -> Result<SearchPage, String> {
        let path = Arc::clone(&self.path);
        let workspace = workspace.to_owned();
        let (give, handle) = tokio::sync::oneshot::channel();
        let reading = blocking(move || {
            with_read_tx(&path, |tx| {
                let _ = give.send(tx.get_interrupt_handle());
                let mut kept = Newest::new(limit);
                let ended = search_tx(tx, &workspace, &terms, deadline, &mut kept);
                let interrupted = match ended {
                    Ok(ended) => ended == Ended::Deadline,
                    Err(error)
                        if error.sqlite_error_code()
                            == Some(rusqlite::ErrorCode::OperationInterrupted) =>
                    {
                        true
                    }
                    Err(error) => return Err(format!("search: {error}")),
                };
                Ok(kept.page(interrupted))
            })
        });
        tokio::pin!(reading);
        tokio::select! {
            page = &mut reading => return page,
            () = tokio::time::sleep_until(deadline.into()) => {}
        }
        // A statement started after this sees the deadline itself, before its first row.
        if let Ok(handle) = handle.await {
            handle.interrupt();
        }
        reading.await
    }
}

/// The newest matches met so far.
struct Newest {
    limit: usize,
    /// Newest first; the stamps are RFC 3339 in UTC with milliseconds, so they sort as text.
    hits: Vec<SearchHit>,
    left_out: bool,
}

impl Newest {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            hits: Vec::new(),
            left_out: false,
        }
    }

    fn push(&mut self, hit: SearchHit) {
        let at = self.hits.partition_point(|kept| kept.at >= hit.at);
        self.hits.insert(at, hit);
        if self.hits.len() > self.limit {
            self.hits.pop();
            self.left_out = true;
        }
    }

    /// Whether nothing last active at `updated_at` can change the answer any more: it is full,
    /// known to leave a match out, and every match it holds is newer.
    fn settled(&self, updated_at: &str) -> bool {
        self.left_out
            && self
                .hits
                .last()
                .is_none_or(|oldest| oldest.at.as_str() > updated_at)
    }

    fn page(self, interrupted: bool) -> SearchPage {
        SearchPage {
            hits: self.hits,
            cut: match (interrupted, self.left_out) {
                (true, _) => Some(Cut::Time),
                (false, true) => Some(Cut::Count),
                (false, false) => None,
            },
        }
    }
}

#[derive(PartialEq, Eq)]
enum Ended {
    Complete,
    Deadline,
}

impl HistoryStore {
    /// Whether a message received by any session of this database holds `text`, exactly.
    pub async fn message_holds(&self, text: &str) -> Result<bool, String> {
        // Compared as the events are stored: JSON, where a quote or a backslash is escaped.
        let quoted = serde_json::Value::from(text).to_string();
        let needle = quoted[1..quoted.len() - 1].to_owned();
        let path = Arc::clone(&self.path);
        blocking(move || {
            with_read_tx(&path, |tx| {
                tx.prepare(
                    "SELECT 1 FROM events WHERE kind = 'message.received' AND instr(envelope, ?1)",
                )
                .and_then(|mut held| held.exists([needle]))
                .map_err(|error| format!("message lookup: {error}"))
            })
        })
        .await
    }
}

/// The fields of a stored event a search reads; everything else is skipped while parsing.
#[derive(Deserialize)]
struct Stored {
    #[serde(default)]
    occurred_at: String,
    payload: Said,
}

#[derive(Deserialize)]
struct Said {
    source: Option<String>,
    content: Option<String>,
    secret: Option<serde::de::IgnoredAny>,
    turn_id: Option<String>,
    message: Option<Reply>,
    question: Option<String>,
    question_call_id: Option<String>,
}

#[derive(Deserialize)]
struct Reply {
    text: Option<String>,
}

fn search_tx(
    tx: &Transaction<'_>,
    workspace: &str,
    terms: &SearchTerms,
    deadline: Instant,
    kept: &mut Newest,
) -> rusqlite::Result<Ended> {
    let late = || Instant::now() >= deadline;
    let mut sessions = tx.prepare(
        "SELECT s.id, s.title, s.updated_at FROM sessions s
         WHERE s.workspace = ?1
           AND NOT EXISTS (SELECT 1 FROM child_links c WHERE c.child_id = s.id)
         ORDER BY s.updated_at DESC, s.id DESC",
    )?;
    let mut events = tx.prepare(
        "SELECT seq, envelope FROM events
         WHERE session_id = ?1 AND kind IN ('message.received', 'llm.response', 'agent.yield')
         ORDER BY seq DESC",
    )?;
    if late() {
        return Ok(Ended::Deadline);
    }
    let mut sessions = sessions.query([workspace])?;
    while let Some(row) = sessions.next()? {
        if late() {
            return Ok(Ended::Deadline);
        }
        let (id, title, updated_at): (String, Option<String>, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?);
        // A conversation is active at its newest message or later, and they come latest first.
        if kept.settled(&updated_at) {
            break;
        }
        let Ok(session_id) = id.parse::<Ulid>() else {
            continue;
        };
        let mut found = None;
        let mut rows = events.query(params![id])?;
        while let Some(row) = rows.next()? {
            if late() {
                return Ok(Ended::Deadline);
            }
            // An event another version wrote differently holds no words this one can show.
            let Ok(stored) = serde_json::from_str::<Stored>(row.get_ref(1)?.as_str()?) else {
                continue;
            };
            let seq = row.get::<_, i64>(0)?.max(0) as u64;
            let Some((matched_in, text)) = words(seq, stored.payload) else {
                continue;
            };
            if let Some(excerpt) = terms.excerpt(&text) {
                found = Some((stored.occurred_at, matched_in, excerpt));
                break;
            }
        }
        let found = found.or_else(|| {
            let excerpt = terms.excerpt(title.as_deref()?)?;
            Some((updated_at, MatchedIn::Title, excerpt))
        });
        if let Some((at, matched_in, excerpt)) = found {
            kept.push(SearchHit {
                session_id,
                title,
                at,
                matched_in,
                excerpt,
            });
        }
    }
    Ok(Ended::Complete)
}

/// What an event says and who said it; `None` for a note of another sender, the host's answer to
/// a secret request and a pause nobody asked a question in.
fn words(seq: u64, said: Said) -> Option<(MatchedIn, String)> {
    if let Some(source) = said.source {
        if !is_captain_source(&source) || said.secret.is_some() {
            return None;
        }
        let mut text = said.content?;
        text.truncate(crate::mcp::captain_prose(&text).len());
        return Some((MatchedIn::Captain { seq }, text));
    }
    let text = match said.message {
        Some(reply) => reply.text?,
        None => {
            said.question_call_id?;
            said.question?
        }
    };
    let turn_id = said.turn_id?;
    Some((MatchedIn::Agent { seq, turn_id }, text))
}

/// `text` with every run of white space as one space.
fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c.is_whitespace() {
            true if out.ends_with(' ') => {}
            true => out.push(' '),
            false => out.push(c),
        }
    }
    out
}

/// `text` without case, accents or typographic quotes and spaces, for comparison only.
fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        fold_char(c, &mut out);
    }
    out
}

/// The bytes of `text` whose folded form spans `from..to` of [`fold`]`(text)`, with the combining
/// accents that follow.
fn unfolded(text: &str, from: usize, to: usize) -> (usize, usize) {
    let mut folded = String::new();
    let mut start = None;
    let mut end = text.len();
    for (at, c) in text.char_indices() {
        let before = folded.len();
        fold_char(c, &mut folded);
        if before >= to && folded.len() > before {
            end = at;
            break;
        }
        if start.is_none() && folded.len() > from {
            start = Some(at);
        }
    }
    (start.unwrap_or(end), end)
}

fn fold_char(c: char, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    for c in c.to_lowercase() {
        let base = match c {
            '\u{300}'..='\u{36f}' => "",
            'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' | '\u{1ea1}'..='\u{1eb7}' => "a",
            'æ' => "ae",
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
            'ď' | 'đ' | 'ð' => "d",
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | '\u{1eb9}'..='\u{1ec7}' => "e",
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
            'ĥ' | 'ħ' => "h",
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' | '\u{1ec9}'..='\u{1ecb}' => "i",
            'ĵ' => "j",
            'ķ' => "k",
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
            'ñ' | 'ń' | 'ņ' | 'ň' => "n",
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ǒ' | '\u{1ecd}'..='\u{1ee3}' => "o",
            'œ' => "oe",
            'ŕ' | 'ŗ' | 'ř' => "r",
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
            'ß' => "ss",
            'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ǔ' | '\u{1ee5}'..='\u{1ef1}' => {
                "u"
            }
            'ŵ' => "w",
            'ý' | 'ÿ' | 'ŷ' | '\u{1ef3}'..='\u{1ef9}' => "y",
            'ź' | 'ż' | 'ž' => "z",
            '‘' | '’' | 'ʼ' => "'",
            '\u{a0}' | '\u{2009}' | '\u{202f}' => " ",
            other => {
                out.push(other);
                continue;
            }
        };
        out.push_str(base);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::event::{EventEnvelope, EventKind};
    use serde_json::{Value, json};
    use std::time::Duration;

    struct Store {
        _temp: tempfile::TempDir,
        path: std::path::PathBuf,
        history: HistoryStore,
    }

    impl Store {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("history.db");
            Self {
                history: HistoryStore::open(&path).unwrap(),
                path,
                _temp: temp,
            }
        }

        async fn session(&self, workspace: &str) -> Ulid {
            let id = Ulid::generate();
            self.history
                .record_session(id, workspace, "m", false)
                .await
                .unwrap();
            id
        }

        async fn event(&self, id: Ulid, seq: u64, kind: EventKind, payload: Value) {
            self.history
                .append_event_acked(id, EventEnvelope::new(id, seq, kind, payload))
                .await
                .unwrap();
        }

        async fn captain(&self, id: Ulid, seq: u64, text: &str) {
            self.event(
                id,
                seq,
                EventKind::MessageReceived,
                json!({"source": "user:http", "content": text}),
            )
            .await;
        }

        async fn agent(&self, id: Ulid, seq: u64, text: &str, thinking: &str) {
            self.event(
                id,
                seq,
                EventKind::LlmResponse,
                json!({"turn_id": "t1", "step_id": "s", "message": {"text": text, "thinking": thinking}}),
            )
            .await;
        }

        async fn find(&self, query: &str) -> SearchPage {
            self.history
                .search("/w", SearchTerms::parse(query).unwrap(), 50, soon())
                .await
                .unwrap()
        }
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[tokio::test]
    async fn both_sides_are_found_without_case_or_accents_with_the_text_as_written() {
        let store = Store::new();
        let (a, b) = (store.session("/w").await, store.session("/w").await);
        store
            .captain(a, 1, "Peux-tu relire\nmon RELEVÉ d’août ?")
            .await;
        // Decomposed: `e` followed by a combining acute accent.
        store
            .agent(b, 4, "Le releve\u{301} de l'œuvre est classé.", "")
            .await;
        let page = store.find("releve").await;
        assert_eq!(page.cut, None);
        let found: std::collections::BTreeMap<_, _> =
            page.hits.iter().map(|hit| (hit.session_id, hit)).collect();
        assert_eq!(found.len(), 2);
        assert_eq!(found[&a].matched_in, MatchedIn::Captain { seq: 1 });
        assert_eq!(
            found[&a].excerpt,
            Excerpt {
                before: "Peux-tu relire mon ".into(),
                matched: "RELEVÉ".into(),
                after: " d’août ?".into()
            }
        );
        assert_eq!(
            found[&b].matched_in,
            MatchedIn::Agent {
                seq: 4,
                turn_id: "t1".into()
            }
        );
        assert_eq!(found[&b].excerpt.matched, "releve\u{301}");
        assert_eq!(store.find("D'AOUT").await.hits.len(), 1);
        assert_eq!(store.find("oeuvre").await.hits.len(), 1);
        // Every word must be there, in any order.
        assert_eq!(store.find("août relevé").await.hits.len(), 1);
        assert_eq!(store.find("août budget").await.hits.len(), 0);
    }

    #[tokio::test]
    async fn nothing_the_owner_or_the_agent_did_not_say_is_searched() {
        let store = Store::new();
        let id = store.session("/w").await;
        store.agent(id, 1, "bonjour", "needle in private").await;
        store
            .event(
                id,
                2,
                EventKind::ToolPostCall,
                json!({"tool_call_id": "c", "name": "read", "status": "ok", "output": "needle"}),
            )
            .await;
        for (seq, source) in [(3, "metacognition"), (4, "subagent"), (5, "parent:agent")] {
            store
                .event(
                    id,
                    seq,
                    EventKind::MessageReceived,
                    json!({"source": source, "content": "needle"}),
                )
                .await;
        }
        store
            .event(
                id,
                6,
                EventKind::MessageReceived,
                json!({"source": "user:http", "content": "needle", "secret": {"name": "KEY"}}),
            )
            .await;
        assert_eq!(store.find("needle").await.hits, []);
        store
            .event(
                id,
                7,
                EventKind::AgentYield,
                json!({"actor_id": "agent:main", "turn_id": "t2", "question": "Which needle?", "question_call_id": "q"}),
            )
            .await;
        assert_eq!(
            store.find("needle").await.hits[0].matched_in,
            MatchedIn::Agent {
                seq: 7,
                turn_id: "t2".into()
            }
        );
    }

    #[tokio::test]
    async fn a_conversation_is_one_result_on_its_newest_message_or_else_its_title() {
        let store = Store::new();
        let id = store.session("/w").await;
        store
            .history
            .set_title(id, "Vacances à Rome".into())
            .await
            .unwrap();
        store.captain(id, 1, "un train").await;
        store.captain(id, 2, "encore un train").await;
        let page = store.find("train").await;
        assert_eq!(page.hits.len(), 1);
        assert_eq!(page.hits[0].matched_in, MatchedIn::Captain { seq: 2 });
        assert_eq!(page.hits[0].title.as_deref(), Some("Vacances à Rome"));
        let page = store.find("rome").await;
        assert_eq!(page.hits[0].matched_in, MatchedIn::Title);
        assert_eq!(page.hits[0].excerpt.matched, "Rome");
        // Characters LIKE would read as wildcards are ordinary ones.
        assert_eq!(store.find("tr%n").await.hits, []);
        assert_eq!(store.find("tra_n").await.hits, []);
    }

    #[tokio::test]
    async fn another_workspace_and_child_sessions_are_not_searched() {
        let store = Store::new();
        let parent = store.session("/w").await;
        let child = store.session("/w").await;
        let elsewhere = store.session("/w2").await;
        store
            .history
            .create_child_link(
                child,
                "helper".into(),
                "g".into(),
                "{}".into(),
                4,
                EventEnvelope::new(parent, 0, EventKind::SubagentSpawned, json!({})),
            )
            .await
            .unwrap();
        for id in [parent, child, elsewhere] {
            store.captain(id, 1, "needle").await;
        }
        let page = store.find("needle").await;
        let ids: Vec<_> = page.hits.iter().map(|hit| hit.session_id).collect();
        assert_eq!(ids, [parent]);
    }

    #[tokio::test]
    async fn a_search_cut_by_count_or_time_says_so() {
        let store = Store::new();
        for _ in 0..3 {
            let id = store.session("/w").await;
            store.captain(id, 1, "needle").await;
        }
        let terms = SearchTerms::parse("needle").unwrap();
        let three = store.history.search("/w", terms.clone(), 3, soon()).await;
        assert_eq!(three.as_ref().unwrap().hits.len(), 3);
        assert_eq!(three.unwrap().cut, None);
        let two = store.history.search("/w", terms.clone(), 2, soon()).await;
        assert_eq!(two.as_ref().unwrap().hits.len(), 2);
        assert_eq!(two.unwrap().cut, Some(Cut::Count));
        let late = store.history.search("/w", terms, 3, Instant::now()).await;
        assert_eq!(late.unwrap().cut, Some(Cut::Time));
    }

    #[tokio::test]
    async fn a_text_is_found_in_any_received_message_of_the_database() {
        let store = Store::new();
        let (a, b) = (store.session("/w").await, store.session("/w2").await);
        store.captain(b, 1, "Voir `d/é_%.pdf`").await;
        store.agent(a, 1, "d/autre.pdf", "").await;
        let held = async |text: &str| store.history.message_holds(text).await.unwrap();
        assert!(held("d/é_%.pdf").await);
        assert!(!held("d/éxx.pdf").await);
        assert!(!held("d/autre.pdf").await);
    }

    // Given a conversation active a moment ago whose match is old, and one quiet since whose
    //   match is recent
    // When only one result is asked for
    // Then it is the recent match, and the search says another conversation matches
    #[tokio::test]
    async fn the_newest_matches_are_kept_not_the_most_active_conversations() {
        let store = Store::new();
        let (busy, quiet) = (store.session("/w").await, store.session("/w").await);
        let pause = || tokio::time::sleep(Duration::from_millis(5));
        store.captain(busy, 1, "needle").await;
        pause().await;
        store.captain(quiet, 1, "needle").await;
        pause().await;
        store.captain(busy, 2, "something else").await;
        let terms = SearchTerms::parse("needle").unwrap();
        let page = store.history.search("/w", terms.clone(), 1, soon()).await;
        let page = page.unwrap();
        assert_eq!(page.hits[0].session_id, quiet);
        assert_eq!((page.hits.len(), page.cut), (1, Some(Cut::Count)));
        let both = store.history.search("/w", terms, 2, soon()).await.unwrap();
        let order: Vec<_> = both.hits.iter().map(|hit| hit.session_id).collect();
        assert_eq!((order, both.cut), (vec![quiet, busy], None));
    }

    // Given so many conversations, or so many events without words in one, that reading them takes
    //   far longer than the time allowed
    // Then the search ends at its deadline and says so, whatever it was reading
    #[tokio::test]
    async fn the_deadline_holds_while_conversations_and_events_are_only_walked() {
        for (sessions, events) in [(150_000, 0), (1, 600_000)] {
            let store = Store::new();
            {
                let mut connection = rusqlite::Connection::open(&store.path).unwrap();
                let tx = connection.transaction().unwrap();
                let title = "un titre ordinaire ".repeat(8);
                for n in 0..sessions {
                    tx.prepare_cached(
                        "INSERT INTO sessions (id, workspace, model, title, created_at, updated_at)
                         VALUES (?1, '/w', 'm', ?2, 't', ?3)",
                    )
                    .unwrap()
                    .execute(params![
                        Ulid::from(n as u128).to_string(),
                        title,
                        n.to_string()
                    ])
                    .unwrap();
                }
                for seq in 0..events {
                    tx.prepare_cached("INSERT INTO events VALUES (?1, ?2, 'tool.post_call', '{}')")
                        .unwrap()
                        .execute(params![Ulid::from(0u128).to_string(), seq])
                        .unwrap();
                }
                tx.commit().unwrap();
            }
            let terms = SearchTerms::parse("introuvable").unwrap();
            let started = Instant::now();
            let whole = store.history.search("/w", terms.clone(), 50, soon()).await;
            assert_eq!(whole.unwrap().cut, None);
            let whole = started.elapsed();
            let started = Instant::now();
            let deadline = started + whole / 20;
            let page = store.history.search("/w", terms, 50, deadline).await;
            let took = started.elapsed();
            assert_eq!(page.unwrap().cut, Some(Cut::Time));
            assert!(
                took < whole / 3,
                "{took:?} of {whole:?}, {sessions} sessions"
            );
        }
    }

    #[test]
    fn a_query_without_a_word_or_with_too_many_is_refused() {
        for bad in ["", "  \n", "\u{301}", "a b c d e f g h i"] {
            assert_eq!(SearchTerms::parse(bad), None, "{bad:?}");
        }
        assert!(SearchTerms::parse("a b c d e f g h").is_some());
    }

    #[tokio::test]
    async fn an_excerpt_is_cut_around_the_match_on_character_boundaries() {
        let store = Store::new();
        let id = store.session("/w").await;
        let text = format!("{}aiguille{}", "é ".repeat(100), " ü".repeat(200));
        store.captain(id, 1, &text).await;
        let excerpt = &store.find("aiguille").await.hits[0].excerpt;
        assert!(excerpt.before.starts_with('…') && excerpt.after.ends_with('…'));
        assert_eq!(excerpt.before.chars().count(), BEFORE + 1);
        assert_eq!(excerpt.after.chars().count(), AFTER + 1);
    }

    // Five thousand messages, each followed by a tool result a search must skip. The words
    // searched are nowhere, the slowest case: every message is read.
    #[tokio::test]
    async fn five_thousand_messages_are_searched_well_within_the_time_a_page_waits() {
        let store = Store::new();
        let mut ids = Vec::new();
        for _ in 0..100 {
            ids.push(store.session("/w").await);
        }
        {
            let mut connection = rusqlite::Connection::open(&store.path).unwrap();
            let tx = connection.transaction().unwrap();
            let prose = "Voici une réponse assez longue sur les relevés du mois. ".repeat(12);
            let output = "x".repeat(8_000);
            for n in 0..5_000u64 {
                let id = ids[(n % 100) as usize];
                let said = if n.is_multiple_of(2) {
                    (
                        EventKind::MessageReceived,
                        json!({"source": "user:http", "content": prose}),
                    )
                } else {
                    (
                        EventKind::LlmResponse,
                        json!({"turn_id": "t", "message": {"text": prose, "thinking": prose}}),
                    )
                };
                let tool = (EventKind::ToolPostCall, json!({"output": output}));
                for (slot, (kind, payload)) in [said, tool].into_iter().enumerate() {
                    let seq = n * 2 + slot as u64;
                    let envelope = EventEnvelope::new(id, seq, kind, payload);
                    tx.execute(
                        "INSERT INTO events (session_id, seq, kind, envelope) VALUES (?1,?2,?3,?4)",
                        params![
                            id.to_string(),
                            seq as i64,
                            envelope.kind,
                            serde_json::to_string(&envelope).unwrap()
                        ],
                    )
                    .unwrap();
                }
            }
            tx.commit().unwrap();
        }
        let started = Instant::now();
        let page = store.find("introuvable").await;
        let took = started.elapsed();
        println!("5000 messages searched in {took:?}");
        assert_eq!(page.hits, []);
        assert_eq!(page.cut, None);
        assert!(took < Duration::from_secs(10), "{took:?}");
        assert_eq!(store.find("releves mois").await.cut, Some(Cut::Count));
    }
}
