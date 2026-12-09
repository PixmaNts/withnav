//! Prints the N0 tree of each input line as an S-expression, or REFUSE with the code.
use assistant_core::n0::syntax::{parse, Expr, Kind, Limits};
fn dump(e: &Expr) -> String {
    let d = |x: &Expr| dump(x);
    match &e.kind {
        Kind::None => "None".into(),
        Kind::Bool(b) => (if *b { "True" } else { "False" }).into(),
        Kind::Int(n) => n.to_string(),
        Kind::Str(s) => serde_json::to_string(s).unwrap(),
        Kind::Name(n) => format!("(name {n})"),
        Kind::Attribute(o, a) => format!("(attr {} {a})", d(o)),
        Kind::Index(o, i) => format!("(index {} {})", d(o), d(i)),
        Kind::Neg(x) => format!("(neg {})", d(x)),
        Kind::Not(x) => format!("(not {})", d(x)),
        Kind::Binary(op, a, b) => format!("({op:?} {} {})", d(a), d(b)),
        Kind::Logic(op, a, b) => format!("({op:?} {} {})", d(a), d(b)),
        Kind::Compare(f, rest) => {
            let mut s = format!("(cmp {}", d(f));
            for (op, x) in rest { s += &format!(" {op:?} {}", d(x)); }
            s + ")"
        }
        Kind::IfElse { test, body, orelse } => format!("(if {} {} {})", d(test), d(body), d(orelse)),
        Kind::Call { function, receiver, args } => {
            let mut s = format!("(call {function:?}");
            for x in receiver.iter().map(|r| &**r).chain(args) { s += &format!(" {}", d(x)); }
            s + ")"
        }
        Kind::Quantifier { all, element, var, iter } => {
            format!("({} {} {var} {})", if *all { "all" } else { "any" }, d(element), d(iter))
        }
        Kind::List(items) => {
            let mut s = "(list".to_owned();
            for x in items { s += &format!(" {}", d(x)); }
            s + ")"
        }
    }
}
fn main() {
    let text = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    for line in text.lines() {
        let expr: String = serde_json::from_str(line).unwrap();
        match parse(&expr, &Limits::default()) {
            Ok(e) => println!("ACCEPT\t{}", dump(&e)),
            Err(d) => println!("REFUSE\t{}", d.code.as_str()),
        }
    }
}
