fn main() {
    let text = std::fs::read_to_string("/tmp/opencode/n0-parser-eval/conditions.txt").unwrap();
    let mut extra: Vec<(String, String)> = text
        .lines()
        .map(|l| { let (a, b) = l.split_once('\t').unwrap(); (a.to_owned(), b.to_owned()) })
        .collect();
    for (id, e) in [("X1", "x = 1"), ("X2", "lambda x: x"), ("X3", "a; b"), ("X4", " a"), ("X5", "a\n"), ("X6", "[t for t in xs]"), ("X7", "-7 // 2"), ("X8", "2 ** 10")] {
        extra.push((id.into(), e.into()));
    }
    let mut ok = 0;
    for (id, expr) in &extra {
        match ruff_python_parser::parse_expression(expr) {
            Ok(p) => {
                ok += 1;
                let dbg = format!("{:?}", p.expr());
                println!("{id}\tPARSED\t{}", &dbg[..dbg.find('(').unwrap_or(dbg.len())]);
            }
            Err(e) => println!("{id}\tERROR\t{e}"),
        }
    }
    println!("parsed {ok}/{}", extra.len());
}
