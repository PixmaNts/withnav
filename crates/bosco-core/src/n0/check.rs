//! Type, name and guard checks of a parsed N0 expression against the declared types of the
//! results it may read.
//!
//! Every rule here refuses a text CPython would run, because its result would depend on values
//! the definition does not control: an unknown name or field raises at run time, a comparison
//! between a string and a number raises or is always false, and reading a field that may be
//! `None` raises as soon as it is compared or computed with. Refusing at validation turns those
//! run-time failures into diagnostics the author fixes before any question.
//!
//! Guards: a read of a value that may be `None` is accepted only where a test has proven it is
//! not: on the right of `and` after `x is not None`, on the right of `or` after `x is None`, and in
//! the matching branch of a conditional expression. Proofs attach to access paths
//! (`fields.amount`, `mail["from"]`, `tasks[0].due`), which are stable because N0 values never
//! change during an evaluation.

use super::diagnostics::{Code, Diagnostic, Span};
use super::schema::Type;
use super::syntax::{CmpOp, Expr, Function, KEYWORDS, Kind, Logic};
use std::collections::{BTreeMap, BTreeSet};

/// Names unavailable as bindings for expressions and workflow loop variables.
pub(crate) const RESERVED: &[&str] = &[
    "len", "abs", "round", "str", "int", "any", "all", "dates", "now", "is_set",
];

/// The names an expression may read, with their declared types. `now`, the trigger time, is
/// always visible.
#[derive(Clone, Debug)]
pub struct Scope {
    names: BTreeMap<String, Type>,
}

impl Scope {
    pub fn new(results: BTreeMap<String, Type>) -> Result<Self, Diagnostic> {
        if let Some(name) = results
            .keys()
            .find(|n| n.as_str() != "is_set" && RESERVED.contains(&n.as_str()))
        {
            let message = format!("a visible result cannot be named `{name}`: N0 reserves it");
            return Err(Diagnostic::new(
                Code::ReservedName,
                message,
                Span::new(0, 0),
            ));
        }
        let mut names = results;
        names.insert("now".into(), Type::DateTime);
        Ok(Self { names })
    }
}

/// The type of `expr`, or the first refusal. The result may be optional: returning a value that
/// may be `None` is not a read.
pub fn check(expr: &Expr, scope: &Scope) -> Result<Type, Diagnostic> {
    Checker {
        names: scope.names.clone(),
    }
    .ty(expr, &Facts::new())
}

