//! Measures how deep `IF(true, IF(true, … 1 …, 0), 0)` can nest on a thread of a given stack
//! size before overflowing (parse + compile + run), to size `parser::MAX_DEPTH`.
//! `cargo run --release --example depth -- <stack-bytes> <depth>` exits 0 on success.
use kn_formula::program::Program;
use kn_formula::{Env, FormulaEvaluator, NoFields, NoHost};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let stack: usize = args[1].parse().unwrap();
    let n: usize = args[2].parse().unwrap();
    let ok = std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || {
            let e = format!("{}1{}", "IF(true, ".repeat(n), ", 0)".repeat(n));
            let ast = kn_formula::parser::parse_with_limit(&e, u32::MAX).unwrap();
            let ev = FormulaEvaluator::default();
            let p: Program = ev.compile_ast(&ast).unwrap();
            ev.run(&p, &NoFields, &Env::epoch_utc(), &NoHost).is_ok()
        })
        .unwrap()
        .join()
        .unwrap_or(false);
    std::process::exit(if ok { 0 } else { 1 });
}
