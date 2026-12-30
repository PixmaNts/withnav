//! The reflex layer: turns an inline-completion request (document text,
//! version, UTF-16 cursor) into a suggestion, with the reflex context
//! rendered as a comment block, prefix/suffix capping, a 150 ms debounce and
//! per-document cancellation of the superseded request. Also holds the
//! reflex-context cache the metacognition refreshes in the background.
//!
//! Pure text work (UTF-16 → byte conversion, capping, context block) is a
//! plain function so tests cover it without any model; [`ReflexService`]
//! adds the stateful parts (debounce, version staleness, cancellation) over
//! an injected [`FimModel`] seam.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::navigator::log::{LogRecord, NavLog, excerpt};
use crate::navigator::lsp::protocol::{
    InlineCompletionItem, InlineCompletionResult, Position, Range,
};
use crate::navigator::ports::{FimModel, FimRequest, ReflexContextModel, ReflexContextRequest};

/// Debounce after the last keystroke before a suggestion is asked for.
pub const DEBOUNCE_MS: u64 = 150;

/// Cap on the text before the cursor sent as the FIM prompt.
pub const MAX_PREFIX_BYTES: usize = 16 * 1024;
/// Cap on the text after the cursor sent as the FIM suffix.
pub const MAX_SUFFIX_BYTES: usize = 8 * 1024;
/// Cap on the rendered reflex context block, ~300 tokens (4 chars/token).
pub const MAX_CONTEXT_BYTES: usize = 1200;
/// Token budget of one suggestion.
pub const MAX_SUGGESTION_TOKENS: u64 = 128;

/// A suggestion the service produced, with what the caller needs to log and
/// to answer the inline-completion request.
#[derive(Debug, Clone)]
pub struct Suggestion {
    pub item: InlineCompletionItem,
    /// The id echoed back by the extension in `withnav/reflexShown`.
    pub request_id: String,
}

/// Language-aware line comment prefix for the reflex context block.
fn line_comment_prefix(language_id: &str) -> &'static str {
    match language_id {
        "rust" | "swift" | "kotlin" | "go" | "java" | "scala" | "c" | "cpp" | "javascript"
        | "typescript" | "json" | "css" | "scss" | "php" | "zig" => "//",
        "python" | "ruby" | "shellscript" | "bash" | "yaml" | "toml" | "perl" | "r" | "elixir" => {
            "#"
        }
        "lua" | "sql" => "--",
        "erlang" => "%",
        "html" | "xml" | "markdown" | "plaintext" => "<!--",
        _ => "//",
    }
}

/// Caps a text from the left (what follows the cursor: the FIM suffix).
/// Cuts on a char boundary only: a partial line is fine — the cursor
/// itself is usually mid-line.
fn cap_head(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut cut = max_bytes;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text[..cut].to_string()
}

