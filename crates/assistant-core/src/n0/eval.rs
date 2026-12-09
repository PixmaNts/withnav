//! Bounded evaluation of a checked N0 expression.
//!
//! The evaluator reads only the values it is given: the visible results and `now`. It has no
//! file, network, clock or environment access, and every name it does not hold fails the step.
//!
//! Evaluation is bounded twice. The parser bounds the expression (bytes, tokens, nodes, depth),
//! and the evaluator counts steps: one per node evaluated, plus the size of every value copied out
//! of the inputs. `any`/`all` over input lists is where unbounded work could come from: nested
//! generators over lists of a few thousand items multiply.

use super::diagnostics::{Code, Diagnostic, Span};
use super::syntax::{CmpOp, Expr, Kind, Logic};
use super::value::Value;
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

/// The values an expression may read: the visible results and `now`, the trigger time.
#[derive(Clone, Debug)]
pub struct Env {
    values: BTreeMap<String, Value>,
}

impl Env {
    pub fn new(results: BTreeMap<String, Value>, now: OffsetDateTime) -> Self {
        let mut values = results;
        values.insert("now".into(), Value::DateTime(now));
        Self { values }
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
}

impl Evaluator<'_> {
    fn charge(&mut self, cost: usize, span: Span) -> Result<(), Diagnostic> {
        self.steps = self.steps.checked_sub(cost).ok_or_else(|| {
            let message = "evaluation exceeds its step budget";
            error(Code::LimitSteps, message, span)
        })?;
        Ok(())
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
            Kind::Not(operand) => Value::Bool(!self.boolean(operand)?),
            Kind::Neg(_) | Kind::Binary(..) | Kind::Call { .. } => {
                let message = "arithmetic and calls are not evaluated yet";
                return Err(error(Code::Unsupported, message, span));
            }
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

fn as_float(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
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
    use super::super::check::{Scope, check};
    use super::super::schema::from_schema;
    use super::super::syntax::{Limits as SyntaxLimits, parse};
    use super::*;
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
        let env = Env::new(BTreeMap::from([("fields".to_owned(), fields)]), now());
        evaluate(&expr, &env, limits)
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
        let empty = Env::new(BTreeMap::new(), now());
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
