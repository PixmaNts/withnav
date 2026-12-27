//! The owner's search in what was said with every persona this host serves. Each persona keeps
//! its own conversation database, so each is searched through its own service, side by side,
//! within one deadline.

use std::time::{Duration, Instant};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use withnav_harness::session::store::search::{Cut, Excerpt, MatchedIn, SearchHit, SearchTerms};

use super::conversations::{conversations, owner_only};
use super::{
    Caller, HostState,
    problem::{self, Refusal},
};

/// Most conversations one answer lists.
const MAX_RESULTS: usize = 50;

/// How long one search may read, all personas together.
const BUDGET: Duration = Duration::from_secs(2);

/// Accepted length of the trimmed query, in characters.
const QUERY_CHARS: std::ops::RangeInclusive<usize> = 2..=200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchQuery {
    q: String,
}

#[derive(Serialize)]
struct Answer {
    results: Vec<Found>,
    /// `count` or `time` when conversations that may match are missing; else `null`.
    truncated: Option<&'static str>,
    /// The personas whose conversations could not be read.
    unreadable: Vec<String>,
}

#[derive(Serialize)]
struct Found {
    persona: String,
    conversation: String,
    title: Option<String>,
    at: String,
    /// Whose words matched: `owner`, `persona`, or `title` when only the title did.
    author: &'static str,
    /// The event that holds the words, and the persona's turn, to open the conversation there.
    #[serde(skip_serializing_if = "Option::is_none")]
    seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_id: Option<String>,
    excerpt: Around,
}

#[derive(Serialize)]
struct Around {
    before: String,
    r#match: String,
    after: String,
}

impl Found {
    fn new(persona: &str, hit: SearchHit) -> Self {
        let (author, seq, turn_id) = match hit.matched_in {
            MatchedIn::Title => ("title", None, None),
            MatchedIn::Captain { seq } => ("owner", Some(seq), None),
            MatchedIn::Agent { seq, turn_id } => ("persona", Some(seq), Some(turn_id)),
        };
        let Excerpt {
            before,
            matched,
            after,
        } = hit.excerpt;
        Self {
            persona: persona.to_owned(),
            conversation: hit.session_id.to_string(),
            title: hit.title,
            at: hit.at,
            author,
            seq,
            turn_id,
            excerpt: Around {
                before,
                r#match: matched,
                after,
            },
        }
    }
}

/// `GET /api/v1/conversations/search?q=`: the conversations, of every persona, whose title or
/// words hold every word of `q` whatever their case and accents, one result each, latest first.
/// `503 search_busy` when the host already runs as many searches as it allows.
pub(super) async fn search(
    State(state): State<HostState>,
    Extension(caller): Extension<Caller>,
    query: Result<Query<SearchQuery>, QueryRejection>,
) -> Result<Response, Refusal> {
    owner_only(caller)?;
    let served = conversations(&state)?;
    let Ok(Query(SearchQuery { q })) = query else {
        return Err(problem::malformed().into());
    };
    let q = q.trim();
    if !QUERY_CHARS.contains(&q.chars().count()) {
        return Err(problem::malformed().into());
    }
    let Some(terms) = SearchTerms::parse(q) else {
        return Err(problem::malformed().into());
    };
    let Some(place) = served.place(&served.searches).await else {
        return Err(
            problem::problem(StatusCode::SERVICE_UNAVAILABLE, "search_busy", vec![]).into(),
        );
    };
    // In a task of its own: a page that gives up on its request does not stop the databases being
    // read, so the place is held until they are.
    let chats = served.chats();
    let pages = tokio::spawn(async move {
        let _place = place;
        let deadline = Instant::now() + BUDGET;
        futures_util::future::join_all(chats.iter().map(|chat| {
            let terms = terms.clone();
            async move {
                let page = match chat.workspace_text() {
                    Ok(workspace) => {
                        let history = chat.service.history();
                        history
                            .search(workspace, terms, MAX_RESULTS, deadline)
                            .await
                    }
                    Err(error) => Err(error.to_string()),
                };
                (chat.persona.id().to_owned(), page)
            }
        }))
        .await
    })
    .await;
    let pages = match pages {
        Ok(pages) => pages,
        Err(error) => {
            tracing::error!(%error, "the conversation search stopped");
            return Err(problem::internal().into());
        }
    };

    let mut answer = Answer {
        results: Vec::new(),
        truncated: None,
        unreadable: Vec::new(),
    };
    let mut cuts = Vec::new();
    for (persona, page) in pages {
        match page {
            Ok(page) => {
                cuts.extend(page.cut);
                let found = page.hits.into_iter().map(|hit| Found::new(&persona, hit));
                answer.results.extend(found);
            }
            Err(error) => {
                tracing::error!(%error, persona, "conversations could not be searched");
                answer.unreadable.push(persona);
            }
        }
    }
    // The stamps are RFC 3339 in UTC, all written by this host: they sort as text.
    answer.results.sort_by(|a, b| b.at.cmp(&a.at));
    if answer.results.len() > MAX_RESULTS {
        answer.results.truncate(MAX_RESULTS);
        cuts.push(Cut::Count);
    }
    answer.truncated = if cuts.contains(&Cut::Time) {
        Some("time")
    } else {
        cuts.first().map(|_| "count")
    };
    Ok(Json(answer).into_response())
}
