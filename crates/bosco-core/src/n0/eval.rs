//! Bounded evaluation of a checked N0 expression.
//!
//! The evaluator reads only the values it is given: the visible results and `now`. It has no
//! file, network, clock or environment access, and every name it does not hold fails the step.
//!
//! Evaluation is bounded twice. The parser bounds the expression (bytes, tokens, nodes, depth),
//! and the evaluator counts steps: one per node evaluated, plus the size of every value copied out
//! of the inputs. `any`/`all` over input lists is where unbounded work could come from: nested
//! generators over lists of a few thousand items multiply. A string an operation produces is also
//! bounded, since `upper()` can grow text (`"ŉ".upper()` is 3 bytes for 2).
//!
//! Arithmetic follows CPython: `/` always gives a float, `//` and `%` round towards negative
//! infinity and take the divisor's sign, `round` rounds half to even, and division by zero fails.
//! CPython integers are unbounded; N0 holds 64 bits and fails the step on overflow instead of
//! computing a different value.

use super::dates;
use super::diagnostics::{Code, Diagnostic, Span};
use super::syntax::{BinOp, CmpOp, Expr, Function, Kind, Logic};
use super::value::Value;
use crate::time::zone::Zone;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use time::OffsetDateTime;

/// Evaluation bounds. A caller may lower them, never raise them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub steps: usize,
    pub string_bytes: usize,
}

pub const CEILING: Limits = Limits {
    steps: 100_000,
    string_bytes: 1 << 20,
};

impl Default for Limits {
    fn default() -> Self {
        CEILING
    }
}

/// The values an expression may read: the visible results and `now`, the trigger time, plus the
/// owner's time zone, which the `dates` functions read.
#[derive(Clone, Debug)]
pub struct Env {
    values: BTreeMap<String, Value>,
    zone: &'static dyn Zone,
}

impl Env {
    pub fn new(
        results: BTreeMap<String, Value>,
        now: OffsetDateTime,
        zone: &'static dyn Zone,
    ) -> Self {
        let mut values = results;
        values.insert("now".into(), Value::DateTime(now));
        Self { values, zone }
    }
}

/// Evaluate a checked expression. A failure is a run-time error of the step.
pub fn evaluate(expr: &Expr, env: &Env, limits: &Limits) -> Result<Value, Diagnostic> {
    let limits = Limits {
        steps: limits.steps.min(CEILING.steps),
        string_bytes: limits.string_bytes.min(CEILING.string_bytes),
    };
    let mut evaluator = Evaluator {
        env,
        bindings: Vec::new(),
        steps: limits.steps,
        string_bytes: limits.string_bytes,
    };
    evaluator.eval(expr)
}

fn error(code: Code, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}

/// A value of a kind the checker excludes here: reaching it means the expression was not checked
/// against these inputs' types.
fn unchecked(span: Span, what: &str) -> Diagnostic {
    let message = format!("{what}: the expression was not checked against these values");
    error(Code::Unchecked, message, span)
}

/// Cost of copying or scanning a value: one per node, plus one per 64 bytes of text, so string
/// operations on large inputs (`upper()`, `==`, `in`) are paid for by size, not counted as one
/// step whatever the size.
fn weight(value: &Value) -> usize {
    match value {
        Value::List(items) => 1 + items.iter().map(weight).sum::<usize>(),
        Value::Object(fields) => 1 + fields.values().map(weight).sum::<usize>(),
        Value::Str(s) => 1 + s.len() / 64,
        _ => 1,
    }
}

struct Evaluator<'a> {
    env: &'a Env,
    /// `any`/`all` loop variables, innermost last.
    bindings: Vec<(String, Value)>,
    steps: usize,
    string_bytes: usize,
}

