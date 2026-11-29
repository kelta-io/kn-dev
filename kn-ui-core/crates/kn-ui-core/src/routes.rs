//! `UiCore::match_route` (kn-dev spec p2/46 R36, p8/02 R50): a web path to `{route, params}` by the
//! manifest's route table, with kn-shell's router rules, so no path rule exists twice. The vectors
//! are kn-protocol `ui/conformance/routes/match.json`, which kn-shell's `match.test.ts` runs
//! through React Router too.
//!
//! The rules (React Router's, for the paths `ui-routes` allows: `/`, or segments that are each a
//! literal or a `:parameter`):
//!
//! - the path is the workspace's: the basename `/{slug}` (compared case-insensitively, as
//!   `stripBasename` does) and then the route path; a query or fragment is dropped; trailing
//!   slashes are ignored, an empty segment inside the path matches nothing;
//! - every segment is percent-decoded first (`decodePath`); when one does not decode, the whole
//!   path is kept as it came;
//! - literal segments compare ASCII case-insensitively (React Router's default);
//! - a `:parameter` takes one non-empty segment;
//! - of several matches the highest score wins (React Router's `computeScore`: one per segment,
//!   10 more per literal, 3 more per parameter, 2 more for the index `/`), the first in the
//!   manifest on a tie;
//! - no match is `notFound`.

use serde_json::{Map, Value};

use crate::json::{object, str_of};

const STATIC: i64 = 10;
const DYNAMIC: i64 = 3;
const INDEX: i64 = 2;

/// A route pattern's segments (`ui-routes` paths have no empty one).
fn segments(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// The location's segments after the basename, decoded; `None` when it is outside the basename.
fn location(path: &str, slug: &str) -> Option<Vec<String>> {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let rest = if slug.is_empty() {
        path
    } else {
        let base = 1 + slug.len();
        let head = path.get(..base)?;
        if !(head.starts_with('/') && head[1..].eq_ignore_ascii_case(slug)) {
            return None;
        }
        let tail = &path[base..];
        if !(tail.is_empty() || tail.starts_with('/')) {
            return None;
        }
        tail
    };
    let rest = match rest.strip_prefix('/') {
        Some(rest) => rest,
        None if rest.is_empty() => rest,
        None => return None,
    };
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() {
        return Some(Vec::new());
    }
    let raw: Vec<&str> = rest.split('/').collect();
    let decoded: Option<Vec<String>> = raw.iter().map(|segment| decode(segment)).collect();
    Some(decoded.unwrap_or_else(|| raw.iter().map(|segment| (*segment).to_owned()).collect()))
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `decodeURIComponent`, or `None` for a bad escape or bytes that are not UTF-8.
fn decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            out.push(high << 4 | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn score(pattern: &[&str]) -> i64 {
    if pattern.is_empty() {
        return 1 + INDEX;
    }
    pattern.iter().fold(pattern.len() as i64, |total, segment| {
        total
            + if segment.starts_with(':') {
                DYNAMIC
            } else {
                STATIC
            }
    })
}

fn matched(pattern: &[&str], path: &[String]) -> Option<Map<String, Value>> {
    if pattern.len() != path.len() {
        return None;
    }
    let mut params = Map::new();
    for (expected, actual) in pattern.iter().zip(path) {
        match expected.strip_prefix(':') {
            Some(_) if actual.is_empty() => return None,
            Some(name) => {
                params.insert(name.to_owned(), Value::from(actual.as_str()));
            }
            None if expected.eq_ignore_ascii_case(actual) => {}
            None => return None,
        }
    }
    Some(params)
}

/// `path` (a web path, `/{slug}/…` when the context names a slug) against `manifest`'s `routes`
/// (`{name, path}`): `{route, params}`, or `{notFound: true}`.
pub(crate) fn match_route(manifest: &Value, slug: &str, path: &str) -> Value {
    let Some(parts) = location(path, slug) else {
        return not_found();
    };
    let mut best: Option<(i64, &str, Map<String, Value>)> = None;
    for route in manifest
        .get("routes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(pattern)) = (str_of(route, "name"), str_of(route, "path")) else {
            continue;
        };
        let pattern = segments(pattern);
        let Some(params) = matched(&pattern, &parts) else {
            continue;
        };
        let rank = score(&pattern);
        if best.as_ref().is_none_or(|(top, ..)| rank > *top) {
            best = Some((rank, name, params));
        }
    }
    match best {
        Some((_, name, params)) => object([
            ("route", Value::from(name)),
            ("params", Value::Object(params)),
        ]),
        None => not_found(),
    }
}

fn not_found() -> Value {
    object([("notFound", Value::Bool(true))])
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../../../../kn-protocol/ui/conformance/routes/match.json");

    #[test]
    fn the_shared_vectors() {
        let vectors: Value = serde_json::from_str(VECTORS).expect("match.json");
        let manifest = object([("routes", vectors["routes"].clone())]);
        let slug = str_of(&vectors, "slug").unwrap_or_default();
        let cases = vectors["cases"].as_array().expect("cases");
        assert!(cases.len() >= 10);
        for case in cases {
            let path = str_of(case, "path").expect("path");
            assert_eq!(
                match_route(&manifest, slug, path),
                case["expect"],
                "{}: {path}",
                str_of(case, "note").unwrap_or_default()
            );
        }
    }

    #[test]
    fn a_bad_escape_is_kept_as_it_came() {
        assert_eq!(decode("a%2Fb"), Some("a/b".to_owned()));
        assert_eq!(decode("%E2%82%AC"), Some("€".to_owned()));
        assert_eq!(decode("%zz"), None);
        assert_eq!(decode("%C3"), None);
    }
}