/// Caps a text from the right (what precedes the cursor: the FIM prompt).
/// Cuts on a char boundary only, keeping the lines nearest the cursor.
fn cap_tail(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

/// Caps the rendered context block: char-boundary cut, then back off to
/// the last complete comment line so the block always ends with a newline
/// (the code prefix must start on its own line).
fn cap_context_block(block: &str, max_bytes: usize) -> String {
    if block.len() <= max_bytes {
        return block.to_string();
    }
    let mut cut = max_bytes;
    while cut > 0 && !block.is_char_boundary(cut) {
        cut -= 1;
    }
    match block[..cut].rfind('\n') {
        Some(nl) => block[..=nl].to_string(),
        None => String::new(),
    }
}

/// The reflex context block: the Captain's intent and nearby signatures,
/// rendered as comments in the file's language and capped at ~300 tokens.
/// Returns an empty string when there is no context.
pub fn render_context_block(reflex_context: &str, language_id: &str) -> String {
    let trimmed = reflex_context.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let prefix = line_comment_prefix(language_id);
    let suffix = if prefix == "<!--" { " -->" } else { "" };
    let header = " navigator context (intent + nearby signatures):";
    let mut block = format!("{prefix}{header}\n");
    for line in trimmed.lines() {
        let rendered = if prefix == "<!--" {
            format!("{prefix} {line}{suffix}")
        } else {
            format!("{prefix} {line}")
        };
        block.push_str(&rendered);
        block.push('\n');
    }
    cap_context_block(&block, MAX_CONTEXT_BYTES)
}

/// Converts an LSP position (line, UTF-16 character) to a byte offset in
/// the document text. Returns `None` when the position is out of bounds.
pub fn utf16_position_to_offset(text: &str, line: u32, character: u32) -> Option<usize> {
    // Lines are separated by `\n`; a `\r` before it belongs to the terminator
    // (CRLF documents), so the start is found on raw bytes, not by
    // re-adding one byte per line. A trailing newline opens one more, empty
    // line, where the cursor sits when typing at the end of a file.
    let mut line_start = 0usize;
    for _ in 0..line {
        let nl = text[line_start..].find('\n')?;
        line_start += nl + 1;
    }
    let rest = &text[line_start..];
    let line_text = rest.split('\n').next().unwrap_or(rest);
    let line_text = line_text.strip_suffix('\r').unwrap_or(line_text);
    let in_line = char_utf16_to_byte_offset(line_text, character as usize)?;
    Some(line_start + in_line)
}

/// Converts a UTF-16 code-unit offset within one line to a byte offset.
fn char_utf16_to_byte_offset(line: &str, units: usize) -> Option<usize> {
    let mut seen = 0usize;
    for (byte_idx, ch) in line.char_indices() {
        if seen >= units {
            return Some(byte_idx);
        }
        seen += ch.len_utf16();
    }
    if seen == units {
        Some(line.len())
    } else {
        None
    }
}

/// Builds the FIM request for a document position: capped prefix and
/// suffix, optionally preceded by the rendered reflex context block.
pub fn build_fim_request(
    doc_text: &str,
    offset: usize,
    reflex_context: &str,
    language_id: &str,
) -> FimRequest {
    // The prefix keeps its TAIL (the lines nearest the cursor); the suffix
    // keeps its HEAD (the lines just after it).
    let prefix = cap_tail(&doc_text[..offset], MAX_PREFIX_BYTES);
    let suffix = cap_head(&doc_text[offset..], MAX_SUFFIX_BYTES);
    let context = render_context_block(reflex_context, language_id);
    let prompt = if context.is_empty() {
        prefix
    } else {
        // The context block is comments: it must sit above the prefix's
        // code, never between the last (usually partial) prefix line and
        // the cursor, or it would break the syntax being completed.
        format!("{context}{prefix}")
    };
    FimRequest {
        prompt,
        suffix,
        max_tokens: MAX_SUGGESTION_TOKENS,
    }
}

/// Computes the end position of a suggestion: the cursor plus the text
/// inserted, advancing lines and UTF-16 characters as the text dictates.
fn end_position(start: Position, text: &str) -> Position {
    let mut line = start.line;
    let mut character = start.character;
    for ch in text.chars() {
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    Position { line, character }
}

/// Everything the caller must know about a suggestion attempt that did not
/// produce one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestOutcome {
    /// The debounced position was superseded before the model was called.
    Debounced,
    /// A newer request cancelled this one while the model was answering.
    Superseded,
    /// The document version moved while the model was answering.
    StaleVersion,
    /// The position lies outside the document; the model was not called.
    OutOfRange,
    /// The model returned nothing insertable (error or empty text).
    ModelSilent,
}

impl SuggestOutcome {
    /// Whether the model was called before the attempt ended: only then
    /// does the attempt belong in the cost log.
    pub fn called_model(&self) -> bool {
        match self {
            Self::Debounced | Self::OutOfRange => false,
            Self::Superseded | Self::StaleVersion | Self::ModelSilent => true,
        }
    }
}

/// The reflex service. Holds one in-flight request per document; a newer
/// request for the same document cancels the older one.
pub struct ReflexService {
    model: Arc<dyn FimModel>,
    per_document: Mutex<std::collections::HashMap<String, InFlight>>,
}

#[derive(Default)]
struct InFlight {
    /// Debounce timer target: (version, position) of the latest request
    /// that has not been sent yet.
    pending: Option<(i32, Position)>,
    cancel: Option<CancellationToken>,
}

impl ReflexService {
    pub fn new(model: Arc<dyn FimModel>) -> Self {
        Self {
            model,
            per_document: Mutex::new(Default::default()),
        }
    }

    /// Forgets a closed document: cancels its in-flight request and drops its
    /// entry, which otherwise lives as long as the server (one per file ever
    /// completed in).
    pub async fn close_document(&self, uri: &str) {
        if let Some(entry) = self.per_document.lock().await.remove(uri)
            && let Some(token) = entry.cancel
        {
            token.cancel();
        }
    }

    /// Requests a suggestion at the cursor. `doc_text`/`version` come from
    /// the full-sync document state; `position` is the LSP position
    /// (UTF-16 code units). The returned future resolves after the
    /// debounce with either a suggestion or why there is none.
    ///
    /// Cancellation contract: the caller drops this future only on
    /// document close; a newer call on the same uri cancels the older
    /// call's model request.
    pub async fn suggest(
        &self,
        uri: &str,
        doc_text: &str,
        version: i32,
        position: Position,
        reflex_context: &str,
        language_id: &str,
    ) -> Result<Suggestion, SuggestOutcome> {
        self.suggest_with_cancel(
            uri,
            doc_text,
            version,
            position,
            reflex_context,
            language_id,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn suggest_with_cancel(
        &self,
        uri: &str,
        doc_text: &str,
        version: i32,
        position: Position,
        reflex_context: &str,
        language_id: &str,
        parent_cancel: Option<&CancellationToken>,
    ) -> Result<Suggestion, SuggestOutcome> {
        let line = position.line;
        let character = position.character;
        let position = Position { line, character };
        if parent_cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Err(SuggestOutcome::Superseded);
        }
        // Register as the latest request for this document; whichever
        // request is superseded sees its token cancelled.
        let cancel = {
            let mut per_doc = self.per_document.lock().await;
            let entry = per_doc.entry(uri.to_string()).or_default();
            if let Some(old) = entry.cancel.take() {
                old.cancel();
            }
            let token = match parent_cancel {
                Some(p) => p.child_token(),
                None => CancellationToken::new(),
            };
            entry.cancel = Some(token.clone());
            entry.pending = Some((version, position));
            token
        };
        // Debounce: the last keystroke wins. If a newer request arrived
        // while we slept, our token is cancelled and we stand down without
        // calling the model.
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(SuggestOutcome::Debounced),
            _ = tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS)) => {}
        }
        if cancel.is_cancelled() || parent_cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Err(SuggestOutcome::Debounced);
        }

        let Some(offset) = utf16_position_to_offset(doc_text, line, character) else {
            return Err(SuggestOutcome::OutOfRange);
        };
        let request = build_fim_request(doc_text, offset, reflex_context, language_id);
        let answer = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(SuggestOutcome::Superseded),
            a = self.model.complete(request, &cancel) => a,
        };
        if cancel.is_cancelled() || parent_cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Err(SuggestOutcome::Superseded);
        }
        let answer = match answer {
            Ok(a) if !a.text.is_empty() => a,
            _ => return Err(SuggestOutcome::ModelSilent),
        };
        // The document may have moved while the model answered (a newer
        // request would have cancelled us; a version bump without a new
        // inline-completion request can only be detected by the caller's
        // version check on the answer — this service checks its own
        // registration).
        {
            let per_doc = self.per_document.lock().await;
            // No entry means the document was closed while the model answered.
            let Some(entry) = per_doc.get(uri) else {
                return Err(SuggestOutcome::StaleVersion);
            };
            let is_latest = entry.cancel.as_ref().is_some_and(|t| !t.is_cancelled());
            let same_version = entry.pending.map(|(v, _)| v == version).unwrap_or(false);
            if !is_latest || !same_version {
                return Err(SuggestOutcome::StaleVersion);
            }
        }
        let request_id = crate::navigator::new_ulid_string();
        let text = answer.text;
        let end = end_position(position, &text);
        Ok(Suggestion {
            item: InlineCompletionItem {
                text,
                range: Range {
                    start: position,
                    end,
                },
            },
            request_id,
        })
    }
}

