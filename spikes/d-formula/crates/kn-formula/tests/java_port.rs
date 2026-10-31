//! Hand port of the Java reference `FormulaEvaluatorTest` (runtime-core, ef881096): same
//! nesting, same names, same inputs and assertions. Java `Map.of("Amount", 100.0)` doubles are
//! decimals here.

use std::collections::HashMap;

use kn_formula::{Env, ErrorKind, FormulaEvaluator, NoHost, Value};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

fn evaluator() -> FormulaEvaluator {
    FormulaEvaluator::default()
}

fn ctx(pairs: &[(&str, Value)]) -> HashMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

fn d(s: &str) -> Value {
    Value::Number(s.parse::<Decimal>().unwrap())
}

fn s(x: &str) -> Value {
    Value::text(x)
}

fn b(x: bool) -> Value {
    Value::Bool(x)
}

fn env() -> Env {
    Env::epoch_utc()
}

fn eval(
    ev: &FormulaEvaluator,
    expr: &str,
    c: &HashMap<String, Value>,
) -> kn_formula::Result<Value> {
    ev.evaluate(expr, c, &env(), &NoHost)
}

fn eval_bool(ev: &FormulaEvaluator, expr: &str, c: &HashMap<String, Value>) -> bool {
    ev.evaluate_boolean(expr, c, &env(), &NoHost).unwrap()
}

fn as_f64(v: kn_formula::Result<Value>) -> f64 {
    match v.unwrap() {
        Value::Number(n) => n.to_f64().unwrap(),
        other => panic!("expected Number, got {other:?}"),
    }
}

fn assert_close(expected: f64, actual: f64) {
    assert!(
        (expected - actual).abs() <= 0.001,
        "expected {expected}, got {actual}"
    );
}

fn as_text(v: kn_formula::Result<Value>) -> String {
    match v.unwrap() {
        Value::Text(t) => t.to_string(),
        other => panic!("expected Text, got {other:?}"),
    }
}

mod arithmetic {
    use super::*;

    #[test]
    fn simple_addition() {
        let r = eval(
            &evaluator(),
            "Amount + Tax",
            &ctx(&[("Amount", d("100.0")), ("Tax", d("8.5"))]),
        );
        assert_close(108.5, as_f64(r));
    }

    #[test]
    fn multiplication() {
        let r = eval(
            &evaluator(),
            "Amount * Quantity",
            &ctx(&[("Amount", d("25.0")), ("Quantity", d("4"))]),
        );
        assert_close(100.0, as_f64(r));
    }

    #[test]
    fn division_by_zero_throws() {
        let r = eval(
            &evaluator(),
            "Amount / Zero",
            &ctx(&[("Amount", d("100.0")), ("Zero", d("0"))]),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::DivisionByZero);
    }

    #[test]
    fn operator_precedence() {
        assert_close(14.0, as_f64(eval(&evaluator(), "2 + 3 * 4", &ctx(&[]))));
    }

    #[test]
    fn parentheses() {
        assert_close(20.0, as_f64(eval(&evaluator(), "(2 + 3) * 4", &ctx(&[]))));
    }
}

mod comparison {
    use super::*;

    #[test]
    fn greater_than() {
        assert!(eval_bool(
            &evaluator(),
            "Amount > 0",
            &ctx(&[("Amount", d("50.0"))])
        ));
    }

    #[test]
    fn equality() {
        assert!(eval_bool(
            &evaluator(),
            "Stage = 'Closed Won'",
            &ctx(&[("Stage", s("Closed Won"))])
        ));
    }

    #[test]
    fn not_equal() {
        assert!(eval_bool(
            &evaluator(),
            "Status != 'Draft'",
            &ctx(&[("Status", s("Active"))])
        ));
    }
}

mod logical_operators {
    use super::*;

    #[test]
    fn and_operator() {
        assert!(eval_bool(
            &evaluator(),
            "Amount > 0 && Active = true",
            &ctx(&[("Amount", d("100.0")), ("Active", b(true))])
        ));
    }

    #[test]
    fn or_operator() {
        assert!(eval_bool(
            &evaluator(),
            "Amount > 100 || Priority = 'High'",
            &ctx(&[("Amount", d("50.0")), ("Priority", s("High"))])
        ));
    }

