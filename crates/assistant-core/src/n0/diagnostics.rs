//! Diagnostics shared by the N0 stages.
//!
//! A diagnostic carries a stable code, the definition path of the expression, its step id and the
//! byte span inside the expression text, so the author (a model or the owner) can fix the exact
//! construct. Code strings are an author-facing contract: prompts and fixtures quote them, so a
//! rename is a breaking change.
//!
//! Validation refusals and run-time errors share this type. A run-time error (division by zero, an
//! index out of range, an evaluation over its budget) fails the step, which takes its failure
//! branch (technical specification 05 §1.4).

use std::fmt;

/// Byte range inside the expression text; always on UTF-8 character boundaries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// From the start of `self` to the end of `other`.
    pub fn to(self, other: Span) -> Span {
        Span::new(self.start, other.end)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Code {
    Syntax,
    LimitBytes,
    LimitTokens,
    LimitNesting,
    LimitDepth,
    LimitNodes,
    Statement,
    Assignment,
    Import,
    Lambda,
    Comprehension,
    Collection,
    Starred,
    KeywordArgument,
    Slice,
    Call,
    Power,
    Operator,
    ChainedComparison,
    Number,
    String,
    Comment,
    Name,
    Schema,
    ReservedName,
    UnknownName,
    UnknownField,
    Type,
    Unguarded,
    Input,
    ZeroDivision,
    Index,
    ValueError,
    Overflow,
    Unsupported,
    LimitSteps,
    LimitSize,
    Unchecked,
}

impl Code {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Syntax => "n0.syntax",
            Self::LimitBytes => "n0.limit.bytes",
            Self::LimitTokens => "n0.limit.tokens",
            Self::LimitNesting => "n0.limit.nesting",
            Self::LimitDepth => "n0.limit.depth",
            Self::LimitNodes => "n0.limit.nodes",
            Self::Statement => "n0.statement",
            Self::Assignment => "n0.assignment",
            Self::Import => "n0.import",
            Self::Lambda => "n0.lambda",
            Self::Comprehension => "n0.comprehension",
            Self::Collection => "n0.collection",
            Self::Starred => "n0.starred",
            Self::KeywordArgument => "n0.keyword_argument",
            Self::Slice => "n0.slice",
            Self::Call => "n0.call",
            Self::Power => "n0.power",
            Self::Operator => "n0.operator",
            Self::ChainedComparison => "n0.chained_comparison",
            Self::Number => "n0.number",
            Self::String => "n0.string",
            Self::Comment => "n0.comment",
            Self::Name => "n0.name",
            Self::Schema => "n0.schema",
            Self::ReservedName => "n0.reserved_name",
            Self::UnknownName => "n0.unknown_name",
            Self::UnknownField => "n0.unknown_field",
            Self::Type => "n0.type",
            Self::Unguarded => "n0.unguarded_optional",
            Self::Input => "n0.input",
            Self::ZeroDivision => "n0.zero_division",
            Self::Index => "n0.index",
            Self::ValueError => "n0.value",
            Self::Overflow => "n0.overflow",
            Self::Unsupported => "n0.unsupported",
            Self::LimitSteps => "n0.limit.steps",
            Self::LimitSize => "n0.limit.size",
            Self::Unchecked => "n0.unchecked",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub code: Code,
    pub message: String,
    pub span: Span,
    /// Location of the expression in the definition, e.g. `steps[2].when`; empty until set.
    pub path: String,
    pub step_id: Option<String>,
}

impl Diagnostic {
    pub fn new(code: Code, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            path: String::new(),
            step_id: None,
        }
    }

    /// Attach the definition location; the stages only know the expression text.
    pub fn at(mut self, path: impl Into<String>, step_id: Option<&str>) -> Self {
        self.path = path.into();
        self.step_id = step_id.map(str::to_owned);
        self
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at {}[{}..{}]: {}",
            self.code.as_str(),
            self.path,
            self.span.start,
            self.span.end,
            self.message
        )
    }
}