impl Evaluator<'_> {
    fn charge(&mut self, cost: usize, span: Span) -> Result<(), Diagnostic> {
        self.steps = self.steps.checked_sub(cost).ok_or_else(|| {
            let message = "evaluation exceeds its step budget";
            error(Code::LimitSteps, message, span)
        })?;
        Ok(())
    }

    /// Bound and pay for a string an operation produced.
    fn string(&mut self, text: String, span: Span) -> Result<Value, Diagnostic> {
        if text.len() > self.string_bytes {
            let message = format!("a computed string exceeds {} bytes", self.string_bytes);
            return Err(error(Code::LimitSize, message, span));
        }
        let value = Value::Str(text);
        self.charge(weight(&value), span)?;
        Ok(value)
    }

    /// The value an access path (`fields.a["b"][0]`) designates, without copying the containers
    /// on the way. `None` when `expr` is not such a path.
    fn place(&self, expr: &Expr) -> Option<Result<Option<&Value>, Diagnostic>> {
        let span = expr.span;
        Some(match &expr.kind {
            Kind::Name(name) => {
                let bound = self
                    .bindings
                    .iter()
                    .rev()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v);
                match bound.or_else(|| self.env.values.get(name)) {
                    Some(value) => Ok(Some(value)),
                    None => {
                        let message = format!("no value is bound to `{name}`");
                        Err(error(Code::Input, message, span))
                    }
                }
            }
            Kind::Attribute(base, field) => match self.place(base)? {
                Ok(Some(Value::Object(fields))) => Ok(fields.get(field)),
                Ok(Some(Value::None) | None) => Err(none_read(base.span)),
                Ok(Some(_)) => Err(unchecked(span, "a field of a non-object")),
                Err(e) => Err(e),
            },
            Kind::Index(base, index) => {
                let key = match &index.kind {
                    Kind::Str(key) => Ok(key.as_str()),
                    Kind::Int(i) => Err(*i),
                    Kind::Neg(inner) => match inner.kind {
                        Kind::Int(i) => Err(i.checked_neg()?),
                        _ => return None,
                    },
                    _ => return None,
                };
                match (self.place(base)?, key) {
                    (Ok(Some(Value::Object(fields))), Ok(key)) => Ok(fields.get(key)),
                    (Ok(Some(Value::List(items))), Err(i)) => {
                        list_index(items, i, index.span).map(Some)
                    }
                    (Ok(Some(Value::None) | None), _) => Err(none_read(base.span)),
                    (Ok(Some(_)), _) => Err(unchecked(span, "an index of this value")),
                    (Err(e), _) => Err(e),
                }
            }
            _ => return None,
        })
    }

    fn eval(&mut self, expr: &Expr) -> Result<Value, Diagnostic> {
        let span = expr.span;
        self.charge(1, span)?;
        if let Some(place) = self.place(expr) {
            // Charged before the copy, so an over-budget read never copies.
            let cost = place.as_ref().map_or(0, |v| v.map_or(1, weight));
            let value = place?.cloned();
            self.charge(cost, span)?;
            return Ok(value.unwrap_or(Value::None));
        }
        Ok(match &expr.kind {
            Kind::None => Value::None,
            Kind::Bool(b) => Value::Bool(*b),
            Kind::Int(n) => Value::Int(*n),
            Kind::Str(s) => Value::Str(s.clone()),
            // A name is always a place; this arm only answers the match.
            Kind::Name(name) => {
                let message = format!("no value is bound to `{name}`");
                return Err(error(Code::Input, message, span));
            }
            // Access through a computed value: `(a if c else b).x`, `tasks[i].x`.
            Kind::Attribute(base, field) => match self.eval(base)? {
                Value::Object(mut fields) => fields.remove(field).unwrap_or(Value::None),
                Value::None => return Err(none_read(base.span)),
                _ => return Err(unchecked(span, "a field of a non-object")),
            },
            Kind::Index(base, index) => {
                let (base, index) = (self.eval(base)?, self.eval(index)?);
                match (base, index) {
                    (Value::List(items), Value::Int(i)) => list_index(&items, i, span)?.clone(),
                    (Value::Object(mut fields), Value::Str(key)) => {
                        fields.remove(&key).unwrap_or(Value::None)
                    }
                    (Value::None, _) => return Err(none_read(base_span(expr))),
                    _ => return Err(unchecked(span, "this index")),
                }
            }
            Kind::Neg(operand) => match self.eval(operand)? {
                Value::Int(n) => Value::Int(n.checked_neg().ok_or_else(|| overflow(span))?),
                Value::Float(f) => Value::Float(-f),
                _ => return Err(unchecked(span, "`-` of a non-number")),
            },
            Kind::Not(operand) => Value::Bool(!self.boolean(operand)?),
            Kind::Binary(op, a, b) => match (self.eval(a)?, self.eval(b)?) {
                (Value::Str(a), Value::Str(b)) if *op == BinOp::Add => self.string(a + &b, span)?,
                (a, b) => arithmetic(*op, a, b, span)?,
            },
            Kind::Logic(op, a, b) => {
                let left = self.boolean(a)?;
                let short = match op {
                    Logic::And => !left,
                    Logic::Or => left,
                };
                Value::Bool(if short { left } else { self.boolean(b)? })
            }
            Kind::Compare(first, rest) => {
                let mut left = self.eval(first)?;
                for (op, right) in rest {
                    let right = self.eval(right)?;
                    if !compare(&left, *op, &right, span)? {
                        return Ok(Value::Bool(false));
                    }
                    left = right;
                }
                Value::Bool(true)
            }
            Kind::IfElse { test, body, orelse } => {
                if self.boolean(test)? {
                    self.eval(body)?
                } else {
                    self.eval(orelse)?
                }
            }
            Kind::Call {
                function,
                receiver,
                args,
            } => {
                let receiver = receiver.as_deref().map(|r| self.eval(r)).transpose()?;
                let args = args
                    .iter()
                    .map(|a| self.eval(a))
                    .collect::<Result<Vec<_>, _>>()?;
                self.call(*function, receiver, args, span)?
            }
            Kind::Quantifier {
                all,
                element,
                var,
                iter,
            } => self.quantifier(*all, element, var, iter)?,
            Kind::List(items) => Value::List(
                items
                    .iter()
                    .map(|i| self.eval(i))
                    .collect::<Result<_, _>>()?,
            ),
        })
    }

    fn boolean(&mut self, expr: &Expr) -> Result<bool, Diagnostic> {
        match self.eval(expr)? {
            Value::Bool(b) => Ok(b),
            Value::None => Err(none_read(expr.span)),
            _ => Err(unchecked(expr.span, "a non-boolean test")),
        }
    }

    /// `any`/`all` stop at the first deciding element, as CPython's do. A list held in the inputs
    /// is read one element at a time, so iterating does not copy it whole.
    fn quantifier(
        &mut self,
        all: bool,
        element: &Expr,
        var: &str,
        iter: &Expr,
    ) -> Result<Value, Diagnostic> {
        let owned;
        let length = match self.place(iter) {
            Some(place) => match place? {
                Some(Value::List(items)) => {
                    owned = None;
                    items.len()
                }
                Some(Value::None) | None => return Err(none_read(iter.span)),
                Some(_) => return Err(unchecked(iter.span, "iterating a non-list")),
            },
            None => match self.eval(iter)? {
                Value::List(items) => {
                    let length = items.len();
                    owned = Some(items);
                    length
                }
                Value::None => return Err(none_read(iter.span)),
                _ => return Err(unchecked(iter.span, "iterating a non-list")),
            },
        };
        for i in 0..length {
            let item = match &owned {
                Some(items) => items[i].clone(),
                // Same bindings as when the length was taken, so the same list.
                None => match self.place(iter) {
                    Some(Ok(Some(Value::List(items)))) if i < items.len() => items[i].clone(),
                    _ => return Err(unchecked(iter.span, "a list that changed while iterated")),
                },
            };
            self.charge(weight(&item), iter.span)?;
            self.bindings.push((var.to_owned(), item));
            let result = self.boolean(element);
            self.bindings.pop();
            if result? != all {
                return Ok(Value::Bool(!all));
            }
        }
        Ok(Value::Bool(all))
    }

    fn call(
        &mut self,
        function: Function,
        receiver: Option<Value>,
        args: Vec<Value>,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if matches!(
            function,
            Function::DatesDay
                | Function::DatesDaysBetween
                | Function::DatesWeekday
                | Function::DatesHour
        ) {
            return dates::call(function, &args, self.env.zone, span);
        }
        let mut args = receiver.into_iter().chain(args);
        let subject = args.next().unwrap_or(Value::None);
        let second = args.next();
        Ok(match (function, subject) {
            (_, Value::None) => return Err(none_read(span)),
            (Function::Len, Value::Str(s)) => Value::Int(s.chars().count() as i64),
            (Function::Len, Value::List(items)) => Value::Int(items.len() as i64),
            (Function::Abs, Value::Int(n)) => {
                Value::Int(n.checked_abs().ok_or_else(|| overflow(span))?)
            }
            (Function::Abs, Value::Float(f)) => Value::Float(f.abs()),
            (Function::Round, Value::Int(n)) => Value::Int(n),
            (Function::Round, Value::Float(f)) => {
                Value::Int(float_to_int(f.round_ties_even(), span)?)
            }
            (Function::Str, Value::Str(s)) => Value::Str(s),
            (Function::Str, Value::Int(n)) => Value::Str(n.to_string()),
            (Function::Str, Value::Bool(b)) => Value::Str(if b { "True" } else { "False" }.into()),
            (Function::Int, Value::Int(n)) => Value::Int(n),
            (Function::Int, Value::Float(f)) => Value::Int(float_to_int(f.trunc(), span)?),
            (Function::Int, Value::Str(s)) => Value::Int(parse_int(&s, span)?),
            (function @ (Function::Lower | Function::Upper), Value::Str(s)) => {
                // Scanning and mapping are paid by the input's size before they run.
                self.charge(1 + s.len() / 64, span)?;
                let sigma = function == Function::Lower && sigma_divergent(&s);
                if case_divergent(&s) || sigma {
                    let message =
                        "this text holds a character whose case mapping differs from CPython";
                    return Err(error(Code::Unsupported, message, span));
                }
                let mapped = if function == Function::Lower {
                    s.to_lowercase()
                } else {
                    s.to_uppercase()
                };
                self.string(mapped, span)?
            }
            (Function::StartsWith, Value::Str(s)) => match second {
                Some(Value::Str(prefix)) => Value::Bool(s.starts_with(&prefix)),
                _ => return Err(unchecked(span, "a non-string prefix")),
            },
            (Function::EndsWith, Value::Str(s)) => match second {
                Some(Value::Str(suffix)) => Value::Bool(s.ends_with(&suffix)),
                _ => return Err(unchecked(span, "a non-string suffix")),
            },
            _ => return Err(unchecked(span, "this argument")),
        })
    }
}

