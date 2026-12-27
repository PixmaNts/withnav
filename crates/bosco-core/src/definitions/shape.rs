//! The diagnostic a definition check reports: a stable code, the JSON Pointer of the culprit, the
//! step it belongs to when it belongs to one, and a message the author can act on.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    /// JSON Pointer into the document, as the author wrote it.
    pub path: String,
    pub step_id: Option<String>,
    pub message: String,
}
