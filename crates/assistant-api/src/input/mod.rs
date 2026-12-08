//! Input admission values. Serialization and strict parsing are not wired yet.

/// The sender's fields, before the server assigns source, trust or receipt metadata.
/// `evidence = None` is omitted; `Some(None)` is explicitly null.
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope<P> {
    pub kind: String,
    pub id: String,
    pub occurred: String,
    pub payload: P,
    pub evidence: Option<Option<String>>,
}

/// Outcomes must only be acknowledged after the admission transaction commits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Admission<E> {
    Admitted { admission_id: String },
    Duplicate { admission_id: String },
    Conflict,
    Invalid { errors: Vec<E> },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_and_null_evidence_are_distinct() {
        let mut envelope = Envelope {
            kind: "parcel.delivered@1".into(),
            id: "id".into(),
            occurred: "2026-12-03T14:02:00+01:00".into(),
            payload: (),
            evidence: None,
        };
        let omitted = envelope.clone();
        envelope.evidence = Some(None);
        assert_ne!(omitted, envelope);
    }
}