/// Code points whose single-character `upper()` or `lower()` differs between Rust's standard
/// library and CPython 3.14.10, measured over every code point on 2026-12-09 with rustc 1.100.1:
/// the toolchain carries Unicode 18.0 tables and CPython 16.0, so newer case pairs (U+A7CE,
/// U+16EA0...) and two older letters Rust now uppercases (U+0277, U+027C) map differently.
/// Case-mapping text containing one would return a different string from CPython, so it fails the
/// step instead. Inclusive ranges, sorted; `tests/n0` checks the list against CPython's mapping of
/// every code point.
const CASE_DIVERGENT: &[(char, char)] = &[
    ('\u{277}', '\u{277}'),
    ('\u{27c}', '\u{27c}'),
    ('\u{a7ce}', '\u{a7cf}'),
    ('\u{a7d2}', '\u{a7d5}'),
    ('\u{a7dd}', '\u{a7dd}'),
    ('\u{a7e2}', '\u{a7e2}'),
    ('\u{ab4b}', '\u{ab4c}'),
    ('\u{ab6c}', '\u{ab6d}'),
    ('\u{16ea0}', '\u{16eb8}'),
    ('\u{16ebb}', '\u{16ed3}'),
    ('\u{1df40}', '\u{1df41}'),
    ('\u{1df48}', '\u{1df4b}'),
    ('\u{1df4d}', '\u{1df4e}'),
    ('\u{1df51}', '\u{1df52}'),
    ('\u{1df68}', '\u{1df6f}'),
    ('\u{1df72}', '\u{1df7f}'),
    ('\u{1df95}', '\u{1df95}'),
];