/// Wraps a [`Suggestion`] into the wire answer of
/// `withnav/inlineCompletion`.
pub fn to_result(suggestion: &Suggestion) -> InlineCompletionResult {
    InlineCompletionResult {
        items: vec![suggestion.item.clone()],
        request_id: Some(suggestion.request_id.clone()),
    }
}

/// A refresh runs at most this often (and only when its inputs changed).
const REFLEX_CONTEXT_MIN_INTERVAL: Duration = Duration::from_secs(60);
/// The refreshed text is kept to about 300 tokens.
const REFLEX_CONTEXT_MAX_CHARS: usize = 1200;
/// Lines of document on each side of the cursor in the refresh excerpt.
const REFLEX_EXCERPT_RADIUS: usize = 20;

/// The reflex context the metacognition keeps current: the text served in
/// front of the code and what it was computed from. Until the first
/// refresh succeeds `text` is None and the caller serves the intent summary.
#[derive(Default)]
struct ReflexContextCache {
    text: Option<String>,
    target: Option<crate::navigator::ConversationTarget>,
    /// Hash of (intent summary, conversation digest, active file uri) the
    /// current text was computed from.
    inputs: Option<u64>,
    /// Start of the latest refresh attempt, successful or not.
    last_attempt: Option<Instant>,
    refreshing: bool,
    /// An empty answer was already logged this run: the model does that
    /// often, the previous text stays, and one record says so.
    empty_answer_logged: bool,
    /// The latest inline-completion cursor: the excerpt anchor for
    /// refreshes triggered from `didSave`.
    cursor: Option<(String, u32)>,
}

