use assistant_core::n0::syntax::{parse, Limits};
fn main() {
    let text = std::fs::read_to_string("/tmp/opencode/n0-parser-eval/conditions.txt").unwrap();
    let (mut ok, mut total) = (0, 0);
    for line in text.lines() {
        let (id, expr) = line.split_once('\t').unwrap();
        total += 1;
        match parse(expr, &Limits::default()) {
            Ok(_) => { ok += 1; println!("{id}\tACCEPT"); }
            Err(d) => println!("{id}\tREFUSE\t{d}"),
        }
    }
    println!("accepted {ok}/{total}");
}