    #[test]
    fn or_keyword() {
        let ev = evaluator();
        assert!(eval_bool(
            &ev,
            "year < 1888 OR year > 2031",
            &ctx(&[("year", d("1500"))])
        ));
        assert!(eval_bool(
            &ev,
            "year < 1888 OR year > 2031",
            &ctx(&[("year", d("3000"))])
        ));
        assert!(!eval_bool(
            &ev,
            "year < 1888 OR year > 2031",
            &ctx(&[("year", d("2000"))])
        ));
    }

    #[test]
    fn and_keyword() {
        let ev = evaluator();
        assert!(eval_bool(
            &ev,
            "Amount > 0 AND Active = true",
            &ctx(&[("Amount", d("100.0")), ("Active", b(true))])
        ));
        assert!(!eval_bool(
            &ev,
            "Amount > 0 AND Active = true",
            &ctx(&[("Amount", d("100.0")), ("Active", b(false))])
        ));
    }

    #[test]
    fn not_keyword() {
        let ev = evaluator();
        assert!(eval_bool(&ev, "NOT Active", &ctx(&[("Active", b(false))])));
        assert!(!eval_bool(
            &ev,
            "NOT (year < 1888 OR year > 2031)",
            &ctx(&[("year", d("1500"))])
        ));
    }

    #[test]
    fn keywords_are_case_insensitive() {
        let ev = evaluator();
        assert!(eval_bool(
            &ev,
            "x > 0 or y > 0",
            &ctx(&[("x", d("1")), ("y", d("0"))])
        ));
        assert!(eval_bool(
            &ev,
            "x > 0 And y > 0",
            &ctx(&[("x", d("1")), ("y", d("1"))])
        ));
    }

    #[test]
    fn identifiers_starting_with_keyword_prefixes_are_not_consumed() {
        let ev = evaluator();
        assert!(eval_bool(
            &ev,
            "orderTotal > 0",
            &ctx(&[("orderTotal", d("50.0"))])
        ));
        assert!(eval_bool(&ev, "ISBLANK(notes)", &ctx(&[])));
        assert!(eval_bool(
            &ev,
            "andrew = 'Andrew'",
            &ctx(&[("andrew", s("Andrew"))])
        ));
    }
}

mod functions {
    use super::*;

    #[test]
    fn if_function() {
        let r = eval(
            &evaluator(),
            "IF(Amount > 100, 'Large', 'Small')",
            &ctx(&[("Amount", d("200.0"))]),
        );
        assert_eq!("Large", as_text(r));
    }

    #[test]
    fn is_blank_function() {
        assert!(eval_bool(&evaluator(), "ISBLANK(Email)", &ctx(&[])));
    }

    #[test]
    fn blank_value_function() {
        let r = eval(
            &evaluator(),
            "BLANKVALUE(Email, 'none@example.com')",
            &ctx(&[]),
        );
        assert_eq!("none@example.com", as_text(r));
    }

    #[test]
    fn len_function() {
        let r = eval(&evaluator(), "LEN(Name)", &ctx(&[("Name", s("Hello"))]));
        assert_eq!(5, as_f64(r) as i64);
    }

    #[test]
    fn contains_function() {
        assert!(eval_bool(
            &evaluator(),
            "CONTAINS(Name, 'World')",
            &ctx(&[("Name", s("Hello World"))])
        ));
    }

    #[test]
    fn upper_function() {
        assert_eq!(
            "HELLO",
            as_text(eval(
                &evaluator(),
                "UPPER(Name)",
                &ctx(&[("Name", s("hello"))])
            ))
        );
    }

    #[test]
    #[allow(clippy::approx_constant)] // the Java test's literal, not π
    fn round_function() {
        assert_close(
            3.14,
            as_f64(eval(&evaluator(), "ROUND(3.14159, 2)", &ctx(&[]))),
        );
    }

    #[test]
    fn abs_function() {
        assert_close(42.0, as_f64(eval(&evaluator(), "ABS(-42)", &ctx(&[]))));
    }

    #[test]
    fn nested_functions() {
        let r = eval(
            &evaluator(),
            "IF(ISBLANK(Email), 'No Email', Email)",
            &ctx(&[("Email", s("test@example.com"))]),
        );
        assert_eq!("test@example.com", as_text(r));
    }