/// A granted refresh: the inputs hash the new text will be stamped with and
/// the cursor line anchoring the excerpt.
pub(crate) struct RefreshClaim {
    inputs: u64,
    line: u32,
    target: Option<crate::navigator::ConversationTarget>,
}

/// The refreshed reflex context and its background refresh. Never waits on
/// the model: the current text keeps being served while a refresh runs. A
/// failed or empty refresh keeps the previous text and is retried after the
/// minimum interval; a failure is logged each time, an empty answer once per
/// run.
pub(crate) struct ReflexContext {
    model: Option<Arc<dyn ReflexContextModel>>,
    log: Arc<NavLog>,
    metacognition_model: Option<String>,
    cache: Mutex<ReflexContextCache>,
}

impl ReflexContext {
    pub(crate) fn new(
        model: Option<Arc<dyn ReflexContextModel>>,
        log: Arc<NavLog>,
        metacognition_model: Option<String>,
    ) -> Self {
        Self {
            model,
            log,
            metacognition_model,
            cache: Mutex::new(ReflexContextCache::default()),
        }
    }

    /// False when no refresh seam is wired: the intent summary stays the
    /// reflex context.
    pub(crate) fn is_enabled(&self) -> bool {
        self.model.is_some()
    }

    /// The metacognition's refreshed text, once one exists. Test-only: the live path asks for a
    /// conversation target through `text_for_target`.
    #[cfg(test)]
    pub(crate) async fn text(&self) -> Option<String> {
        self.cache.lock().await.text.clone()
    }

    /// The metacognition's refreshed text for a specific conversation target.
    /// Returns None if the current cache was computed for a different conversation or incarnation.
    pub(crate) async fn text_for_target(
        &self,
        target: &Option<crate::navigator::ConversationTarget>,
    ) -> Option<String> {
        let cache = self.cache.lock().await;
        if cache.target.as_ref() == target.as_ref() {
            cache.text.clone()
        } else {
            None
        }
    }

