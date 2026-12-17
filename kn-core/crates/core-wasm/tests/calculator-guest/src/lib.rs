//! The calculator probe. The subject's `mode` picks a behavior; with none it sums the amounts of
//! `inputs.lines` (decimals as strings, two places) and answers one `statement` row and a trace.
//! No JSON library: the input is read for the few members the probe needs.

wit_bindgen::generate!({
    world: "calculation",
    path: "../../wit/kn-extension",
});

use std::hint::black_box;

use exports::kn::extension::calculator::{CalculationVerdict, Guest, Refusal};
use kn::extension::log::{self, Level};

struct Probe;

/// The text of the string member `"name":"…"` that follows `from`, without escapes.
fn member<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("\"{name}\":\"");
    let at = text.find(&key)? + key.len();
    let rest = &text[at..];
    Some(&rest[..rest.find('"')?])
}

/// `12.50` as 1250 hundredths; `None` for another shape.
fn cents(text: &str) -> Option<i64> {
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let negative = whole.starts_with('-');
    let whole: i64 = whole.trim_start_matches('-').parse().ok()?;
    let part = format!("{part:0<2}");
    let part: i64 = part.get(..2)?.parse().ok()?;
    let value = whole * 100 + part;
    Some(if negative { -value } else { value })
}

fn amounts(input: &str) -> Vec<i64> {
    let mut found = Vec::new();
    let mut rest = input;
    while let Some(at) = rest.find("\"amount\":\"") {
        rest = &rest[at + 10..];
        if let Some(end) = rest.find('"') {
            if let Some(value) = cents(&rest[..end]) {
                found.push(value);
            }
            rest = &rest[end..];
        }
    }
    found
}

fn two_places(value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let value = value.abs();
    format!("{sign}{}.{:02}", value / 100, value % 100)
}

#[inline(never)]
fn spin(rounds: u64) -> u64 {
    let mut x = 1u64;
    for i in 0..rounds {
        x = black_box(x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(i));
    }
    x
}

impl Guest for Probe {
    fn calculate(input: String) -> CalculationVerdict {
        #[cfg(feature = "clock")]
        {
            let _ = std::time::SystemTime::now();
        }
        log::write(Level::Info, "calculating");
        let subject_mode = member(&input, "mode").unwrap_or("sum");
        match subject_mode {
            "refuse" => CalculationVerdict::Refused(Refusal {
                code: "NOT_ELIGIBLE".to_owned(),
                cause: "the subject is not eligible".to_owned(),
            }),
            "loop" => {
                let x = spin(u64::MAX);
                CalculationVerdict::Ok(format!("{{\"outputs\":{{}},\"trace\":{x}}}"))
            }
            "trap" => panic!("probe trap"),
            "float" => CalculationVerdict::Ok(
                "{\"outputs\":{\"statement\":[{\"total\":1.5,\"count\":1}]}}".to_owned(),
            ),
            "sets-run" => CalculationVerdict::Ok(
                "{\"outputs\":{\"statement\":[{\"total\":\"1.00\",\"count\":1,\"run\":\"x\"}]}}".to_owned(),
            ),
            "unknown-output" => CalculationVerdict::Ok(
                "{\"outputs\":{\"other\":[{\"total\":\"1.00\"}]}}".to_owned(),
            ),
            "bad-code" => CalculationVerdict::Refused(Refusal {
                code: "lower".to_owned(),
                cause: "a code that breaks the protocol".to_owned(),
            }),
            "big" => CalculationVerdict::Ok(format!(
                "{{\"outputs\":{{}},\"trace\":\"{}\"}}",
                "x".repeat(100_000)
            )),
            _ => {
                let lines = amounts(&input);
                let total: i64 = lines.iter().sum();
                let statement = format!(
                    "{{\"total\":\"{}\",\"count\":{}}}",
                    two_places(total),
                    lines.len()
                );
                let rate = member(&input, "rate").unwrap_or("none");
                CalculationVerdict::Ok(format!(
                    "{{\"outputs\":{{\"statement\":[{statement}]}},\"trace\":{{\"sum\":\"{}\",\"rate\":\"{rate}\"}}}}",
                    two_places(total)
                ))
            }
        }
    }
}

export!(Probe);