    #[test]
    fn and_function() {
        assert!(eval_bool(
            &evaluator(),
            "AND(Amount > 0, Active = true)",
            &ctx(&[("Amount", d("100.0")), ("Active", b(true))])
        ));
    }
}

mod validation {
    use super::*;

    #[test]
    fn emptry_expression_throws() {
        assert_eq!(
            evaluator().validate("").unwrap_err().kind,
            ErrorKind::Syntax
        );
    }

    #[test]
    fn invalid_syntax_throws() {
        assert_eq!(
            evaluator().validate("Amount +").unwrap_err().kind,
            ErrorKind::Syntax
        );
    }

    #[test]
    fn valid_expression_passes() {
        assert!(evaluator().validate("Amount * Quantity + Tax").is_ok());
    }

    #[test]
    fn unknown_function_throws() {
        let r = eval(&evaluator(), "UNKNOWN_FUNC(1)", &ctx(&[]));
        assert_eq!(r.unwrap_err().kind, ErrorKind::UnknownFunction);
    }
}

mod compilation_cache {
    use super::*;

    fn a_tax(a: &str, t: &str) -> HashMap<String, Value> {
        ctx(&[("Amount", d(a)), ("Tax", d(t))])
    }

    #[test]
    fn should_cache_parsed_expression() {
        let ev = evaluator();
        eval(&ev, "Amount + Tax", &a_tax("100.0", "8.5")).unwrap();
        assert_eq!(1, ev.cache_size());
        eval(&ev, "Amount + Tax", &a_tax("200.0", "10.0")).unwrap();
        assert_eq!(1, ev.cache_size());
    }

    #[test]
    fn should_cache_different_expressions() {
        let ev = evaluator();
        eval(&ev, "Amount + Tax", &a_tax("100.0", "8.5")).unwrap();
        eval(
            &ev,
            "Amount * Quantity",
            &ctx(&[("Amount", d("25.0")), ("Quantity", d("4"))]),
        )
        .unwrap();
        assert_eq!(2, ev.cache_size());
    }

    #[test]
    fn should_return_correct_result_from_cache() {
        let ev = evaluator();
        assert_close(
            108.5,
            as_f64(eval(&ev, "Amount + Tax", &a_tax("100.0", "8.5"))),
        );
        assert_close(
            220.0,
            as_f64(eval(&ev, "Amount + Tax", &a_tax("200.0", "20.0"))),
        );
    }

    #[test]
    fn should_evict_specific_expression() {
        let ev = evaluator();
        eval(&ev, "Amount + Tax", &a_tax("100.0", "8.5")).unwrap();
        eval(
            &ev,
            "Amount * Quantity",
            &ctx(&[("Amount", d("25.0")), ("Quantity", d("4"))]),
        )
        .unwrap();
        assert_eq!(2, ev.cache_size());
        ev.evict("Amount + Tax");
        assert_eq!(1, ev.cache_size());
    }

    #[test]
    fn should_clear_all_cached_expressions() {
        let ev = evaluator();
        eval(&ev, "Amount + Tax", &a_tax("100.0", "8.5")).unwrap();
        eval(
            &ev,
            "Amount * Quantity",
            &ctx(&[("Amount", d("25.0")), ("Quantity", d("4"))]),
        )
        .unwrap();
        assert_eq!(2, ev.cache_size());
        ev.clear_cache();
        assert_eq!(0, ev.cache_size());
    }

    #[test]
    fn should_respect_max_cache_size() {
        let small = FormulaEvaluator::new(3);
        eval(&small, "1 + 1", &ctx(&[])).unwrap();
        eval(&small, "2 + 2", &ctx(&[])).unwrap();
        eval(&small, "3 + 3", &ctx(&[])).unwrap();
        assert_eq!(3, small.cache_size());
        eval(&small, "4 + 4", &ctx(&[])).unwrap();
        assert_eq!(1, small.cache_size());
    }

    #[test]
    fn should_start_with_empty_cache() {
        assert_eq!(0, evaluator().cache_size());
    }

    #[test]
    fn evict_non_existent_expression_should_not_throw() {
        evaluator().evict("nonexistent");
    }
}