    /// Decides whether a refresh is due: not already running, the latest
    /// attempt older than a minute, and the inputs (intent summary,
    /// conversation digest, active file, conversation target) changed since the current text was
    /// computed. A granted claim marks the refresh as running; settle it with
    /// [`spawn_refresh`](Self::spawn_refresh) or [`release`](Self::release).
    pub(crate) async fn claim(
        &self,
        uri: &str,
        cursor_line: Option<u32>,
        intent: &str,
        conversation: &str,
        target: Option<&crate::navigator::ConversationTarget>,
    ) -> Option<RefreshClaim> {
        let inputs = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (intent, conversation, uri, target).hash(&mut hasher);
            hasher.finish()
        };
        let now = Instant::now();
        let mut cache = self.cache.lock().await;
        if let Some(line) = cursor_line {
            cache.cursor = Some((uri.to_string(), line));
        }
        if cache.refreshing
            || (cache.inputs == Some(inputs) && cache.target.as_ref() == target)
            || cache
                .last_attempt
                .is_some_and(|t| now.duration_since(t) < REFLEX_CONTEXT_MIN_INTERVAL)
        {
            return None;
        }
        cache.refreshing = true;
        cache.last_attempt = Some(now);
        let line = cache
            .cursor
            .as_ref()
            .filter(|(u, _)| u == uri)
            .map_or(0, |(_, l)| *l);
        Some(RefreshClaim {
            inputs,
            line,
            target: target.cloned(),
        })
    }

    /// Gives a claim back without calling the model (the document to excerpt
    /// is gone). The attempt time stays, so the interval still applies.
    pub(crate) async fn release(&self) {
        self.cache.lock().await.refreshing = false;
    }

    /// Runs the refresh in the background and stores the answer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn_refresh(
        self: &Arc<Self>,
        claim: RefreshClaim,
        uri: &str,
        intent: String,
        conversation: String,
        language_id: String,
        text: &str,
        cancel: Option<CancellationToken>,
    ) {
        let Some(model) = self.model.clone() else {
            return;
        };
        let request = ReflexContextRequest {
            intent,
            conversation,
            file: uri.to_string(),
            language_id,
            excerpt: numbered_excerpt(text, claim.line as usize, REFLEX_EXCERPT_RADIUS),
        };
        let this = Arc::clone(self);
        let uri = uri.to_string();
        tokio::spawn(async move {
            let started = Instant::now();
            if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                this.cache.lock().await.refreshing = false;
                return;
            }
            let result = match &cancel {
                Some(token) => {
                    tokio::select! {
                        biased;
                        _ = token.cancelled() => {
                            this.cache.lock().await.refreshing = false;
                            return;
                        }
                        res = model.refresh(&request) => res,
                    }
                }
                None => model.refresh(&request).await,
            };
            if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                this.cache.lock().await.refreshing = false;
                return;
            }
            this.log.append(&LogRecord::Call {
                layer: "metacognition",
                model: this.metacognition_model.as_deref().unwrap_or("unknown"),
                latency_ms: started.elapsed().as_millis(),
                input_tokens: None,
                output_tokens: None,
                cancelled: false,
                purpose: Some("reflex_context"),
            });
            let mut cache = this.cache.lock().await;
            cache.refreshing = false;
            match result {
                Ok(text) if !text.trim().is_empty() => {
                    cache.text = Some(excerpt(text.trim(), REFLEX_CONTEXT_MAX_CHARS));
                    cache.target = claim.target.clone();
                    cache.inputs = Some(claim.inputs);
                }
                // An empty answer keeps the previous text. It is logged once
                // per run, not on every refresh.
                Ok(_) => {
                    if !std::mem::replace(&mut cache.empty_answer_logged, true) {
                        this.log.append(&LogRecord::Error {
                            uri: &uri,
                            message: "reflex context refresh: empty answer (previous text kept; \
                                      not logged again this run)",
                        });
                    }
                }
                Err(e) => this.log.append(&LogRecord::Error {
                    uri: &uri,
                    message: &format!("reflex context refresh: {e}"),
                }),
            }
        });
    }
}

