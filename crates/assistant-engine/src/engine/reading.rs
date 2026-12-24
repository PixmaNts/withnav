//! Expressions of a workflow as words, for the sentence that says what it does. The exact
//! expression stays in the definition the card folds; here « 'Arroser les plantes' », quotes
//! included, was read by the owner as a fault of Bosco (2026-12-23).

use assistant_core::n0::syntax::{self, BinOp, CmpOp, Expr, Function, Kind, Logic};
use serde_json::Value;

/// « text », on one line, with quotation marks inside it that cannot be taken for the outer ones.
pub(crate) fn quoted(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text
        .replace("« ", "“")
        .replace(" »", "”")
        .replace('«', "“")
        .replace('»', "”");
    format!("« {text} »")
}

/// `text` cut to `most` characters, marked when it is.
pub(super) fn clip(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let cut: String = text.chars().take(most).collect();
    format!("{}…", cut.trim_end())
}

/// « a, b et c », with `last` before the last one.
pub(super) fn names(names: &[String], last: &str) -> String {
    match names {
        [] => "aucun".into(),
        [one] => one.clone(),
        [first @ .., end] => format!("{} {last} {end}", first.join(", ")),
    }
}

fn parsed(expression: &Value) -> Option<Expr> {
    syntax::parse(expression.as_str()?, &syntax::CEILING).ok()
}

/// What stands for a value no short reading gives truly.
const CALCULATED: &str = "une valeur calculée";

/// The values an expression reads, each named by its last word (`event.payload.amount` is
/// « amount »), or by its whole path when two of them would read the same.
struct Names(Vec<(String, String)>);

impl Names {
    fn of(expr: &Expr) -> Self {
        let mut found = Vec::new();
        let mut pending = vec![expr];
        while let Some(expr) = pending.pop() {
            match path(expr) {
                Some(named) => found.push(named),
                None => pending.extend(expr.children()),
            }
        }
        Self(found)
    }

    fn name(&self, expr: &Expr) -> Option<String> {
        let (whole, last) = path(expr)?;
        let shared = self
            .0
            .iter()
            .any(|(other, name)| *name == last && *other != whole);
        Some(if shared { whole } else { last })
    }
}