/// Code points whose Cased or Case_Ignorable property differs between the same two Unicode
/// versions. `lower()` writes a capital sigma as a final `ς` or a medial `σ` depending on the
/// letters around it (`"ʕΣ".lower()` is `ʕς` in CPython 3.14.10, `ʕσ` in Rust 1.100.1), so text
/// holding Σ and one of these may differ. Measured 2026-12-09 over every code point placed before
/// and after Σ; `tests/n0` checks the list.
const SIGMA_DIVERGENT: &[(char, char)] = &[
    ('\u{295}', '\u{295}'),
    ('\u{558}', '\u{558}'),
    ('\u{58b}', '\u{58c}'),
    ('\u{5c8}', '\u{5c9}'),
    ('\u{b53}', '\u{b54}'),
    ('\u{1acf}', '\u{1af0}'),
    ('\u{208f}', '\u{208f}'),
    ('\u{209d}', '\u{209f}'),
    ('\u{a7ce}', '\u{a7cf}'),
    ('\u{a7d2}', '\u{a7d2}'),
    ('\u{a7d4}', '\u{a7d4}'),
    ('\u{a7dd}', '\u{a7dd}'),
    ('\u{a7e2}', '\u{a7e2}'),
    ('\u{a7f1}', '\u{a7f1}'),
    ('\u{ab6c}', '\u{ab6d}'),
    ('\u{107bb}', '\u{107bf}'),
    ('\u{10ec5}', '\u{10ec5}'),
    ('\u{10ec9}', '\u{10ecf}'),
    ('\u{10ef0}', '\u{10efb}'),
    ('\u{11b60}', '\u{11b60}'),
    ('\u{11b62}', '\u{11b64}'),
    ('\u{11b66}', '\u{11b66}'),
    ('\u{11dd9}', '\u{11dd9}'),
    ('\u{11df0}', '\u{11df0}'),
    ('\u{16ea0}', '\u{16eb8}'),
    ('\u{16ebb}', '\u{16ed3}'),
    ('\u{16ff2}', '\u{16ff3}'),
    ('\u{1d127}', '\u{1d128}'),
    ('\u{1d25b}', '\u{1d25c}'),
    ('\u{1d6a6}', '\u{1d6a6}'),
    ('\u{1df1f}', '\u{1df24}'),
    ('\u{1df2b}', '\u{1df7f}'),
    ('\u{1df90}', '\u{1df96}'),
    ('\u{1dfcd}', '\u{1dfff}'),
    ('\u{1e6e3}', '\u{1e6e3}'),
    ('\u{1e6e6}', '\u{1e6e6}'),
    ('\u{1e6ee}', '\u{1e6ef}'),
    ('\u{1e6f5}', '\u{1e6f5}'),
    ('\u{1e6ff}', '\u{1e6ff}'),
];

fn sigma_divergent(text: &str) -> bool {
    text.contains('\u{3a3}')
        && text.chars().any(|c| {
            SIGMA_DIVERGENT
                .iter()
                .any(|(low, high)| (*low..=*high).contains(&c))
        })
}

fn case_divergent(text: &str) -> bool {
    text.chars().any(|c| {
        c >= CASE_DIVERGENT[0].0
            && CASE_DIVERGENT
                .iter()
                .any(|(low, high)| (*low..=*high).contains(&c))
    })
}

fn base_span(expr: &Expr) -> Span {
    match &expr.kind {
        Kind::Index(base, _) | Kind::Attribute(base, _) => base.span,
        _ => expr.span,
    }
}

fn none_read(span: Span) -> Diagnostic {
    error(Code::ValueError, "this value is None", span)
}

fn overflow(span: Span) -> Diagnostic {
    let message = "integer result exceeds 64 bits; CPython would compute a larger integer";
    error(Code::Overflow, message, span)
}

fn zero_division(span: Span) -> Diagnostic {
    error(Code::ZeroDivision, "division by zero", span)
}

/// CPython's sequence index: negative counts from the end; out of range fails.
fn list_index(items: &[Value], index: i64, span: Span) -> Result<&Value, Diagnostic> {
    let length = items.len() as i64;
    let position = if index < 0 { index + length } else { index };
    usize::try_from(position)
        .ok()
        .and_then(|p| items.get(p))
        .ok_or_else(|| {
            let message = format!("list index {index} is out of range for {length} items");
            error(Code::Index, message, span)
        })
}

fn float_to_int(f: f64, span: Span) -> Result<i64, Diagnostic> {
    if f.is_nan() {
        return Err(error(
            Code::ValueError,
            "cannot convert NaN to an integer",
            span,
        ));
    }
    // Every integral float in [-2^63, 2^63) converts exactly.
    if f < -((1u64 << 63) as f64) || f >= (1u64 << 63) as f64 {
        return Err(overflow(span));
    }
    Ok(f as i64)
}