/// The lines within `radius` of `line` (0-based), each prefixed by its
/// 1-based number.
fn numbered_excerpt(text: &str, line: usize, radius: usize) -> String {
    let start = line.saturating_sub(radius);
    text.lines()
        .enumerate()
        .skip(start)
        .take(radius * 2 + 1)
        .map(|(i, l)| format!("{:>4} | {l}", i + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silent;
    impl FimModel for Silent {
        fn complete<'a>(
            &'a self,
            _request: FimRequest,
            _cancel: &'a CancellationToken,
        ) -> futures::future::BoxFuture<
            'a,
            Result<crate::navigator::ports::FimAnswer, crate::navigator::ports::ModelError>,
        > {
            Box::pin(async {
                Err(crate::navigator::ports::ModelError::Unavailable(
                    "silent".into(),
                ))
            })
        }
    }

    #[tokio::test]
    async fn closing_a_document_forgets_its_entry_and_cancels_the_request() {
        let service = ReflexService::new(Arc::new(Silent));
        let pos = Position {
            line: 0,
            character: 0,
        };
        let _ = service
            .suggest("file:///a.rs", "x", 1, pos, "", "rust")
            .await;
        assert_eq!(service.per_document.lock().await.len(), 1);
        let token = service.per_document.lock().await["file:///a.rs"]
            .cancel
            .clone()
            .unwrap();
        service.close_document("file:///a.rs").await;
        assert!(service.per_document.lock().await.is_empty());
        assert!(token.is_cancelled());
    }

    struct RecordingModel {
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl FimModel for RecordingModel {
        fn complete<'a>(
            &'a self,
            _request: FimRequest,
            _cancel: &'a CancellationToken,
        ) -> futures::future::BoxFuture<
            'a,
            Result<crate::navigator::ports::FimAnswer, crate::navigator::ports::ModelError>,
        > {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async {
                Ok(crate::navigator::ports::FimAnswer {
                    text: "completion".into(),
                    usage: Default::default(),
                    latency: Duration::from_millis(10),
                })
            })
        }
    }

    #[tokio::test]
    async fn rapid_keystrokes_debounce_and_cancel_superseded_requests() {
        tokio::time::pause();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let model = Arc::new(RecordingModel {
            calls: Arc::clone(&calls),
        });
        let service = Arc::new(ReflexService::new(model));

        let pos1 = Position {
            line: 0,
            character: 4,
        };
        let pos2 = Position {
            line: 0,
            character: 5,
        };

        let svc1 = Arc::clone(&service);
        let task1 = tokio::spawn(async move {
            svc1.suggest("file:///a.rs", "fn a() {}", 1, pos1, "", "rust")
                .await
        });

        // Advance less than the 150 ms debounce duration.
        tokio::time::advance(Duration::from_millis(50)).await;

        // A second keystroke arrives before the first debounce window expires.
        let svc2 = Arc::clone(&service);
        let task2 = tokio::spawn(async move {
            svc2.suggest("file:///a.rs", "fn ab() {}", 2, pos2, "", "rust")
                .await
        });

        // The first request must be debounced and aborted without invoking the model.
        let res1 = task1.await.unwrap();
        assert_eq!(res1.unwrap_err(), SuggestOutcome::Debounced);

        // Advance through the second request's debounce window.
        tokio::time::advance(Duration::from_millis(150)).await;

        let res2 = task2.await.unwrap();
        assert!(res2.is_ok());

        // Only the second request called the model.
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn utf16_offset_lands_after_a_non_ascii_char() {
        // "héllo": é is one char, two UTF-16 units. Position 3 must be the
        // byte offset of the first 'l' (bytes: h=1, é=2), not the byte count.
        let text = "héllo";
        let off = utf16_position_to_offset(text, 0, 3).unwrap();
        assert_eq!(&text[..off], "hél");
    }

    #[test]
    fn utf16_offset_counts_emoji_as_two_units() {
        // 😀 is one char, two UTF-16 units.
        let text = "a😀b";
        assert_eq!(utf16_position_to_offset(text, 0, 1).unwrap(), 1);
        assert_eq!(utf16_position_to_offset(text, 0, 3).unwrap(), 5);
    }

    #[test]
    fn utf16_offset_multi_line() {
        let text = "ab\n😀x\nz";
        // Line 1 starts at byte 3; the emoji is 4 bytes and two UTF-16
        // units, so position (1,3) is just after 'x' (byte 3+4+1=8).
        assert_eq!(utf16_position_to_offset(text, 1, 3).unwrap(), 8);
        // Line 2 starts at byte 9 (3 + "😀x\n" is 6 bytes).
        assert_eq!(utf16_position_to_offset(text, 2, 0).unwrap(), 9);
        // End of the last line is the end of the text.
        assert_eq!(utf16_position_to_offset(text, 2, 1).unwrap(), text.len());
    }

    #[test]
    fn utf16_offset_counts_crlf_terminators_as_two_bytes() {
        let text = "hello\r\nworld\r\nx";
        assert_eq!(utf16_position_to_offset(text, 1, 0), Some(7));
        assert_eq!(utf16_position_to_offset(text, 1, 3), Some(10));
        assert_eq!(utf16_position_to_offset(text, 2, 1), Some(text.len()));
        // The `\r` is part of the terminator, not a column.
        assert_eq!(utf16_position_to_offset(text, 0, 5), Some(5));
        assert_eq!(utf16_position_to_offset(text, 0, 6), None);
    }

    #[test]
    fn utf16_offset_resolves_the_empty_line_after_a_trailing_newline() {
        assert_eq!(utf16_position_to_offset("hello\n", 1, 0), Some(6));
        assert_eq!(utf16_position_to_offset("hello\r\n", 1, 0), Some(7));
        assert_eq!(utf16_position_to_offset("hello\n", 1, 1), None);
        assert_eq!(utf16_position_to_offset("hello\n", 2, 0), None);
        assert_eq!(utf16_position_to_offset("", 0, 0), Some(0));
    }

    #[test]
    fn utf16_offset_out_of_bounds() {
        assert!(utf16_position_to_offset("abc", 0, 9).is_none());
        assert!(utf16_position_to_offset("abc", 7, 0).is_none());
        // Position on a non-existent line is out of bounds.
        assert!(utf16_position_to_offset("a\nb", 5, 0).is_none());
    }

    #[test]
    fn cap_head_cuts_on_char_boundary() {
        assert_eq!(cap_head("ab\ncd", 100), "ab\ncd");
        // 4 bytes max on "héllo": "hél" is 4 bytes (h + 2-byte é + l) on a
        // char boundary — partial lines are fine, the cursor is mid-line.
        assert_eq!(cap_head("héllo", 4), "hél");
        // A multi-byte char straddling the cut backs off to its boundary.
        assert_eq!(cap_head("héllo", 2), "h");
    }

    #[test]
    fn cap_tail_keeps_the_text_nearest_the_cursor() {
        assert_eq!(cap_tail("ab\ncd", 100), "ab\ncd");
        // A long prefix is capped from the left: the bytes nearest the
        // cursor survive (a leading partial line or newline is harmless).
        let text = "aaaa\nbbbb\ncccc";
        assert_eq!(cap_tail(text, 10), "\nbbbb\ncccc");
        assert_eq!(cap_tail(text, 5), "\ncccc");
        // Char-boundary safety with a multi-byte char at the cut.
        assert_eq!(cap_tail("xéy\nz", 1), "z");
        assert_eq!(cap_tail("xéy\nz", 2), "\nz");
    }

    #[test]
    fn context_block_renders_language_aware_comments() {
        let block = render_context_block("intent: fix parser\nsig: parse(&str)", "rust");
        assert!(block.starts_with("// navigator context"));
        assert!(block.contains("// intent: fix parser"));
        let py = render_context_block("intent", "python");
        assert!(py.starts_with("# "));
        let md = render_context_block("intent", "markdown");
        assert!(md.contains("<!-- intent -->"));
    }

    #[test]
    fn context_block_is_capped() {
        let long = "x".repeat(10_000);
        let block = render_context_block(&long, "rust");
        assert!(block.len() <= MAX_CONTEXT_BYTES);
        // The cap keeps whole comment lines: the block ends with a newline
        // so the code prefix starts on its own line.
        assert!(block.ends_with('\n'));
        assert!(block.lines().all(|l| l.starts_with("//")));
    }

    #[test]
    fn empty_context_block_is_empty() {
        assert_eq!(render_context_block("   \n  ", "rust"), "");
    }

    #[test]
    fn fim_request_prefix_suffix_and_context() {
        let text = "line1\nline2\nline3";
        // Offset 11 is one char before the end of "line2".
        let req = build_fim_request(text, 11, "", "rust");
        assert_eq!(req.prompt, "line1\nline2");
        assert_eq!(req.suffix, "\nline3");
        assert_eq!(req.max_tokens, MAX_SUGGESTION_TOKENS);

        let req_ctx = build_fim_request(text, 11, "do it", "rust");
        assert!(req_ctx.prompt.starts_with("// navigator context"));
        // The whole capped prefix survives below the context block.
        assert!(req_ctx.prompt.ends_with("line1\nline2"));
    }

    #[test]
    fn end_position_advances_lines_and_utf16_units() {
        let start = Position {
            line: 2,
            character: 4,
        };
        // "ab\n😀x": after the newline the character resets; 😀 counts two
        // UTF-16 units, x one: final character = 3.
        let end = end_position(start, "ab\n😀x");
        assert_eq!(
            end,
            Position {
                line: 3,
                character: 3
            }
        );
    }
}
