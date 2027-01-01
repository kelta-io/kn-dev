//! `kn-chart`'s SVG paths as the steps of a page document (`report-render.v1` `path`): its moves,
//! lines and circle arcs, an arc as curves of a quarter turn at most.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use serde_json::{Value, json};

/// The steps of `path`; what is not understood ends it.
pub(crate) fn steps(path: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut at = (0.0, 0.0);
    let mut start = at;
    for (command, numbers) in commands(path) {
        match (command, numbers.as_slice()) {
            ('M', &[x, y]) => {
                at = (x, y);
                start = at;
                out.push(json!({"move": [x, y]}));
            }
            ('L', &[x, y]) => {
                at = (x, y);
                out.push(json!({"line": [x, y]}));
            }
            ('h', &[dx]) => {
                at.0 += dx;
                out.push(json!({"line": [at.0, at.1]}));
            }
            ('A', &[radius, _, _, large, sweep, x, y]) => {
                arc(&mut out, at, (x, y), radius, large != 0.0, sweep != 0.0);
                at = (x, y);
            }
            ('Z', &[]) => {
                at = start;
                out.push(json!("close"));
            }
            _ => break,
        }
    }
    out
}

/// Each command letter with its numbers.
fn commands(path: &str) -> impl Iterator<Item = (char, Vec<f64>)> {
    let letters = path.char_indices().filter(|(_, c)| c.is_ascii_alphabetic());
    letters.map(|(at, letter)| {
        let rest = &path[at + 1..];
        let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let numbers = rest[..end].split([',', ' ']).filter_map(|n| n.parse().ok());
        (letter, numbers.collect())
    })
}

/// A circle's arc, by the SVG specification's endpoint rule.
fn arc(out: &mut Vec<Value>, from: (f64, f64), to: (f64, f64), radius: f64, large: bool, sweep: bool) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let half = dx.hypot(dy) / 2.0;
    if half == 0.0 || radius <= 0.0 {
        return;
    }
    let radius = radius.max(half);
    let away = (radius * radius - half * half).max(0.0).sqrt() / (2.0 * half);
    let side = if large == sweep { -1.0 } else { 1.0 };
    let middle = (
        (from.0 + to.0) / 2.0 - side * away * dy,
        (from.1 + to.1) / 2.0 + side * away * dx,
    );
    let first = (from.1 - middle.1).atan2(from.0 - middle.0);
    let mut turn = (to.1 - middle.1).atan2(to.0 - middle.0) - first;
    if sweep && turn <= 0.0 {
        turn += TAU;
    } else if !sweep && turn >= 0.0 {
        turn -= TAU;
    }
    // Half a circle has two answers; the sweep has chosen one.
    debug_assert!(turn.abs() <= TAU + 1e-9 && (large || turn.abs() <= PI + 1e-6));
    let parts = (turn.abs() / FRAC_PI_2 - 1e-9).ceil().max(1.0);
    let step = turn / parts;
    let pull = 4.0 / 3.0 * (step / 4.0).tan() * radius;
    for part in 0..parts as usize {
        let (a, b) = (first + step * part as f64, first + step * (part as f64 + 1.0));
        let on = |angle: f64| (middle.0 + radius * angle.cos(), middle.1 + radius * angle.sin());
        let (p, q) = (on(a), on(b));
        out.push(json!({"cubic": [
            p.0 - pull * a.sin(), p.1 + pull * a.cos(), q.0 + pull * b.sin(), q.1 - pull * b.cos(), q.0, q.1]}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_part_is_curves_that_end_where_the_arc_ends() {
        // Three quarters of a circle of radius 10 around (20, 20), clockwise from the top.
        let steps = steps("M20,10A10,10 0 1 1 10,20L20,20Z");
        assert_eq!(steps.len(), 1 + 3 + 1 + 1, "{steps:?}");
        for (step, end) in steps[1..4].iter().zip([(30.0, 20.0), (20.0, 30.0), (10.0, 20.0)]) {
            let got = &step["cubic"];
            assert!((got[4].as_f64().unwrap() - end.0).abs() < 1e-9, "{step}");
            assert!((got[5].as_f64().unwrap() - end.1).abs() < 1e-9, "{step}");
        }
        assert_eq!(steps[5], "close");
    }

    #[test]
    fn a_point_alone_is_a_line_of_no_length() {
        assert_eq!(
            steps("M4,5h0"),
            [json!({"move": [4.0, 5.0]}), json!({"line": [4.0, 5.0]})]
        );
    }
}