/// The whole path of a value read as it is, and its last name; nothing for a calculation.
fn path(expr: &Expr) -> Option<(String, String)> {
    match &expr.kind {
        Kind::Name(name) => Some((name.clone(), name.clone())),
        Kind::Attribute(from, name) => Some((format!("{}.{name}", path(from)?.0), name.clone())),
        Kind::Index(from, key) => match &key.kind {
            Kind::Str(name) => Some((format!("{}.{name}", path(from)?.0), name.clone())),
            Kind::Int(place) => {
                let whole = format!("{}[{place}]", path(from)?.0);
                Some((whole.clone(), whole))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The list an expression gives, by its last name: « cars » for `tri.cars`.
pub(super) fn list(expression: &Value) -> String {
    let name = parsed(expression).and_then(|expr| Names::of(&expr).name(&expr));
    quoted(name.as_deref().unwrap_or(CALCULATED))
}

/// A task's title as it will read, each part known only when the workflow runs in brackets:
/// `'Payer ' + event.payload.supplier` is « Payer [supplier] ».
pub(super) fn title(expression: &Value) -> String {
    let read = parsed(expression).map_or_else(
        || format!("[{CALCULATED}]"),
        |expr| filled(&expr, &Names::of(&expr)),
    );
    quoted(&read)
}

/// A title is a text, so `+` joins its parts; inside `str(…)` it adds numbers, which are never
/// worked out here.
fn filled(expr: &Expr, names: &Names) -> String {
    let shown = match &expr.kind {
        Kind::Str(text) => return text.clone(),
        Kind::Binary(BinOp::Add, left, right) => {
            return filled(left, names) + &filled(right, names);
        }
        Kind::Call {
            function: Function::Str,
            args,
            ..
        } => match args.as_slice() {
            [
                Expr {
                    kind: Kind::Int(number),
                    ..
                },
            ] => return number.to_string(),
            [arg] => names.name(arg),
            _ => None,
        },
        _ => names.name(expr),
    };
    format!("[{}]", shown.unwrap_or_else(|| CALCULATED.into()))
}

/// The value `expression` writes, when it is always the same one.
pub(super) fn literal(expression: &Value) -> Option<String> {
    constant(&parsed(expression)?)
}

/// The text `expression` always gives, letter for letter.
pub(super) fn text_of(expression: &Value) -> Option<String> {
    match parsed(expression)?.kind {
        Kind::Str(text) => Some(text),
        _ => None,
    }
}

/// A value written as such, never like the name of another: a text stands in quotation marks.
fn constant(expr: &Expr) -> Option<String> {
    match &expr.kind {
        Kind::Str(text) if text.trim().is_empty() => Some("un texte vide".into()),
        Kind::Str(text) => Some(quoted(&clip(text, 80))),
        Kind::Int(number) => Some(number.to_string()),
        Kind::Bool(true) => Some("vrai".into()),
        Kind::Bool(false) => Some("faux".into()),
        Kind::Neg(inner) => match inner.kind {
            Kind::Int(number) => Some(format!("-{number}")),
            _ => None,
        },
        _ => None,
    }
}

/// A condition as « si montant > 100 »; one that has no short reading is only said to exist.
pub(super) fn condition(expression: &Value) -> String {
    parsed(expression)
        .and_then(|expr| holds(&expr, &Names::of(&expr)))
        .map_or_else(
            || "si une condition est remplie".into(),
            |text| format!("si {text}"),
        )
}

fn holds(expr: &Expr, names: &Names) -> Option<String> {
    let term = |expr: &Expr| match expr.kind {
        Kind::None => Some("absent".to_owned()),
        _ => names.name(expr).or_else(|| constant(expr)),
    };
    match &expr.kind {
        Kind::Logic(logic, left, right) => {
            let word = match logic {
                Logic::And => "et",
                Logic::Or => "ou",
            };
            // Mixed, « a et b ou c » could be read either way.
            let mixed = [left, right]
                .iter()
                .any(|side| matches!(&side.kind, Kind::Logic(inner, _, _) if inner != logic));
            if mixed {
                return None;
            }
            Some(format!(
                "{} {word} {}",
                holds(left, names)?,
                holds(right, names)?
            ))
        }
        Kind::Compare(first, rest) => {
            let [(operator, second)] = rest.as_slice() else {
                return None;
            };
            let (left, right) = (term(first)?, term(second)?);
            Some(match operator {
                CmpOp::In => format!("{right} contient {left}"),
                CmpOp::NotIn => format!("{right} ne contient pas {left}"),
                CmpOp::Eq | CmpOp::Is => format!("{left} est {right}"),
                CmpOp::NotEq | CmpOp::IsNot => format!("{left} n’est pas {right}"),
                CmpOp::Lt => format!("{left} < {right}"),
                CmpOp::LtE => format!("{left} ≤ {right}"),
                CmpOp::Gt => format!("{left} > {right}"),
                CmpOp::GtE => format!("{left} ≥ {right}"),
            })
        }
        Kind::Not(inner) => Some(format!("{} est faux", names.name(inner)?)),
        _ => Some(format!("{} est vrai", names.name(expr)?)),
    }
}

/// « 1 jour, 1 heure et 30 minutes ».
pub(super) fn minutes(total: u64) -> String {
    let parts: Vec<String> = [
        (total / 1440, "jour"),
        (total % 1440 / 60, "heure"),
        (total % 60, "minute"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, unit)| format!("{count} {unit}{}", if count > 1 { "s" } else { "" }))
    .collect();
    names(&parts, "et")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_title_reads_as_it_will_be_written_or_says_it_is_calculated() {
        for (expression, wanted) in [
            ("'Arroser les plantes'", "« Arroser les plantes »"),
            ("'Payer ' + event.payload.supplier", "« Payer [supplier] »"),
            (
                "'Il reste ' + str(shape.count) + ' jours'",
                "« Il reste [count] jours »",
            ),
            ("event.payload['objet']", "« [objet] »"),
            ("'Relire « Ubik »'", "« Relire “Ubik” »"),
            // « 102 » was shown for the first one on 2026-12-23.
            ("str(10 + 2)", "« [une valeur calculée] »"),
            ("'n° ' + str(a.x + b.x)", "« n° [une valeur calculée] »"),
            ("str(len(e.items))", "« [une valeur calculée] »"),
            ("e.name.lower()", "« [une valeur calculée] »"),
            ("'a' if e.x else 'b'", "« [une valeur calculée] »"),
            ("e.items[0]", "« [e.items[0]] »"),
            ("e.items[e.n]", "« [une valeur calculée] »"),
            // Two values of one name are told apart by their paths.
            (
                "e.start.name + ' à ' + e.end.name",
                "« [e.start.name] à [e.end.name] »",
            ),
            ("e.x.name + ' ' + e.x.name", "« [name] [name] »"),
            ("not an expression", "« [une valeur calculée] »"),
        ] {
            assert_eq!(title(&json!(expression)), wanted, "{expression}");
        }
    }

    #[test]
    fn a_condition_reads_as_words_or_only_as_a_condition() {
        const UNSAID: &str = "si une condition est remplie";
        for (expression, wanted) in [
            ("event.payload.amount > 100", "si amount > 100"),
            ("event.payload.amount > -1", "si amount > -1"),
            (
                "'urgent' in event.payload.text",
                "si text contient « urgent »",
            ),
            (
                "a.kind == 'mail' and b.ok",
                "si kind est « mail » et ok est vrai",
            ),
            ("a.kind is None", "si kind est absent"),
            ("a.kind == ''", "si kind est un texte vide"),
            ("not known.seen", "si seen est faux"),
            // A value and a name are never written alike.
            ("a.kind == 'amount'", "si kind est « amount »"),
            ("a.amount > b.amount", "si a.amount > b.amount"),
            ("a.x and b.x", "si a.x est vrai et b.x est vrai"),
            ("a.x and b.y or c.z", UNSAID),
            ("1 < a.x < 5", UNSAID),
            ("a.x + 1 > 5", UNSAID),
            ("-a.x > 5", UNSAID),
            ("int(a.x) > 5", UNSAID),
            ("a.x.lower() == 'oui'", UNSAID),
            ("len(a.x) > 5", UNSAID),
            ("a.x in [1, 2]", UNSAID),
        ] {
            assert_eq!(condition(&json!(expression)), wanted, "{expression}");
        }
    }

    #[test]
    fn an_output_is_told_only_when_it_is_always_the_same() {
        for (expression, wanted) in [
            ("'oui'", Some("« oui »")),
            ("True", Some("vrai")),
            ("-3", Some("-3")),
            ("1 + 2", None),
            ("-a.x", None),
            ("str(3)", None),
            ("a.x", None),
        ] {
            assert_eq!(
                literal(&json!(expression)).as_deref(),
                wanted,
                "{expression}"
            );
        }
    }
}