/// Check an expression used as a condition: it must be a boolean, never `None`.
pub(crate) fn check_condition(expr: &Expr, scope: &Scope) -> Result<(), Diagnostic> {
    let checker = Checker {
        names: scope.names.clone(),
    };
    match checker.value(expr, &Facts::new())? {
        Type::Bool => Ok(()),
        other => Err(mismatch(expr.span, "a condition must be a bool", &other)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Segment {
    Key(String),
    Index(i64),
}

type Path = Vec<Segment>;
/// Access paths proven not `None` at this point of the expression.
type Facts = BTreeSet<Path>;

fn path(expr: &Expr) -> Option<Path> {
    match &expr.kind {
        Kind::Name(name) => Some(vec![Segment::Key(name.clone())]),
        Kind::Attribute(base, field) => {
            let mut path = path(base)?;
            path.push(Segment::Key(field.clone()));
            Some(path)
        }
        Kind::Index(base, index) => {
            let segment = match &index.kind {
                Kind::Str(key) => Segment::Key(key.clone()),
                Kind::Int(i) => Segment::Index(*i),
                Kind::Neg(inner) => match inner.kind {
                    Kind::Int(i) => Segment::Index(i.checked_neg()?),
                    _ => return None,
                },
                _ => return None,
            };
            let mut path = path(base)?;
            path.push(segment);
            Some(path)
        }
        _ => None,
    }
}

fn render(path: &Path) -> String {
    let mut text = String::new();
    for (i, segment) in path.iter().enumerate() {
        match segment {
            Segment::Key(key) if i == 0 => text.push_str(key),
            Segment::Key(key) if is_identifier(key) => text.push_str(&format!(".{key}")),
            Segment::Key(key) => text.push_str(&format!("[{key:?}]")),
            Segment::Index(index) => text.push_str(&format!("[{index}]")),
        }
    }
    text
}

/// Whether `key` can be written as `.key`: the advice in a diagnostic must be text the parser
/// accepts, and keywords and `__` names need bracket access there.
fn is_identifier(key: &str) -> bool {
    key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !key.starts_with("__")
        && !KEYWORDS.contains(&key)
}

/// Paths proven not `None` when `expr` evaluates to `truth`.
fn proven(expr: &Expr, truth: bool) -> Facts {
    match &expr.kind {
        Kind::Compare(left, rest) => match &rest[..] {
            [(op @ (CmpOp::Is | CmpOp::IsNot), right)] if right.kind == Kind::None => {
                if (*op == CmpOp::IsNot) == truth {
                    path(left).into_iter().collect()
                } else {
                    Facts::new()
                }
            }
            _ => Facts::new(),
        },
        Kind::Not(inner) => proven(inner, !truth),
        Kind::Logic(Logic::And, a, b) if truth => &proven(a, true) | &proven(b, true),
        Kind::Logic(Logic::Or, a, b) if !truth => &proven(a, false) | &proven(b, false),
        _ => Facts::new(),
    }
}

fn mismatch(span: Span, what: &str, got: &Type) -> Diagnostic {
    let message = format!("{what}, not {}", got.describe());
    Diagnostic::new(Code::Type, message, span)
}

fn numeric(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Number)
}

fn text(ty: &Type) -> bool {
    matches!(ty, Type::Str | Type::Enum(_))
}

fn day_like(ty: &Type) -> bool {
    matches!(ty, Type::Str | Type::Enum(_) | Type::Date | Type::DateTime)
}

/// Same-type operands, as technical specification 05 §1.3 requires; integers and numbers are
/// both numbers.
fn comparable(a: &Type, b: &Type, ordering: bool) -> bool {
    (numeric(a) && numeric(b))
        || (text(a) && text(b))
        || (a == b && matches!(a, Type::Date | Type::DateTime))
        || (!ordering && *a == Type::Bool && *b == Type::Bool)
}

struct Checker {
    names: BTreeMap<String, Type>,
}

impl Checker {
    /// Type of `expr` for a consumer that needs a value: `None` and unproven optionals refused.
    fn value(&self, expr: &Expr, facts: &Facts) -> Result<Type, Diagnostic> {
        match self.ty(expr, facts)? {
            Type::Optional(inner) => {
                let message = match path(expr) {
                    Some(read) => {
                        let read = render(&read);
                        format!(
                            "`{read}` may be None ({}); guard it first: `{read} is not None and ...`",
                            inner.describe()
                        )
                    }
                    None => format!(
                        "this value may be None ({}); test a field with `is not None` before \
                            using it",
                        inner.describe()
                    ),
                };
                Err(Diagnostic::new(Code::Unguarded, message, expr.span))
            }
            Type::None => {
                let message = "None cannot be used here; test it with `is None` or `is not None`";
                Err(Diagnostic::new(Code::Type, message, expr.span))
            }
            ty => Ok(ty),
        }
    }

    fn ty(&self, expr: &Expr, facts: &Facts) -> Result<Type, Diagnostic> {
        let span = expr.span;
        let ty = match &expr.kind {
            Kind::None => Type::None,
            Kind::Bool(_) => Type::Bool,
            Kind::Int(_) => Type::Int,
            Kind::Str(_) => Type::Str,
            Kind::Name(name) => match self.names.get(name) {
                Some(ty) => ty.clone(),
                None if name == "dates" => {
                    let message = "`dates` is a module: call dates.day, dates.days_between, \
                        dates.weekday or dates.hour";
                    return Err(Diagnostic::new(Code::Type, message, span));
                }
                None => {
                    let visible: Vec<&str> = self.names.keys().map(String::as_str).collect();
                    let message = format!("unknown name `{name}`; visible: {}", visible.join(", "));
                    return Err(Diagnostic::new(Code::UnknownName, message, span));
                }
            },
            Kind::Attribute(base, field) => self.field(base, field, span, facts)?,
            Kind::Index(base, index) => match self.value(base, facts)? {
                Type::List(item) => match self.value(index, facts)? {
                    Type::Int => *item,
                    other => {
                        return Err(mismatch(index.span, "a list index must be an int", &other));
                    }
                },
                Type::Object(_) => match &index.kind {
                    Kind::Str(key) => self.field(base, key, span, facts)?,
                    _ => {
                        let message = "an object key must be a string literal";
                        return Err(Diagnostic::new(Code::Type, message, index.span));
                    }
                },
                other => {
                    return Err(mismatch(
                        base.span,
                        "only lists and objects are indexed",
                        &other,
                    ));
                }
            },
            Kind::Neg(operand) => match self.value(operand, facts)? {
                ty if numeric(&ty) => ty,
                other => return Err(mismatch(operand.span, "`-` needs a number", &other)),
            },
            Kind::Not(operand) => self.boolean(operand, facts)?,
            Kind::Binary(op, a, b) => {
                let (ta, tb) = (self.value(a, facts)?, self.value(b, facts)?);
                // Text joins text, as in Python: a url is its site written in plain, then data.
                if *op == super::syntax::BinOp::Add && text(&ta) && text(&tb) {
                    return Ok(Type::Str);
                }
                for (operand, ty) in [(a, &ta), (b, &tb)] {
                    if !numeric(ty) {
                        return Err(mismatch(operand.span, "arithmetic needs numbers", ty));
                    }
                }
                let float = *op == super::syntax::BinOp::Div;
                if float || ta == Type::Number || tb == Type::Number {
                    Type::Number
                } else {
                    Type::Int
                }
            }
            Kind::Logic(op, a, b) => {
                self.boolean(a, facts)?;
                let after = &proven(a, *op == Logic::And) | facts;
                self.boolean(b, &after)?
            }
            Kind::Compare(first, rest) => {
                let mut left = &**first;
                for (op, right) in rest {
                    self.comparison(left, *op, right, facts)?;
                    left = right;
                }
                Type::Bool
            }
            Kind::IfElse { test, body, orelse } => {
                self.boolean(test, facts)?;
                let body_ty = self.ty(body, &(&proven(test, true) | facts))?;
                let else_ty = self.ty(orelse, &(&proven(test, false) | facts))?;
                join(body_ty, else_ty).ok_or_else(|| {
                    let message = "both branches of a conditional must have the same type";
                    Diagnostic::new(Code::Type, message, span)
                })?
            }
            Kind::Call {
                function,
                receiver,
                args,
            } => self.call(*function, receiver.as_deref(), args, span, facts)?,
            Kind::Quantifier {
                element, var, iter, ..
            } => {
                let item = match self.value(iter, facts)? {
                    Type::List(item) => *item,
                    other => {
                        return Err(mismatch(
                            iter.span,
                            "any() and all() iterate a list",
                            &other,
                        ));
                    }
                };
                let mut inner = Checker {
                    names: self.names.clone(),
                };
                inner.names.insert(var.clone(), item);
                let root = Segment::Key(var.clone());
                let outer: Facts = facts.iter().filter(|p| p[0] != root).cloned().collect();
                inner.boolean(element, &outer)?
            }
            Kind::List(_) => {
                let message = "a list is only allowed right after `in`";
                return Err(Diagnostic::new(Code::Type, message, span));
            }
        };
        Ok(match ty {
            Type::Optional(inner) if path(expr).is_some_and(|p| facts.contains(&p)) => *inner,
            ty => ty,
        })
    }

    fn boolean(&self, expr: &Expr, facts: &Facts) -> Result<Type, Diagnostic> {
        match self.value(expr, facts)? {
            Type::Bool => Ok(Type::Bool),
            other => Err(mismatch(
                expr.span,
                "`and`, `or`, `not` and tests need a bool",
                &other,
            )),
        }
    }

    pub fn field(
        &self,
        base: &Expr,
        field: &str,
        span: Span,
        facts: &Facts,
    ) -> Result<Type, Diagnostic> {
        match self.value(base, facts)? {
            Type::Object(fields) => fields.get(field).cloned().ok_or_else(|| {
                let owner = path(base).map_or_else(|| "this object".into(), |p| render(&p));
                let known: Vec<&str> = fields.keys().map(String::as_str).collect();
                let message = format!(
                    "`{owner}` has no field `{field}`; declared: {}",
                    known.join(", ")
                );
                Diagnostic::new(Code::UnknownField, message, span)
            }),
            other => Err(mismatch(
                base.span,
                &format!("only objects have field `{field}`"),
                &other,
            )),
        }
    }

    fn comparison(
        &self,
        left: &Expr,
        op: CmpOp,
        right: &Expr,
        facts: &Facts,
    ) -> Result<(), Diagnostic> {
        if matches!(op, CmpOp::Is | CmpOp::IsNot) {
            if right.kind != Kind::None {
                let message = "`is` and `is not` only compare with None; use `==` or `!=`";
                return Err(Diagnostic::new(Code::Type, message, right.span));
            }
            return self.ty(left, facts).map(drop);
        }
        if let Some(none) = [left, right].into_iter().find(|e| e.kind == Kind::None) {
            let message = "compare with None using `is None` or `is not None`";
            return Err(Diagnostic::new(Code::Type, message, none.span));
        }
        let lt = self.value(left, facts)?;
        let members = match (&right.kind, op) {
            (Kind::List(items), _) => items.iter().map(|i| (i, self.value(i, facts))).collect(),
            (_, CmpOp::In | CmpOp::NotIn) => match self.value(right, facts)? {
                Type::List(item) => vec![(right, Ok(*item))],
                ty if text(&ty) => vec![(right, Ok(Type::Str))],
                other => return Err(mismatch(right.span, "`in` needs a list or a str", &other)),
            },
            _ => vec![(right, self.value(right, facts))],
        };
        let ordering = matches!(op, CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE);
        for (member, ty) in members {
            let ty = ty?;
            if !comparable(&lt, &ty, ordering) {
                let message = format!(
                    "cannot compare {} with {}: operands must have the same type",
                    lt.describe(),
                    ty.describe()
                );
                return Err(Diagnostic::new(
                    Code::Type,
                    message,
                    left.span.to(member.span),
                ));
            }
            // A string literal outside an enum never equals it. Ordering and substring tests
            // (`state < "m"`, `state in "updown"`) can still hold, so they are not refused.
            let equality =
                matches!(op, CmpOp::Eq | CmpOp::NotEq) || matches!(right.kind, Kind::List(_));
            for (a, b) in [(&lt, member), (&ty, left)]
                .into_iter()
                .filter(|_| equality)
            {
                if let (Type::Enum(values), Kind::Str(s)) = (a, &b.kind)
                    && !values.contains(s)
                {
                    let message = format!("{s:?} is not one of {values:?}, so it never matches");
                    return Err(Diagnostic::new(Code::Type, message, b.span));
                }
            }
        }
        Ok(())
    }

    fn call(
        &self,
        function: Function,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: Span,
        facts: &Facts,
    ) -> Result<Type, Diagnostic> {
        let accept = |expr: &Expr, ok: fn(&Type) -> bool, what: &str| -> Result<Type, Diagnostic> {
            let ty = self.value(expr, facts)?;
            if ok(&ty) {
                Ok(ty)
            } else {
                Err(mismatch(expr.span, what, &ty))
            }
        };
        let subject = receiver
            .or(args.first())
            .ok_or_else(|| Diagnostic::new(Code::Call, "missing argument", span))?;
        Ok(match function {
            Function::Len => {
                accept(
                    subject,
                    |t| text(t) || matches!(t, Type::List(_)),
                    "len() needs a str or a list",
                )?;
                Type::Int
            }
            Function::Abs => accept(subject, numeric, "abs() needs a number")?,
            Function::Round => {
                accept(subject, numeric, "round() needs a number")?;
                Type::Int
            }
            Function::Str => {
                let what = "str() of other values may print differently from CPython; it takes \
                    a str, an int or a bool";
                accept(
                    subject,
                    |t| text(t) || matches!(t, Type::Int | Type::Bool),
                    what,
                )?;
                Type::Str
            }
            Function::Int => {
                accept(
                    subject,
                    |t| text(t) || numeric(t),
                    "int() needs a str or a number",
                )?;
                Type::Int
            }
            Function::Lower | Function::Upper => {
                accept(subject, text, "this method needs a str")?;
                Type::Str
            }
            Function::StartsWith | Function::EndsWith => {
                accept(subject, text, "this method needs a str")?;
                for arg in args {
                    accept(arg, text, "the prefix or suffix must be a str")?;
                }
                Type::Bool
            }
            Function::DatesDay => {
                accept(
                    subject,
                    day_like,
                    "dates.day() needs a date, a datetime or an ISO string",
                )?;
                Type::Date
            }
            Function::DatesDaysBetween | Function::DatesWeekday => {
                for arg in args {
                    accept(
                        arg,
                        day_like,
                        "dates functions need a date, a datetime or an ISO string",
                    )?;
                }
                Type::Int
            }
            Function::DatesHour => {
                let ok = |t: &Type| text(t) || *t == Type::DateTime;
                accept(
                    subject,
                    ok,
                    "dates.hour() needs a datetime or an ISO string",
                )?;
                Type::Int
            }
        })
    }
}

/// The type of a conditional expression whose branches have types `a` and `b`.
fn join(a: Type, b: Type) -> Option<Type> {
    let unwrap = |t: Type| match t {
        Type::Optional(inner) => (*inner, true),
        Type::None => (Type::None, true),
        t => (t, false),
    };
    let ((a, a_opt), (b, b_opt)) = (unwrap(a), unwrap(b));
    let joined = match (a, b) {
        (Type::None, t) | (t, Type::None) => t,
        (a, b) if a == b => a,
        (a, b) if numeric(&a) && numeric(&b) => Type::Number,
        (a, b) if text(&a) && text(&b) => Type::Str,
        _ => return None,
    };
    Some(if a_opt || b_opt {
        joined.optional()
    } else {
        joined
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::n0::diagnostics::{Code, Diagnostic, Span};
    use crate::n0::schema::Type;
    use std::collections::BTreeMap;

    use crate::n0::schema::from_schema;
    use crate::n0::syntax::{Limits, parse};
    use serde_json::json;

    fn scope() -> Scope {
        let fields = json!({
            "type": "object",
            "required": ["supplier", "items", "state", "from"],
            "properties": {
                "amount_cents": {"type": "integer"},
                "supplier": {"type": ["string", "null"]},
                "currency": {"type": "string"},
                "due_date": {"type": "string", "format": "date"},
                "ratio": {"type": "number"},
                "paid": {"type": "boolean"},
                "state": {"enum": ["up", "down"]},
                "from": {"type": "string"},
                "items": {"type": "array", "items": {
                    "type": "object",
                    "required": ["tax"],
                    "properties": {"tax": {"type": "string"}, "net": {"type": "integer"}}
                }},
                "event": {"type": "object", "properties": {"start": {"type": "string"}}},
            }
        });
        let tasks = json!({"type": "array", "items": {"type": "object", "required": ["late"],
        "properties": {"late": {"type": "boolean"}, "title": {"type": "string"}}}});
        let names = BTreeMap::from([
            ("fields".to_owned(), from_schema(&fields).unwrap()),
            ("tasks".to_owned(), from_schema(&tasks).unwrap()),
        ]);
        Scope::new(names).unwrap()
    }

    fn run(text: &str) -> Result<(), Diagnostic> {
        let expr = parse(text, &Limits::default()).unwrap_or_else(|d| panic!("{text}: {d}"));
        check_condition(&expr, &scope())
    }

    #[test]
    fn n0_guarded_optional() {
        for text in [
            "fields.amount_cents is not None and fields.amount_cents > 10000",
            "fields.supplier is None or fields.supplier.startswith('EDF')",
            "not fields.supplier is None and len(fields.supplier) > 0",
            "fields.event is not None and fields.event.start is not None \
            and dates.day(fields.event.start) == dates.day(now)",
            "fields.amount_cents > 0 if fields.amount_cents is not None else False",
            "False if fields.amount_cents is None else fields.amount_cents > 0",
            "(fields.ratio is not None and fields.paid is not None) and fields.ratio > 1 and fields.paid",
            "fields.currency is not None and fields.currency in ['EUR', 'CHF']",
            "fields['from'] == 'a@b' and fields.supplier is not None and 'x' in fields.supplier",
            "all(i.net is not None and i.net > 0 for i in fields.items)",
            "fields.amount_cents is not None",
        ] {
            run(text).unwrap_or_else(|d| panic!("{text}: {d}"));
        }
        for (text, read) in [
            ("fields.amount_cents > 10000", 0..19),
            (
                "fields.amount_cents > 0 and fields.amount_cents is not None",
                0..19,
            ),
            (
                "fields.amount_cents is not None or fields.amount_cents > 0",
                35..54,
            ),
            (
                "fields.amount_cents is None and fields.amount_cents > 0",
                32..51,
            ),
            (
                "fields.amount_cents > 0 if fields.amount_cents is None else True",
                0..19,
            ),
            ("fields.event.start is not None", 0..12),
            ("fields.supplier.lower() == 'x'", 0..15),
            ("fields.currency in ['EUR']", 0..15),
            ("all(i.net > 0 for i in fields.items)", 4..9),
            (
                "any(t.title is not None and any(t.title == 'x' for t in tasks) for t in tasks)",
                32..39,
            ),
            (
                "tasks[0].title is not None and tasks[-1].title == 'x'",
                31..46,
            ),
            (
                "(fields.amount_cents is not None or fields.paid is not None) \
                and fields.amount_cents > 0",
                65..84,
            ),
            (
                "not (fields.amount_cents is not None and fields.paid is not None) \
                and fields.amount_cents > 0",
                70..89,
            ),
            (
                "(fields.amount_cents is not None and tasks[0].late) or fields.amount_cents > 0",
                55..74,
            ),
            (
                "fields.paid is not None and (fields.supplier if fields.paid else 'x') == 'y'",
                28..69,
            ),
        ] {
            let diagnostic = run(text).expect_err(text);
            assert_eq!(diagnostic.code, Code::Unguarded, "{text}: {diagnostic}");
            assert_eq!(
                diagnostic.span,
                Span::new(read.start, read.end),
                "{text}: {diagnostic}"
            );
        }
    }

    #[test]
    fn n0_unknown_or_type_path() {
        for (text, code, message) in [
            ("field.paid", Code::UnknownName, "unknown name `field`"),
            ("dates", Code::Type, "`dates` is a module"),
            (
                "fields.amount is None",
                Code::UnknownField,
                "`fields` has no field `amount`",
            ),
            (
                "fields.items[0].vat == 'x'",
                Code::UnknownField,
                "`fields.items[0]` has no field `vat`",
            ),
            (
                "fields['from'] == 5",
                Code::Type,
                "cannot compare str with int",
            ),
            ("'5' > 3", Code::Type, "cannot compare str with int"),
            (
                "fields.state == 'dwon'",
                Code::Type,
                "\"dwon\" is not one of",
            ),
            (
                "fields.state in ['up', 'dwon']",
                Code::Type,
                "\"dwon\" is not one of",
            ),
            ("True < False", Code::Type, "cannot compare bool with bool"),
            (
                "1 + True > 0",
                Code::Type,
                "arithmetic needs numbers, not bool",
            ),
            ("'a' + 1 == 'a1'", Code::Type, "arithmetic needs numbers"),
            ("'a' - 'b' == 'a'", Code::Type, "arithmetic needs numbers"),
            ("not 1", Code::Type, "need a bool, not int"),
            (
                "len(fields.items)",
                Code::Type,
                "a condition must be a bool, not int",
            ),
            ("1 in [True]", Code::Type, "cannot compare int with bool"),
            (
                "fields.items[0] is fields.items[1]",
                Code::Type,
                "only compare with None",
            ),
            (
                "tasks['a'] is None",
                Code::Type,
                "a list index must be an int",
            ),
            (
                "fields[fields.currency] == 'x'",
                Code::Type,
                "string literal",
            ),
            (
                "fields['from'].x == 1",
                Code::Type,
                "only objects have field `x`",
            ),
            ("fields.supplier == None", Code::Type, "using `is None`"),
            (
                "str(fields.items[0].tax) == str(dates.day(now))",
                Code::Type,
                "str() of other values",
            ),
            (
                "dates.hour(dates.day(now)) > 3",
                Code::Type,
                "dates.hour() needs",
            ),
            (
                "now > '2026-12-08'",
                Code::Type,
                "cannot compare datetime with str",
            ),
            ("(1 if tasks else 'a') == 1", Code::Type, "need a bool"),
            ("(1 if True else 'a') == 1", Code::Type, "same type"),
            (
                "any(t for t in tasks)",
                Code::Type,
                "need a bool, not object",
            ),
            (
                "fields.paid in fields.items",
                Code::Unguarded,
                "may be None",
            ),
        ] {
            let diagnostic = run(text).expect_err(text);
            assert_eq!(diagnostic.code, code, "{text}: {diagnostic}");
            assert!(diagnostic.message.contains(message), "{text}: {diagnostic}");
            let span = diagnostic.span;
            assert!(
                text.get(span.start..span.end)
                    .is_some_and(|s| !s.is_empty()),
                "{text}"
            );
        }
        for (text, span) in [("'5' > 3", 0..7), ("fields['from'] == 5", 0..19)] {
            let diagnostic = run(text).unwrap_err();
            assert_eq!(diagnostic.span, Span::new(span.start, span.end), "{text}");
        }
        let mut positioned = run("fields.paid is not None and fields.amount > 1").unwrap_err();
        positioned.path = "steps[2].when".into();
        positioned.step_id = Some("check".into());
        assert_eq!(positioned.span, Span::new(28, 41));
        assert_eq!(positioned.path, "steps[2].when");
        for text in [
            "abs(-fields.ratio) <= 1 if fields.ratio is not None else True",
            "-7 // 2 == -4 and 7 / 2 > 3 and 2 * 3 % 4 == 2",
            "fields.state < 'm' and fields.state in 'updown' and fields.state == 'up'",
            "fields.state in ['up'] and fields.state != 'down'",
            "round(1) == int('1') and str(1) == '1' and fields['from'].upper().endswith('B')",
            "dates.days_between(now, fields.items[0].tax) <= 3 and dates.weekday(now) < 5",
            "any(not t.late for t in tasks) and tasks[-1].late",
            "(fields.supplier if fields.paid is not None else None) is None",
        ] {
            run(text).unwrap_or_else(|d| panic!("{text}: {d}"));
        }
    }

    #[test]
    fn n0_scope_refuses_reserved_names_and_types_results() {
        for name in RESERVED.iter().filter(|name| **name != "is_set") {
            let names = BTreeMap::from([((*name).to_owned(), Type::Int)]);
            assert_eq!(
                Scope::new(names).unwrap_err().code,
                Code::ReservedName,
                "{name}"
            );
        }
        let expr = parse(
            "fields.ratio if fields.ratio is not None else 1",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(check(&expr, &scope()).unwrap(), Type::Number);
        let expr = parse("fields.supplier", &Limits::default()).unwrap();
        assert_eq!(check(&expr, &scope()).unwrap(), Type::Str.optional());
    }
}
