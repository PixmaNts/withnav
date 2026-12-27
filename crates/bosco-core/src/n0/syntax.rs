//! Bounded parser from N0 text to the subset AST.
//!
//! Hand-written for the subset only: it accepts the grammar of technical specification 05 §1.2 and
//! refuses every other construct with its own code, before any type check or evaluation. Core must
//! not depend on the N1 runtime, and as of 2026-12 no maintained Python parser crate fits: Ruff's
//! parser is an internal component and RustPython's has had no release since 2024. A later parser
//! choice can replace this behind the same AST.
//!
//! The reference is CPython's `ast.parse(text, mode="eval")`: leading whitespace is refused (an
//! `IndentationError` there); trailing whitespace and newlines are accepted.
//!
//! Bounds are checked in order: bytes before lexing, tokens and bracket nesting while lexing, AST
//! depth and node count after parsing. The token bound also bounds the parser's recursion, since
//! every recursive descent consumes at least one token.

use super::diagnostics::{Code, Diagnostic, Span};

/// Size bounds. Defaults copy InstinctFlow's expression ceilings by hand
/// (`crates/instinct-flow/src/catalogue.rs`, `Limits::default`), since core does not depend on that
/// crate; a caller may lower them, never raise them. Its operator count is not mirrored: the token
/// and node bounds already cap it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub bytes: usize,
    pub tokens: usize,
    pub nesting: usize,
    pub depth: usize,
    pub nodes: usize,
}

pub const CEILING: Limits = Limits {
    bytes: 4096,
    tokens: 128,
    nesting: 16,
    depth: 32,
    nodes: 128,
};

impl Default for Limits {
    fn default() -> Self {
        CEILING
    }
}