/// CPython's `int(text)` in base 10 for ASCII text: surrounding whitespace (space, `\t`, `\n`,
/// `\r`, `\x0b`, `\x0c`; CPython 3.14.10 refuses `\x1c`–`\x1f` here), one sign, digits with
/// single underscores between them, at most 4300 digits (CPython's default
/// `sys.get_int_max_str_digits()`). Non-ASCII digits and spaces, which CPython also accepts, are
/// refused rather than misread.
fn parse_int(text: &str, span: Span) -> Result<i64, Diagnostic> {
    let invalid = || {
        // The text may be private input: quote only its start.
        let shown: String = text.chars().take(32).collect();
        let more = if text.len() > shown.len() { "..." } else { "" };
        let message = format!("invalid literal for int(): {shown:?}{more}");
        error(Code::ValueError, message, span)
    };
    if !text.is_ascii() {
        let message = "int() of non-ASCII text is not supported";
        return Err(error(Code::Unsupported, message, span));
    }
    let space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c');
    let trimmed = text.trim_matches(space);
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let bytes = digits.as_bytes();
    let well_formed = !bytes.is_empty()
        && bytes.iter().all(|b| b.is_ascii_digit() || *b == b'_')
        && bytes[0] != b'_'
        && bytes[bytes.len() - 1] != b'_'
        && !digits.contains("__");
    if !well_formed {
        return Err(invalid());
    }
    if bytes.iter().filter(|b| b.is_ascii_digit()).count() > 4300 {
        let message = "int() of text longer than 4300 digits";
        return Err(error(Code::ValueError, message, span));
    }
    let mut value: i64 = 0;
    for b in bytes.iter().filter(|b| b.is_ascii_digit()) {
        let digit = i64::from(b - b'0');
        value = value
            .checked_mul(10)
            .and_then(|v| {
                if negative {
                    v.checked_sub(digit)
                } else {
                    v.checked_add(digit)
                }
            })
            .ok_or_else(|| overflow(span))?;
    }
    Ok(value)
}