impl Limits {
    fn clamped(self) -> Self {
        Self {
            bytes: self.bytes.min(CEILING.bytes),
            tokens: self.tokens.min(CEILING.tokens),
            nesting: self.nesting.min(CEILING.nesting),
            depth: self.depth.min(CEILING.depth),
            nodes: self.nodes.min(CEILING.nodes),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: Kind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    None,
    Bool(bool),
    Int(i64),
    Str(String),
    Name(String),
    Attribute(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Logic(Logic, Box<Expr>, Box<Expr>),
    /// `a < b < c` is one comparison with two operators, as in Python.
    Compare(Box<Expr>, Vec<(CmpOp, Expr)>),
    IfElse {
        test: Box<Expr>,
        body: Box<Expr>,
        orelse: Box<Expr>,
    },
    /// `receiver` is set for string methods only.
    Call {
        function: Function,
        receiver: Option<Box<Expr>>,
        args: Vec<Expr>,
    },
    /// A non-empty list of literals; only ever the right operand of `in` or `not in`.
    List(Vec<Expr>),
    /// `any(element for var in iter)`, or `all(...)` when `all` is set.
    Quantifier {
        all: bool,
        element: Box<Expr>,
        var: String,
        iter: Box<Expr>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Logic {
    And,
    Or,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CmpOp {
    Eq,
    NotEq,
    Lt,
    LtE,
    Gt,
    GtE,
    In,
    NotIn,
    Is,
    IsNot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Function {
    Len,
    Abs,
    Round,
    Str,
    Int,
    Lower,
    Upper,
    StartsWith,
    EndsWith,
    DatesDay,
    DatesDaysBetween,
    DatesWeekday,
    DatesHour,
}

impl Expr {
    pub fn children(&self) -> Vec<&Expr> {
        match &self.kind {
            Kind::None | Kind::Bool(_) | Kind::Int(_) | Kind::Str(_) | Kind::Name(_) => vec![],
            Kind::Attribute(e, _) | Kind::Neg(e) | Kind::Not(e) => vec![&**e],
            Kind::Index(a, b) | Kind::Binary(_, a, b) | Kind::Logic(_, a, b) => vec![&**a, &**b],
            Kind::Compare(first, rest) => std::iter::once(&**first)
                .chain(rest.iter().map(|(_, e)| e))
                .collect(),
            Kind::IfElse { test, body, orelse } => vec![&**body, &**test, &**orelse],
            Kind::Call { receiver, args, .. } => {
                receiver.iter().map(|r| &**r).chain(args).collect()
            }
            Kind::Quantifier { element, iter, .. } => vec![&**element, &**iter],
            Kind::List(items) => items.iter().collect(),
        }
    }
}

/// One entry per callable: Python name, function, exact argument count. Optional Python arguments
/// (`round(x, n)`, `int(s, base)`, `startswith(prefix, start)`) are refused: their CPython results
/// are not covered by the evaluator's parity contract.
type Entry = (&'static str, Function, usize);
const BUILTINS: &[Entry] = &[
    ("len", Function::Len, 1),
    ("abs", Function::Abs, 1),
    ("round", Function::Round, 1),
    ("str", Function::Str, 1),
    ("int", Function::Int, 1),
];
const METHODS: &[Entry] = &[
    ("lower", Function::Lower, 0),
    ("upper", Function::Upper, 0),
    ("startswith", Function::StartsWith, 1),
    ("endswith", Function::EndsWith, 1),
];
const DATES: &[Entry] = &[
    ("day", Function::DatesDay, 1),
    ("days_between", Function::DatesDaysBetween, 2),
    ("weekday", Function::DatesWeekday, 1),
    ("hour", Function::DatesHour, 1),
];
const CALLS: &str = "calls are limited to is_set, len, abs, round, str, int, any, all, the string methods \
    lower, upper, startswith, endswith, and dates.day, dates.days_between, dates.weekday, dates.hour";

pub(crate) const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];
const STATEMENTS: &[&str] = &[
    "assert", "async", "await", "break", "class", "continue", "def", "del", "global", "nonlocal",
    "pass", "raise", "return", "try", "while", "with", "yield",
];

/// Longest first, so `**=` is not read as `**` then `=`.
const OPS: &[&str] = &[
    "**=", "//=", ">>=", "<<=", "...", "**", "//", "==", "!=", "<=", ">=", ":=", "->", "<<", ">>",
    "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "@=", "+", "-", "*", "/", "%", "<", ">", "=",
    "(", ")", "[", "]", "{", "}", ",", ":", ".", "&", "|", "^", "~", "@", "!", ";",
];

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Int(i64),
    Str(String),
    Op(&'static str),
    End,
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    span: Span,
}

/// Parse `text` into the subset AST, or return the first refusal.
pub fn parse(text: &str, limits: &Limits) -> Result<Expr, Diagnostic> {
    let limits = limits.clamped();
    if text.len() > limits.bytes {
        let message = format!("expression exceeds {} bytes", limits.bytes);
        return Err(Diagnostic::new(
            Code::LimitBytes,
            message,
            Span::new(0, text.len()),
        ));
    }
    let tokens = lex(text, &limits)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
    };
    let expr = parser.expr()?;
    if parser.peek().tok != Tok::End {
        return Err(parser.unexpected());
    }
    let (nodes, depth) = measure(&expr);
    if depth > limits.depth {
        let message = format!("expression nests deeper than {} levels", limits.depth);
        return Err(Diagnostic::new(Code::LimitDepth, message, expr.span));
    }
    if nodes > limits.nodes {
        let message = format!("expression has more than {} parts", limits.nodes);
        return Err(Diagnostic::new(Code::LimitNodes, message, expr.span));
    }
    Ok(expr)
}

fn measure(expr: &Expr) -> (usize, usize) {
    expr.children()
        .into_iter()
        .fold((1, 1), |(nodes, depth), child| {
            let (n, d) = measure(child);
            (nodes + n, depth.max(d + 1))
        })
}

fn lex(text: &str, limits: &Limits) -> Result<Vec<Token>, Diagnostic> {
    let mut tokens = Vec::new();
    let mut open: Vec<(&str, usize)> = Vec::new();
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let rest = &text[i..];
        let at = i;
        let fail = move |code, message: &str, len: usize| {
            Err(Diagnostic::new(code, message, Span::new(at, at + len)))
        };
        let (tok, len) = match c {
            ' ' | '\t' if i == 0 => {
                return fail(
                    Code::Syntax,
                    "an expression cannot start with whitespace",
                    1,
                );
            }
            ' ' | '\t' => {
                i += 1;
                continue;
            }
            '\n' | '\r'
                if open.is_empty()
                    && rest.trim_end_matches([' ', '\t', '\r', '\n']).is_empty()
                    && rest.ends_with(['\n', '\r']) =>
            {
                break;
            }
            '\n' | '\r' if open.is_empty() => {
                return fail(
                    Code::Statement,
                    "a newline outside brackets ends a statement",
                    1,
                );
            }
            '\n' | '\r' => {
                i += 1;
                continue;
            }
            '#' => return fail(Code::Comment, "comments are not supported", rest.len()),
            '"' | '\'' => {
                let (s, len) = string(rest, i)?;
                (Tok::Str(s), len)
            }
            '0'..='9' => {
                let len = rest
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(rest.len());
                let next = rest[len..].chars().next();
                let message = "only decimal integers are supported: no float, exponent, base \
                    prefix, underscore or leading zero";
                if next.is_some_and(|c| c == '.' || c == '_' || c.is_alphanumeric())
                    || (len > 1 && c == '0')
                {
                    return fail(Code::Number, message, len + next.map_or(0, char::len_utf8));
                }
                match rest[..len].parse() {
                    Ok(n) => (Tok::Int(n), len),
                    Err(_) => return fail(Code::Number, "integer literal exceeds 64 bits", len),
                }
            }
            '.' if rest[1..].starts_with(|c: char| c.is_ascii_digit()) => {
                return fail(Code::Number, "float literals are not supported", 2);
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let len = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let word = &rest[..len];
                let next = rest[len..].chars().next();
                if next.is_some_and(char::is_alphanumeric) {
                    return fail(Code::Name, "names must be ASCII", len);
                }
                if matches!(next, Some('"' | '\''))
                    && len <= 2
                    && word.chars().all(|c| "rRbBuUfFtT".contains(c))
                {
                    return fail(
                        Code::String,
                        "string prefixes (f, r, b, u, t) are not supported",
                        len,
                    );
                }
                if word.starts_with("__") {
                    return fail(
                        Code::Name,
                        "names starting with `__` are not supported",
                        len,
                    );
                }
                (Tok::Name(word.to_owned()), len)
            }
            c if c.is_alphanumeric() => {
                return fail(Code::Name, "names must be ASCII", c.len_utf8());
            }
            c => {
                let Some(&op) = OPS.iter().find(|op| rest.starts_with(**op)) else {
                    let message = format!("unexpected character `{c}`");
                    return fail(Code::Syntax, &message, c.len_utf8());
                };
                match op {
                    "(" | "[" | "{" => {
                        open.push((op, i));
                        if open.len() > limits.nesting {
                            let message = format!("brackets nest deeper than {}", limits.nesting);
                            return fail(Code::LimitNesting, &message, 1);
                        }
                    }
                    ")" | "]" | "}" => {
                        let opening = match op {
                            ")" => "(",
                            "]" => "[",
                            _ => "{",
                        };
                        if open.pop().map(|(o, _)| o) != Some(opening) {
                            return fail(Code::Syntax, "unbalanced bracket", 1);
                        }
                    }
                    _ => {}
                }
                (Tok::Op(op), op.len())
            }
        };
        if tokens.len() == limits.tokens {
            let message = format!("expression has more than {} tokens", limits.tokens);
            return fail(Code::LimitTokens, &message, len);
        }
        tokens.push(Token {
            tok,
            span: Span::new(i, i + len),
        });
        i += len;
    }
    if let Some(&(_, at)) = open.last() {
        let span = Span::new(at, at + 1);
        return Err(Diagnostic::new(Code::Syntax, "unclosed bracket", span));
    }
    tokens.push(Token {
        tok: Tok::End,
        span: Span::new(text.len(), text.len()),
    });
    Ok(tokens)
}

/// A one-line string with the escapes whose meaning is unambiguous; returns the value and the
/// literal's byte length.
fn string(rest: &str, start: usize) -> Result<(String, usize), Diagnostic> {
    let fail = |message: &str, end: usize| {
        Err(Diagnostic::new(
            Code::String,
            message,
            Span::new(start, start + end),
        ))
    };
    let quote = rest.chars().next().unwrap_or('"');
    if rest[1..].starts_with(quote) && rest[2..].starts_with(quote) {
        return fail("triple-quoted strings are not supported", 3);
    }
    let mut value = String::new();
    let mut chars = rest.char_indices().skip(1);
    while let Some((j, c)) = chars.next() {
        match c {
            '\n' | '\r' => return fail("unterminated string", j),
            '\0' => return fail("strings cannot contain a NUL byte", j + 1),
            '\\' => match chars.next() {
                Some((_, e @ ('\\' | '\'' | '"'))) => value.push(e),
                Some((_, 'n')) => value.push('\n'),
                Some((_, 't')) => value.push('\t'),
                Some((_, 'r')) => value.push('\r'),
                Some((k, e)) => {
                    let message = "only the escapes \\\\ \\' \\\" \\n \\r \\t are supported";
                    return fail(message, k + e.len_utf8());
                }
                None => break,
            },
            c if c == quote => return Ok((value, j + 1)),
            c => value.push(c),
        }
    }
    fail("unterminated string", rest.len())
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

type Parsed = Result<Expr, Diagnostic>;

pub(crate) fn node(kind: Kind, span: Span) -> Expr {
    Expr { kind, span }
}

impl Parser<'_> {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn peek2(&self) -> &Tok {
        &self.tokens[(self.pos + 1).min(self.tokens.len() - 1)].tok
    }

    fn bump(&mut self) -> Token {
        let token = self.tokens[self.pos].clone();
        self.pos = (self.pos + 1).min(self.tokens.len() - 1);
        token
    }

    fn at_op(&self, op: &str) -> bool {
        matches!(self.peek().tok, Tok::Op(o) if o == op)
    }

    fn at_kw(&self, kw: &str) -> bool {
        matches!(&self.peek().tok, Tok::Name(n) if n == kw)
    }

    fn eat_op(&mut self, op: &str) -> Option<Span> {
        self.at_op(op).then(|| self.bump().span)
    }

    fn eat_kw(&mut self, kw: &str) -> Option<Span> {
        self.at_kw(kw).then(|| self.bump().span)
    }

    fn expect_op(&mut self, op: &str) -> Result<Span, Diagnostic> {
        self.eat_op(op).ok_or_else(|| self.unexpected())
    }

    /// Classify the token the grammar could not take: most refusals of constructs outside the
    /// subset surface here, at the first token the subset has no rule for.
    fn unexpected(&self) -> Diagnostic {
        let token = self.peek();
        let (code, message) = match &token.tok {
            Tok::End => (Code::Syntax, "unexpected end of expression".to_owned()),
            Tok::Op(",") => (Code::Collection, "tuples are not supported".to_owned()),
            Tok::Op("**") => (
                Code::Power,
                "`**` is not supported: powers can explode".to_owned(),
            ),
            Tok::Op("*") => (
                Code::Starred,
                "unpacking with `*` is not supported".to_owned(),
            ),
            Tok::Op(";") => (
                Code::Statement,
                "N0 is one expression, not statements".to_owned(),
            ),
            Tok::Op("&" | "|" | "^" | "~" | "<<" | ">>" | "@") => (
                Code::Operator,
                "bitwise and matrix operators are not supported; use and, or, not".to_owned(),
            ),
            Tok::Op("!") => (
                Code::Syntax,
                "`!` is not Python; use `not` or `!=`".to_owned(),
            ),
            Tok::Op(o) if o.ends_with('=') && !matches!(*o, "==" | "!=" | "<=" | ">=") => (
                Code::Assignment,
                "assignments are not supported; use `==` to compare".to_owned(),
            ),
            Tok::Name(n)
                if self.pos == 0
                    && ["if", "for", "elif", "else", "except", "finally"].contains(&n.as_str()) =>
            {
                (
                    Code::Statement,
                    format!("`{n}` statements are not supported"),
                )
            }
            Tok::Name(n) if n == "for" => (
                Code::Comprehension,
                "a generator is only allowed as the single argument of any() or all()".to_owned(),
            ),
            Tok::Name(n) if n == "lambda" => (Code::Lambda, "lambdas are not supported".to_owned()),
            Tok::Name(n) if n == "import" || n == "from" => {
                (Code::Import, "imports are not supported".to_owned())
            }
            Tok::Name(n) if STATEMENTS.contains(&n.as_str()) => (
                Code::Statement,
                format!("`{n}` is not supported in an expression"),
            ),
            Tok::Name(n) => (Code::Syntax, format!("unexpected `{n}`")),
            Tok::Op(o) => (Code::Syntax, format!("unexpected `{o}`")),
            Tok::Int(_) => (Code::Syntax, "unexpected number".to_owned()),
            Tok::Str(_) => (Code::Syntax, "unexpected string".to_owned()),
        };
        Diagnostic::new(code, message, token.span)
    }

    fn expr(&mut self) -> Parsed {
        let body = self.or()?;
        if self.eat_kw("if").is_none() {
            return Ok(body);
        }
        let test = self.or()?;
        if self.eat_kw("else").is_none() {
            let message = "a conditional expression needs `else`";
            return Err(Diagnostic::new(Code::Syntax, message, self.peek().span));
        }
        let orelse = self.expr()?;
        let span = body.span.to(orelse.span);
        let (test, body, orelse) = (Box::new(test), Box::new(body), Box::new(orelse));
        Ok(node(Kind::IfElse { test, body, orelse }, span))
    }

    fn or(&mut self) -> Parsed {
        let mut left = self.and()?;
        while self.eat_kw("or").is_some() {
            let right = self.and()?;
            let span = left.span.to(right.span);
            left = node(
                Kind::Logic(Logic::Or, Box::new(left), Box::new(right)),
                span,
            );
        }
        Ok(left)
    }

    fn and(&mut self) -> Parsed {
        let mut left = self.not()?;
        while self.eat_kw("and").is_some() {
            let right = self.not()?;
            let span = left.span.to(right.span);
            left = node(
                Kind::Logic(Logic::And, Box::new(left), Box::new(right)),
                span,
            );
        }
        Ok(left)
    }

    fn not(&mut self) -> Parsed {
        let Some(start) = self.eat_kw("not") else {
            return self.comparison();
        };
        let operand = self.not()?;
        let span = start.to(operand.span);
        Ok(node(Kind::Not(Box::new(operand)), span))
    }

    fn comparison(&mut self) -> Parsed {
        let first = self.arith()?;
        let mut rest = Vec::new();
        loop {
            let op = match &self.peek().tok {
                Tok::Op("==") => CmpOp::Eq,
                Tok::Op("!=") => CmpOp::NotEq,
                Tok::Op("<") => CmpOp::Lt,
                Tok::Op("<=") => CmpOp::LtE,
                Tok::Op(">") => CmpOp::Gt,
                Tok::Op(">=") => CmpOp::GtE,
                Tok::Name(n) if n == "in" => CmpOp::In,
                Tok::Name(n) if n == "is" => CmpOp::Is,
                Tok::Name(n) if n == "not" && matches!(self.peek2(), Tok::Name(m) if m == "in") => {
                    CmpOp::NotIn
                }
                _ => break,
            };
            self.bump();
            let op = match op {
                CmpOp::NotIn => {
                    self.bump();
                    op
                }
                CmpOp::Is if self.eat_kw("not").is_some() => CmpOp::IsNot,
                op => op,
            };
            let operand = if matches!(op, CmpOp::In | CmpOp::NotIn) && self.at_op("[") {
                self.literal_list()?
            } else {
                self.arith()?
            };
            rest.push((op, operand));
        }
        let Some((_, last)) = rest.last() else {
            return Ok(first);
        };
        let span = first.span.to(last.span);
        let identity_or_membership =
            |op: &CmpOp| matches!(op, CmpOp::In | CmpOp::NotIn | CmpOp::Is | CmpOp::IsNot);
        if rest.len() > 1 && rest.iter().any(|(op, _)| identity_or_membership(op)) {
            let message = "chained comparisons cannot use `in` or `is`; combine them with `and`";
            return Err(Diagnostic::new(Code::ChainedComparison, message, span));
        }
        Ok(node(Kind::Compare(Box::new(first), rest), span))
    }

    fn binary(&mut self, ops: &[(&str, BinOp)], next: fn(&mut Self) -> Parsed) -> Parsed {
        let mut left = next(self)?;
        while let Some(&(_, op)) = ops.iter().find(|(o, _)| self.at_op(o)) {
            self.bump();
            let right = next(self)?;
            let span = left.span.to(right.span);
            left = node(Kind::Binary(op, Box::new(left), Box::new(right)), span);
        }
        Ok(left)
    }

    fn arith(&mut self) -> Parsed {
        self.binary(&[("+", BinOp::Add), ("-", BinOp::Sub)], Self::term)
    }

    fn term(&mut self) -> Parsed {
        let ops = [
            ("*", BinOp::Mul),
            ("/", BinOp::Div),
            ("//", BinOp::FloorDiv),
            ("%", BinOp::Mod),
        ];
        self.binary(&ops, Self::unary)
    }

    fn unary(&mut self) -> Parsed {
        let Some(start) = self.eat_op("-") else {
            return self.postfix();
        };
        let operand = self.unary()?;
        let span = start.to(operand.span);
        Ok(node(Kind::Neg(Box::new(operand)), span))
    }

    fn postfix(&mut self) -> Parsed {
        let mut expr = self.atom()?;
        loop {
            if self.eat_op(".").is_some() {
                let token = self.bump();
                let span = expr.span.to(token.span);
                expr = match token.tok {
                    Tok::Name(n) if !KEYWORDS.contains(&n.as_str()) => {
                        node(Kind::Attribute(Box::new(expr), n), span)
                    }
                    Tok::Name(n) => {
                        let message = format!("`{n}` is a keyword; use bracket access: x[\"{n}\"]");
                        return Err(Diagnostic::new(Code::Syntax, message, token.span));
                    }
                    _ => {
                        let message = "expected a field name after `.`";
                        return Err(Diagnostic::new(Code::Syntax, message, token.span));
                    }
                };
            } else if self.eat_op("[").is_some() {
                let slice = |span| Diagnostic::new(Code::Slice, "slices are not supported", span);
                if self.at_op(":") {
                    return Err(slice(self.peek().span));
                }
                let index = self.expr()?;
                if self.at_op(":") {
                    return Err(slice(self.peek().span));
                }
                let span = expr.span.to(self.expect_op("]")?);
                expr = node(Kind::Index(Box::new(expr), Box::new(index)), span);
            } else if self.at_op("(") {
                expr = self.call(expr)?;
            } else {
                return Ok(expr);
            }
        }
    }

    fn call(&mut self, callee: Expr) -> Parsed {
        self.bump();
        let start = callee.span;
        if matches!(&callee.kind, Kind::Name(name) if name == "is_set") {
            let argument = self.expr()?;
            let span = start.to(self.expect_op(")")?);
            let none = node(Kind::None, span);
            return Ok(node(
                Kind::Compare(Box::new(argument), vec![(CmpOp::IsNot, none)]),
                span,
            ));
        }
        let (entry, receiver) = match callee.kind {
            Kind::Name(n) if n == "any" || n == "all" => return self.quantifier(n == "all", start),
            Kind::Name(n) => (BUILTINS.iter().find(|e| e.0 == n), None),
            Kind::Attribute(obj, m) if matches!(&obj.kind, Kind::Name(d) if d == "dates") => {
                (DATES.iter().find(|e| e.0 == m), None)
            }
            Kind::Attribute(obj, m) => (METHODS.iter().find(|e| e.0 == m), Some(obj)),
            _ => (None, None),
        };
        let Some(&(name, function, arity)) = entry else {
            return Err(Diagnostic::new(Code::Call, CALLS, start));
        };
        let mut args = Vec::new();
        while !self.at_op(")") {
            if matches!(self.peek().tok, Tok::Name(_)) && self.peek2() == &Tok::Op("=") {
                let message = "keyword arguments are not supported";
                return Err(Diagnostic::new(
                    Code::KeywordArgument,
                    message,
                    self.peek().span,
                ));
            }
            args.push(self.expr()?);
            if self.eat_op(",").is_none() {
                break;
            }
        }
        let span = start.to(self.expect_op(")")?);
        if args.len() != arity {
            let message = format!("`{name}` takes exactly {arity} argument(s)");
            return Err(Diagnostic::new(Code::Call, message, span));
        }
        Ok(node(
            Kind::Call {
                function,
                receiver,
                args,
            },
            span,
        ))
    }

    /// `any(element for var in iter)`: one generator, one `for`, no `if` clause.
    fn quantifier(&mut self, all: bool, start: Span) -> Parsed {
        let refuse = |span| {
            let message = "any() and all() take one generator, e.g. any(t.paid for t in tasks), \
                with a single name, a single `for` and no `if` clause";
            Diagnostic::new(Code::Comprehension, message, span)
        };
        if self.at_op(")") {
            return Err(Diagnostic::new(
                Code::Call,
                "any() and all() take a generator",
                start,
            ));
        }
        let element = self.expr()?;
        if self.eat_kw("for").is_none() {
            return Err(Diagnostic::new(
                Code::Call,
                "any() and all() take a generator",
                start,
            ));
        }
        let token = self.bump();
        let var = match token.tok {
            Tok::Name(n) if !KEYWORDS.contains(&n.as_str()) => n,
            _ => return Err(refuse(token.span)),
        };
        // The callee of `len(t)` or `dates.day(t)` is resolved while parsing, so a loop variable
        // with that name would make CPython call the element while N0 calls the builtin.
        if BUILTINS.iter().any(|e| e.0 == var)
            || ["any", "all", "dates", "is_set"].contains(&var.as_str())
        {
            let message = format!("`{var}` names a function; choose another loop name");
            return Err(Diagnostic::new(Code::Name, message, token.span));
        }
        if self.eat_kw("in").is_none() {
            return Err(refuse(self.peek().span));
        }
        let iter = self.or()?;
        if self.at_kw("if") || self.at_kw("for") || self.at_op(",") {
            return Err(refuse(self.peek().span));
        }
        let span = start.to(self.expect_op(")")?);
        let (element, iter) = (Box::new(element), Box::new(iter));
        Ok(node(
            Kind::Quantifier {
                all,
                element,
                var,
                iter,
            },
            span,
        ))
    }

    fn atom(&mut self) -> Parsed {
        let token = self.peek().clone();
        let kind = match token.tok {
            Tok::Int(n) => Kind::Int(n),
            Tok::Str(s) => Kind::Str(s),
            Tok::Name(n) if n == "None" => Kind::None,
            Tok::Name(n) if n == "True" || n == "False" => Kind::Bool(n == "True"),
            Tok::Name(n) if !KEYWORDS.contains(&n.as_str()) => Kind::Name(n),
            Tok::Op("(") => {
                self.bump();
                if self.at_op(")") {
                    let span = token.span.to(self.peek().span);
                    return Err(Diagnostic::new(
                        Code::Collection,
                        "tuples are not supported",
                        span,
                    ));
                }
                let inner = self.expr()?;
                let span = token.span.to(self.expect_op(")")?);
                return Ok(node(inner.kind, span));
            }
            Tok::Op("[" | "{") => return Err(self.display()),
            Tok::Op("*" | "**") => {
                let message = "unpacking with `*` or `**` is not supported";
                return Err(Diagnostic::new(Code::Starred, message, token.span));
            }
            _ => return Err(self.unexpected()),
        };
        self.bump();
        Ok(node(kind, token.span))
    }

    /// `[literal, ...]` right after `in` or `not in`: the only list display N0 accepts. The 30
    /// model-written trial conditions of 2026-12-08 wrote membership in a fixed set this way
    /// (`fields.currency in ["EUR", "CHF", "USD"]`). Elements are literals, so the list is a
    /// constant and membership compares each element with `==` as CPython does; element types are
    /// the checker's concern. Parentheses around an element (`[(1)]`) do not change CPython's tree
    /// and are accepted. The list must be the whole operand: `[1] + y` or `[1][0]` would make
    /// CPython compute a different operand.
    fn literal_list(&mut self) -> Parsed {
        let start = self.bump().span;
        let mut items = Vec::new();
        while !self.at_op("]") {
            let item = self.expr()?;
            if self.at_kw("for") {
                let message = "comprehensions are not supported";
                return Err(Diagnostic::new(
                    Code::Comprehension,
                    message,
                    self.peek().span,
                ));
            }
            let literal = match &item.kind {
                Kind::None | Kind::Bool(_) | Kind::Int(_) | Kind::Str(_) => true,
                Kind::Neg(inner) => matches!(inner.kind, Kind::Int(_)),
                _ => false,
            };
            if !literal {
                let message = "list elements after `in` must be literals: strings, integers, \
                    True, False or None";
                return Err(Diagnostic::new(Code::Collection, message, item.span));
            }
            items.push(item);
            if self.eat_op(",").is_none() {
                break;
            }
        }
        let span = start.to(self.expect_op("]")?);
        if items.is_empty() {
            let message = "membership in an empty list is constant; remove the test";
            return Err(Diagnostic::new(Code::Collection, message, span));
        }
        let next = self.peek();
        if matches!(
            next.tok,
            Tok::Op("." | "[" | "(" | "+" | "-" | "*" | "/" | "//" | "%")
        ) {
            let message = "a list after `in` must be the whole right operand";
            return Err(Diagnostic::new(Code::Collection, message, next.span));
        }
        Ok(node(Kind::List(items), span))
    }

    /// `[` or `{` opens a list, dict or set display; a `for` directly inside makes it a
    /// comprehension. The lexer has already checked that the brackets balance.
    fn display(&self) -> Diagnostic {
        let mut depth = 0usize;
        let mut end = self.peek().span;
        for token in &self.tokens[self.pos..] {
            end = token.span;
            match &token.tok {
                Tok::Op("(" | "[" | "{") => depth += 1,
                Tok::Op(")" | "]" | "}") => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Name(n) if n == "for" && depth == 1 => {
                    let span = self.peek().span.to(token.span);
                    let message = "comprehensions are not supported";
                    return Diagnostic::new(Code::Comprehension, message, span);
                }
                _ => {}
            }
        }
        let message = "list, dict and set displays are not supported, except a list of literals \
            right after `in`";
        Diagnostic::new(Code::Collection, message, self.peek().span.to(end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::n0::diagnostics::{Code, Diagnostic, Span};
    use crate::n0::syntax::node;

    fn ok(text: &str) -> Expr {
        parse(text, &Limits::default()).unwrap_or_else(|d| panic!("{text}: {d}"))
    }

    fn refused(text: &str, limits: &Limits) -> Diagnostic {
        parse(text, limits).expect_err(text)
    }

    #[test]
    fn n0_subset_accepts_allowed_constructs() {
        for text in [
            "fields.amount_cents is not None and fields.amount_cents > 10000",
            "mail[\"from\"].endswith(\"@example.com\")",
            "match.tasks[0].title == 'Pay'",
            "any(t.paid for t in tasks) or all(not t.late for t in tasks)",
            "a if fields.urgent else b",
            "-7 // 2 == -4 and 7 / 2 > 3 and 9 % 4 * 2 - 1 + 3 >= 0",
            "len(\"Société\") == 7 and round(x) != abs(-3)",
            "str(n) == \"5\" and int(s) <= 3",
            "subject.lower().startswith('inv') and subject.upper() != 'X'",
            "dates.days_between(now, fields.due) <= 3 and dates.weekday(now) < 5",
            "dates.day(now) == dates.day(fields.due) and dates.hour(now) > 8",
            "'urgent' in mail.subject and 'spam' not in tags and x is None",
            "0 < x < 10 == y",
            "(a and\n b) or True or False or None is None",
            "'it\\'s\\n' == \"tab\\t\"",
            "a\n",
            "a \r\n\n",
            "fields.currency is not None and fields.currency in [\"EUR\", \"CHF\", \"USD\"]",
            "x not in [1, -2, True, None,] and 'a' in ['a']",
            "x in ['a'] if c else d",
            "x in [(1), -(2), (None)]",
        ] {
            ok(text);
        }
    }

    #[test]
    fn n0_syntax_follows_python_precedence() {
        let name = |n: &str, start| node(Kind::Name(n.into()), Span::new(start, start + 1));
        let expected = node(
            Kind::Logic(
                Logic::Or,
                Box::new(name("a", 0)),
                Box::new(node(
                    Kind::Logic(Logic::And, Box::new(name("b", 5)), Box::new(name("c", 11))),
                    Span::new(5, 12),
                )),
            ),
            Span::new(0, 12),
        );
        assert_eq!(ok("a or b and c"), expected);
        let floor = ok("-7 // 2");
        assert!(matches!(
            &floor.kind,
            Kind::Binary(BinOp::FloorDiv, left, _) if matches!(left.kind, Kind::Neg(_))
        ));
        let negated = ok("not a in b");
        assert!(
            matches!(&negated.kind, Kind::Not(inner) if matches!(inner.kind, Kind::Compare(..)))
        );
        let list = ok("x in ['a', 1]");
        assert!(matches!(
            &list.kind,
            Kind::Compare(_, rest) if matches!(&rest[..], [(CmpOp::In, item)]
                if matches!(&item.kind, Kind::List(items) if items.len() == 2))
        ));
        let method = ok("s.lower()");
        assert!(matches!(
            method.kind,
            Kind::Call {
                function: Function::Lower,
                receiver: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn n0_refusals_each_construct() {
        for (text, code) in [
            ("x = 1", Code::Assignment),
            ("(y := 1)", Code::Assignment),
            ("x += 1", Code::Assignment),
            ("import os", Code::Import),
            ("from os import path", Code::Import),
            ("return x", Code::Statement),
            ("yield x", Code::Statement),
            ("a; b", Code::Statement),
            ("a\nb", Code::Statement),
            ("lambda x: x", Code::Lambda),
            ("[t for t in tasks]", Code::Comprehension),
            ("{t for t in tasks}", Code::Comprehension),
            ("(t for t in tasks)", Code::Comprehension),
            ("len(t for t in tasks)", Code::Comprehension),
            ("any(t.paid for t in tasks if t.due)", Code::Comprehension),
            ("any(t for t in a for u in b)", Code::Comprehension),
            ("any(t for t, u in pairs)", Code::Comprehension),
            ("[1, 2]", Code::Collection),
            ("x == [1]", Code::Collection),
            ("[1] == x", Code::Collection),
            ("x in []", Code::Collection),
            ("x in [y]", Code::Collection),
            ("x in [[1]]", Code::Collection),
            ("x in [--1]", Code::Collection),
            ("x in [1] + y", Code::Collection),
            ("x in [1][0]", Code::Collection),
            ("x in ['a'].count", Code::Collection),
            ("x in ('a', 'b')", Code::Collection),
            ("x in {'a'}", Code::Collection),
            ("any(t for t in [1, 2])", Code::Collection),
            ("x in [t for t in xs]", Code::Comprehension),
            ("x in [1] in y", Code::ChainedComparison),
            ("x in [1] ** 2", Code::Power),
            ("x in ['a' 'b']", Code::Syntax),
            ("x in [-x]", Code::Collection),
            ("x not in []", Code::Collection),
            ("x in [1] if c else [2]", Code::Collection),
            ("a\n ", Code::Statement),
            ("a\r ", Code::Statement),
            ("(a)\n\t", Code::Statement),
            ("{'a': 1}", Code::Collection),
            ("(a, b)", Code::Collection),
            ("a, b", Code::Collection),
            ("()", Code::Collection),
            ("tasks[a, b]", Code::Collection),
            ("tasks[1:2]", Code::Slice),
            ("tasks[:2]", Code::Slice),
            ("len(*tasks)", Code::Starred),
            ("len(**k)", Code::Starred),
            ("len(obj=tasks)", Code::KeywordArgument),
            ("print(x)", Code::Call),
            ("open('f')", Code::Call),
            ("s.split(',')", Code::Call),
            ("dates.now()", Code::Call),
            ("(f)(x)", Code::Call),
            ("round(x, 2)", Code::Call),
            ("any(tasks)", Code::Call),
            ("2 ** 10", Code::Power),
            ("a & b", Code::Operator),
            ("a && b", Code::Operator),
            ("~a", Code::Operator),
            ("a << 2", Code::Operator),
            ("a < b in c", Code::ChainedComparison),
            ("a is None is None", Code::ChainedComparison),
            ("1.5", Code::Number),
            (".5", Code::Number),
            ("1e3", Code::Number),
            ("0x1f", Code::Number),
            ("1_000", Code::Number),
            ("012", Code::Number),
            ("99999999999999999999", Code::Number),
            ("f'x'", Code::String),
            ("b'x'", Code::String),
            ("'''x'''", Code::String),
            (r"'\d'", Code::String),
            ("'abc", Code::String),
            ("'a\nb'", Code::String),
            ("a # note", Code::Comment),
            ("café", Code::Name),
            ("x.__class__", Code::Name),
            ("__import__('os')", Code::Name),
            ("mail.from", Code::Syntax),
            ("a if b", Code::Syntax),
            ("", Code::Syntax),
            ("(a", Code::Syntax),
            ("a)", Code::Syntax),
            ("a b", Code::Syntax),
            ("'a' 'b'", Code::Syntax),
            ("a ! b", Code::Syntax),
            ("a + not b", Code::Syntax),
            ("x\\\n+ 1", Code::Syntax),
            (" a", Code::Syntax),
            ("\ta", Code::Syntax),
            ("'a\0b'", Code::String),
            ("t'x'", Code::String),
            ("for x in xs: y", Code::Statement),
            ("if x: y", Code::Statement),
            ("any()", Code::Call),
            ("any(t for t in xs,)", Code::Comprehension),
            ("any(len(t) for len in xs)", Code::Name),
            ("any(dates.day(d) for dates in xs)", Code::Name),
            ("all(str(x) == \"a\" for str in xs)", Code::Name),
        ] {
            let diagnostic = refused(text, &Limits::default());
            assert_eq!(diagnostic.code, code, "{text:?}: {diagnostic}");
            let span = diagnostic.span;
            assert!(
                text.get(span.start..span.end).is_some(),
                "{text:?}: {diagnostic}"
            );
        }
    }

    #[test]
    fn n0_syntax_limits_exact_and_over() {
        let base = Limits::default();
        let cases = [
            (Limits { bytes: 3, ..base }, "abc", "abcd", Code::LimitBytes),
            (
                Limits { tokens: 3, ..base },
                "a+b",
                "a+b+c",
                Code::LimitTokens,
            ),
            (
                Limits { nesting: 2, ..base },
                "((a))",
                "(((a)))",
                Code::LimitNesting,
            ),
            (
                Limits { depth: 3, ..base },
                "-(-a)",
                "---a",
                Code::LimitDepth,
            ),
            (
                Limits { nodes: 3, ..base },
                "a+b",
                "a+b+c",
                Code::LimitNodes,
            ),
        ];
        for (limits, exact, over, code) in cases {
            parse(exact, &limits).unwrap_or_else(|d| panic!("{exact}: {d}"));
            assert_eq!(refused(over, &limits).code, code, "{over}");
        }
        let raised = Limits {
            bytes: usize::MAX,
            tokens: usize::MAX,
            nesting: usize::MAX,
            depth: usize::MAX,
            nodes: usize::MAX,
        };
        let exact = format!("x{}", " ".repeat(CEILING.bytes - 1));
        parse(&exact, &raised).unwrap();
        let over = format!("{exact} ");
        assert_eq!(refused(&over, &raised).code, Code::LimitBytes);
        let deep = format!("{}a{}", "(".repeat(17), ")".repeat(17));
        assert_eq!(refused(&deep, &raised).code, Code::LimitNesting);
        let long = vec!["a"; 65].join("+");
        assert_eq!(refused(&long, &raised).code, Code::LimitTokens);
    }

    #[test]
    fn n0_diagnostic_carries_location() {
        let mut diagnostic = refused("a == 1 or x = 1", &Limits::default());
        diagnostic.path = "steps[2].when".into();
        diagnostic.step_id = Some("check".into());
        assert_eq!(diagnostic.code.as_str(), "n0.assignment");
        assert_eq!(diagnostic.span, Span::new(12, 13));
        assert_eq!(diagnostic.step_id.as_deref(), Some("check"));
        assert!(
            diagnostic
                .to_string()
                .starts_with("n0.assignment at steps[2].when[12..13]: ")
        );
    }
}