fn as_float(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

/// CPython's binary arithmetic on ints and floats; an int meets a float as a float.
fn arithmetic(op: BinOp, a: Value, b: Value, span: Span) -> Result<Value, Diagnostic> {
    if let (Value::Int(x), Value::Int(y)) = (&a, &b) {
        let (x, y) = (*x, *y);
        let checked = match op {
            BinOp::Add => x.checked_add(y),
            BinOp::Sub => x.checked_sub(y),
            BinOp::Mul => x.checked_mul(y),
            BinOp::Div => return int_true_division(x, y, span),
            BinOp::FloorDiv | BinOp::Mod if y == 0 => return Err(zero_division(span)),
            BinOp::FloorDiv => x.checked_div(y).map(|q| {
                if x % y != 0 && ((x < 0) != (y < 0)) {
                    q - 1
                } else {
                    q
                }
            }),
            // `i64::MIN % -1` is 0 in CPython; Rust's checked remainder reports it as overflow.
            BinOp::Mod if y == -1 => Some(0),
            BinOp::Mod => x.checked_rem(y).map(|r| {
                if r != 0 && ((r < 0) != (y < 0)) {
                    r + y
                } else {
                    r
                }
            }),
        };
        return checked.map(Value::Int).ok_or_else(|| overflow(span));
    }
    let (Some(x), Some(y)) = (as_float(&a), as_float(&b)) else {
        return Err(unchecked(span, "arithmetic on non-numbers"));
    };
    Ok(Value::Float(match op {
        BinOp::Add => x + y,
        BinOp::Sub => x - y,
        BinOp::Mul => x * y,
        BinOp::Div if y == 0.0 => return Err(zero_division(span)),
        BinOp::Div => x / y,
        BinOp::FloorDiv | BinOp::Mod if y == 0.0 => return Err(zero_division(span)),
        BinOp::FloorDiv => float_div_mod(x, y).0,
        BinOp::Mod => float_div_mod(x, y).1,
    }))
}

/// `int / int`. Both operands within 2^53 convert to floats exactly, so one IEEE division is the
/// correctly rounded quotient CPython computes. Beyond that, CPython's exact algorithm is not
/// reproduced, so the step fails rather than risk a different last bit.
fn int_true_division(x: i64, y: i64, span: Span) -> Result<Value, Diagnostic> {
    const EXACT: u64 = 1 << 53;
    if y == 0 {
        return Err(zero_division(span));
    }
    if x.unsigned_abs() > EXACT || y.unsigned_abs() > EXACT {
        let message = "true division of integers beyond 2^53 is not supported";
        return Err(error(Code::Unsupported, message, span));
    }
    Ok(Value::Float(x as f64 / y as f64))
}

/// CPython's `divmod` for floats (`Objects/floatobject.c`, `_float_div_mod`), step for step, so
/// `//` and `%` give the same bits, signed zeros included.
fn float_div_mod(vx: f64, wx: f64) -> (f64, f64) {
    let mut modulo = vx % wx;
    let mut div = (vx - modulo) / wx;
    if modulo != 0.0 {
        if (wx < 0.0) != (modulo < 0.0) {
            modulo += wx;
            div -= 1.0;
        }
    } else {
        modulo = 0.0f64.copysign(wx);
    }
    let floordiv = if div != 0.0 {
        let floor = div.floor();
        if div - floor > 0.5 {
            floor + 1.0
        } else {
            floor
        }
    } else {
        0.0f64.copysign(vx / wx)
    };
    (floordiv, modulo)
}

/// One link of a comparison chain. Ordering a NaN is false in CPython, not an error.
fn compare(left: &Value, op: CmpOp, right: &Value, span: Span) -> Result<bool, Diagnostic> {
    let ordered = |test: fn(Ordering) -> bool| match left.py_cmp(right) {
        Some(order) => Ok(test(order)),
        None if as_float(left).is_some() && as_float(right).is_some() => Ok(false),
        None => Err(unchecked(span, "ordering values of different kinds")),
    };
    match op {
        CmpOp::Eq => Ok(left.py_eq(right)),
        CmpOp::NotEq => Ok(!left.py_eq(right)),
        CmpOp::Lt => ordered(Ordering::is_lt),
        CmpOp::LtE => ordered(Ordering::is_le),
        CmpOp::Gt => ordered(Ordering::is_gt),
        CmpOp::GtE => ordered(Ordering::is_ge),
        CmpOp::Is => Ok(*left == Value::None),
        CmpOp::IsNot => Ok(*left != Value::None),
        CmpOp::In | CmpOp::NotIn => {
            let found = match (left, right) {
                (_, Value::List(items)) => items.iter().any(|item| left.py_eq(item)),
                (Value::Str(needle), Value::Str(haystack)) => haystack.contains(needle.as_str()),
                (_, Value::None) => return Err(none_read(span)),
                _ => return Err(unchecked(span, "`in` on this value")),
            };
            Ok(found == (op == CmpOp::In))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::n0::diagnostics::{Code, Diagnostic};
    use crate::n0::value::Value;
    use std::collections::BTreeMap;
    use time::OffsetDateTime;

    use crate::n0::check::{Scope, check};
    use crate::n0::schema::from_schema;
    use crate::n0::syntax::{Limits as SyntaxLimits, parse};
    use serde_json::{Value as Json, json};

    fn now() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_796_751_000).unwrap()
    }

    /// Check `text` against `schema` (the type of `fields`), then evaluate it on `input`.
    fn run(text: &str, schema: Json, input: Json, limits: &Limits) -> Result<Value, Diagnostic> {
        let ty = from_schema(&schema).unwrap();
        let expr = parse(text, &SyntaxLimits::default()).unwrap_or_else(|d| panic!("{text}: {d}"));
        let scope = Scope::new(BTreeMap::from([("fields".to_owned(), ty.clone())])).unwrap();
        check(&expr, &scope).unwrap_or_else(|d| panic!("{text}: {d}"));
        let fields = Value::from_json(&input, &ty)?;
        let env = Env::new(
            BTreeMap::from([("fields".to_owned(), fields)]),
            now(),
            crate::time::zone::paris(),
        );
        evaluate(&expr, &env, limits)
    }

    fn numbers() -> Json {
        json!({"type": "object", "required": ["i", "j", "x", "y", "s", "t"], "properties": {
            "i": {"type": "integer"}, "j": {"type": "integer"},
            "x": {"type": "number"}, "y": {"type": "number"},
            "s": {"type": "string"}, "t": {"type": "string"},
        }})
    }

    fn eval_numbers(text: &str, input: Json) -> Result<Value, Diagnostic> {
        let mut full = json!({"i": 0, "j": 0, "x": 0, "y": 0, "s": "", "t": ""});
        for (k, v) in input.as_object().unwrap() {
            full[k] = v.clone();
        }
        run(text, numbers(), full, &Limits::default())
    }

    #[test]
    fn n0_evaluator_python_arithmetic() {
        use Value::{Bool, Float, Int, Str};
        for (text, input, expected) in [
            ("-7 // 2", json!({}), Int(-4)),
            ("7 // -2", json!({}), Int(-4)),
            ("-7 % 2", json!({}), Int(1)),
            ("7 % -2", json!({}), Int(-1)),
            ("7 / 2", json!({}), Float(3.5)),
            ("fields.i // -1", json!({"i": i64::MIN + 1}), Int(i64::MAX)),
            ("fields.i % -1", json!({"i": i64::MIN}), Int(0)),
            ("fields.x // 2", json!({"x": -7.5}), Float(-4.0)),
            ("fields.x % -2", json!({"x": 7.5}), Float(-0.5)),
            (
                "fields.x % fields.y",
                json!({"x": -0.0, "y": 3}),
                Float(0.0),
            ),
            (
                "fields.x / fields.y",
                json!({"x": 1e10, "y": 1e-300}),
                Float(f64::INFINITY),
            ),
            ("fields.i / 3", json!({"i": 1}), Float(1.0 / 3.0)),
            ("round(fields.x)", json!({"x": 2.5}), Int(2)),
            ("round(fields.x)", json!({"x": -2.5}), Int(-2)),
            ("round(fields.x)", json!({"x": 3.5}), Int(4)),
            ("int(fields.x)", json!({"x": -2.7}), Int(-2)),
            ("int(fields.s)", json!({"s": " \t-1_000\n"}), Int(-1000)),
            ("int(fields.s)", json!({"s": "+007"}), Int(7)),
            ("int(fields.s)", json!({"s": "0".repeat(4300)}), Int(0)),
            ("fields.x + 0", json!({"x": 2}), Int(2)),
            ("abs(fields.x)", json!({"x": -0.0}), Float(0.0)),
            ("str(fields.i == 1)", json!({"i": 1}), Str("True".into())),
            ("str(fields.i)", json!({"i": -12}), Str("-12".into())),
            ("len(fields.s)", json!({"s": "Société"}), Int(7)),
            (
                "fields.s.lower()",
                json!({"s": "ΑΣ İ"}),
                Str("ας i\u{307}".into()),
            ),
            (
                "fields.s.upper()",
                json!({"s": "straße"}),
                Str("STRASSE".into()),
            ),
            (
                "fields.t in fields.s",
                json!({"s": "abc", "t": ""}),
                Bool(true),
            ),
            (
                "fields.s < fields.t",
                json!({"s": "é", "t": "z"}),
                Bool(false),
            ),
            (
                "fields.i == fields.x",
                json!({"i": 9_007_199_254_740_993i64, "x": 9_007_199_254_740_992.0}),
                Bool(false),
            ),
            ("fields.x < 1 or fields.x >= 1", json!({"x": 1}), Bool(true)),
            (
                "0 < fields.i < 10 == fields.j",
                json!({"i": 5, "j": 10}),
                Bool(true),
            ),
            (
                "0 < fields.i < 10 == fields.j",
                json!({"i": 50, "j": 10}),
                Bool(false),
            ),
        ] {
            let value =
                eval_numbers(text, input.clone()).unwrap_or_else(|d| panic!("{text} {input}: {d}"));
            match (&value, &expected) {
                (Float(a), Float(b)) => assert_eq!(a.to_bits(), b.to_bits(), "{text} {input}"),
                _ => assert_eq!(value, expected, "{text} {input}"),
            }
        }
        for (text, input, code) in [
            ("fields.i / fields.j", json!({"i": 1}), Code::ZeroDivision),
            ("fields.i // fields.j", json!({"i": 1}), Code::ZeroDivision),
            ("fields.i % fields.j", json!({"i": 1}), Code::ZeroDivision),
            ("fields.x / fields.y", json!({"x": 1.5}), Code::ZeroDivision),
            ("fields.x % fields.y", json!({"x": 1.5}), Code::ZeroDivision),
            (
                "fields.i * fields.i",
                json!({"i": 1i64 << 62}),
                Code::Overflow,
            ),
            ("-fields.i", json!({"i": i64::MIN}), Code::Overflow),
            ("abs(fields.i)", json!({"i": i64::MIN}), Code::Overflow),
            ("fields.i // -1", json!({"i": i64::MIN}), Code::Overflow),
            (
                "fields.i / 3",
                json!({"i": (1i64 << 53) + 1}),
                Code::Unsupported,
            ),
            (
                "round(fields.x / fields.y)",
                json!({"x": 1e10, "y": 1e-300}),
                Code::Overflow,
            ),
            (
                "int(fields.x / fields.y - fields.x / fields.y)",
                json!({"x": 1e10, "y": 1e-300}),
                Code::ValueError,
            ),
            ("int(fields.s)", json!({"s": "1__0"}), Code::ValueError),
            ("int(fields.s)", json!({"s": "0x10"}), Code::ValueError),
            ("int(fields.s)", json!({"s": "_1"}), Code::ValueError),
            ("int(fields.s)", json!({"s": ""}), Code::ValueError),
            (
                "int(fields.s)",
                json!({"s": "99999999999999999999"}),
                Code::Overflow,
            ),
            ("int(fields.s)", json!({"s": "١٢"}), Code::Unsupported),
            ("int(fields.s)", json!({"s": "\u{1c}1"}), Code::ValueError),
            ("int(fields.s)", json!({"s": "1\u{1f}"}), Code::ValueError),
            (
                "int(fields.s)",
                json!({"s": "0".repeat(4301)}),
                Code::ValueError,
            ),
            (
                "fields.x == 1",
                json!({"x": 18446744073709551617.0}),
                Code::Input,
            ),
            ("fields.x == 1", json!({"x": -9.3e18}), Code::Input),
        ] {
            let diagnostic = eval_numbers(text, input.clone()).expect_err(text);
            assert_eq!(diagnostic.code, code, "{text} {input}: {diagnostic}");
        }
        let nan = "fields.x / fields.y - fields.x / fields.y";
        let compared = format!("({nan}) < 1 or ({nan}) >= 1 or ({nan}) == ({nan})");
        assert_eq!(
            eval_numbers(&compared, json!({"x": 1e10, "y": 1e-300})).unwrap(),
            Bool(false)
        );
    }

    #[test]
    fn n0_evaluator_reads_data_keys() {
        let schema = json!({"type": "object", "required": ["items", "keys", "get", "list"],
        "properties": {
            "items": {"type": "string"}, "keys": {"type": "integer"},
            "get": {"type": "boolean"}, "missing": {"type": "string"},
            "list": {"type": "array", "items": {"type": "object", "required": ["v"],
                "properties": {"v": {"type": ["integer", "null"]}}}},
        }});
        let input = json!({"items": "data", "keys": 3, "get": true,
        "list": [{"v": 1}, {"v": null}, {"v": 7}]});
        let ok = |text: &str| run(text, schema.clone(), input.clone(), &Limits::default());
        for text in [
            "fields.items == 'data' and fields['keys'] == 3 and fields.get",
            "fields.missing is None and fields['missing'] is None",
            "fields.list[-1].v is not None and fields.list[-1].v == 7 and fields.list[1].v is None",
            "any(t.v is not None and t.v > 5 for t in fields.list)",
            "not all(t.v is not None for t in fields.list)",
            "fields.list[1].v is not None and fields.list[1].v > 0 or True",
            "fields.list[fields.keys - 2].v is None and fields.list[fields.keys - 1].v is not None",
            "(fields.list[1] if fields.get else fields.list[0]).v is None",
            "any(any(t.v is None for t in fields.list) and t.v is not None and t.v == 7 \
            for t in fields.list)",
        ] {
            assert_eq!(ok(text).unwrap(), Value::Bool(true), "{text}");
        }
        assert_eq!(
            ok("fields.list[3].v is None").unwrap_err().code,
            Code::Index
        );
        assert_eq!(
            ok("fields.list[-4].v is None").unwrap_err().code,
            Code::Index
        );
    }

    #[test]
    fn n0_evaluator_bounded_no_ambient_access() {
        // Constructs that could reach outside or explode never get to the evaluator.
        for (text, code) in [
            ("10 ** 10 ** 10", Code::Power),
            ("open('/etc/passwd')", Code::Call),
            ("print(fields)", Code::Call),
            ("__import__('os')", Code::Name),
            ("fields.__class__", Code::Name),
        ] {
            assert_eq!(
                parse(text, &SyntaxLimits::default()).unwrap_err().code,
                code,
                "{text}"
            );
        }
        let scope = Scope::new(BTreeMap::new()).unwrap();
        let repeat = parse("'a' * 1000000000", &SyntaxLimits::default()).unwrap();
        assert_eq!(check(&repeat, &scope).unwrap_err().code, Code::Type);

        // Only the given values are reachable; an unbound name fails the step.
        let os = parse("os is None", &SyntaxLimits::default()).unwrap();
        let empty = Env::new(BTreeMap::new(), now(), crate::time::zone::paris());
        let diagnostic = evaluate(&os, &empty, &Limits::default()).unwrap_err();
        assert_eq!(diagnostic.code, Code::Input);
        let clock = parse("now == now", &SyntaxLimits::default()).unwrap();
        assert_eq!(
            evaluate(&clock, &empty, &Limits::default()).unwrap(),
            Value::Bool(true)
        );

        // Step budget: exact boundary and one under.
        let small = parse("1 == 1 and True", &SyntaxLimits::default()).unwrap();
        let exact = Limits {
            steps: 5,
            ..CEILING
        };
        assert_eq!(evaluate(&small, &empty, &exact).unwrap(), Value::Bool(true));
        let under = Limits {
            steps: 4,
            ..CEILING
        };
        assert_eq!(
            evaluate(&small, &empty, &under).unwrap_err().code,
            Code::LimitSteps
        );

        // Nested generators over a large list stop at the ceiling, even when asked for more.
        let schema = json!({"type": "object", "required": ["tasks"], "properties": {"tasks": {
        "type": "array", "items": {"type": "object", "required": ["late"],
            "properties": {"late": {"type": "boolean"}}}}}});
        let tasks: Vec<Json> = (0..300).map(|_| json!({"late": false})).collect();
        let nested = "any(any(any(a.late and b.late and c.late for c in fields.tasks) \
        for b in fields.tasks) for a in fields.tasks)";
        let raised = Limits {
            steps: usize::MAX,
            string_bytes: usize::MAX,
        };
        let diagnostic = run(nested, schema.clone(), json!({"tasks": tasks}), &raised).unwrap_err();
        assert_eq!(diagnostic.code, Code::LimitSteps);

        // String operations are paid by size: 1,000 uppercasings of a 64 KiB input run out of
        // steps instead of taking seconds.
        let large = json!({"type": "object", "required": ["s", "tasks"], "properties": {
        "s": {"type": "string"},
        "tasks": {"type": "array", "items": {"type": "boolean"}}}});
        let input = json!({"s": "a".repeat(1 << 16), "tasks": vec![true; 1000]});
        let text = "all(len(fields.s.upper()) > 0 for t in fields.tasks)";
        let diagnostic = run(text, large, input, &CEILING).unwrap_err();
        assert_eq!(diagnostic.code, Code::LimitSteps);

        // Computed strings are bounded: "ŉ".upper() is 3 bytes for 2.
        let text =
            json!({"type": "object", "required": ["s"], "properties": {"s": {"type": "string"}}});
        let input = json!({"s": "ŉ".repeat(10)});
        let fits = Limits {
            string_bytes: 30,
            ..CEILING
        };
        let value = run("fields.s.upper()", text.clone(), input.clone(), &fits).unwrap();
        assert_eq!(value, Value::Str("\u{2bc}N".repeat(10)));
        let tight = Limits {
            string_bytes: 29,
            ..CEILING
        };
        let diagnostic = run("fields.s.upper()", text, input, &tight).unwrap_err();
        assert_eq!(diagnostic.code, Code::LimitSize);

        // Same inputs, same result.
        let input = json!({"tasks": [{"late": false}, {"late": true}]});
        let first = run(
            "any(t.late for t in fields.tasks)",
            schema.clone(),
            input.clone(),
            &CEILING,
        );
        let second = run("any(t.late for t in fields.tasks)", schema, input, &CEILING);
        assert_eq!(first, second);
        assert_eq!(first.unwrap(), Value::Bool(true));
    }
}
