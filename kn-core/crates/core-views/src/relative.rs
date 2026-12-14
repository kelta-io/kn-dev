//! Relative values in stored filters (kn-dev spec p8/18 R10, R11; kn-protocol
//! `schemas/ui/relative-value.v1`): `{"$user": "id"}`, `{"$user": "orgNode"}` (kn-dev spec p9/13
//! R5), `{"$today": "<duration>"}` and `{"$now": "<duration>"}`. One grammar for a list view's filters (core-authz `list_views`), a
//! tree level's filter (core-metadata `hierarchies`) and `kn.record-list`'s `fixedFilters`; the
//! client binds them (kn-ui-core `relative`, `@kn/blocks` `relative.ts`). Pure, so kn-ui-core
//! shares it: kn-protocol `ui/conformance/relative-value/tokens.json` runs on it.

use serde_json::Value;

/// The code of a token that does not parse, or stands where it may not (spec p3/12 C10's code).
pub const INVALID_TOKEN: &str = "invalidToken";

/// At most 100 years, in seconds (a year of 365.2425 days).
const MAX_SECONDS: u128 = 100 * 31_556_952;

/// A signed duration of calendar and clock units, as ISO 8601 writes one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Duration {
    /// A leading `-`.
    pub negative: bool,
    /// `Y`.
    pub years: i64,
    /// `M` before `T`.
    pub months: i64,
    /// `W`.
    pub weeks: i64,
    /// `D`.
    pub days: i64,
    /// `H`.
    pub hours: i64,
    /// `M` after `T`.
    pub minutes: i64,
    /// `S`.
    pub seconds: i64,
}

impl Duration {
    /// Whether it has hours, minutes or seconds.
    #[must_use]
    pub fn has_time(&self) -> bool {
        self.hours != 0 || self.minutes != 0 || self.seconds != 0
    }

    /// Each unit with the duration's sign.
    #[must_use]
    pub fn signed(&self, unit: i64) -> i64 {
        if self.negative { -unit } else { unit }
    }

    fn approximate_seconds(&self) -> u128 {
        let parts = [
            (self.years, 31_556_952_u128),
            (self.months, 2_629_746),
            (self.weeks, 604_800),
            (self.days, 86_400),
            (self.hours, 3_600),
            (self.minutes, 60),
            (self.seconds, 1),
        ];
        parts
            .iter()
            .map(|(count, unit)| u128::from(count.unsigned_abs()) * unit)
            .sum()
    }
}

/// One relative value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Token {
    /// `{"$user": "id"}`: the signed-in user's id.
    User,
    /// `{"$user": "orgNode"}`: the caller's binding node (kn-dev spec p9/13 R5).
    OrgNode,
    /// `{"$today": "<duration>"}`: today in the user's zone, moved by days and longer.
    Today(Duration),
    /// `{"$now": "<duration>"}`: the current instant, moved.
    Now(Duration),
}

/// What a filter's field is, as far as the tokens care (R11).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FieldKind {
    /// A `DATE` field.
    Date,
    /// A `DATETIME` field.
    DateTime,
    /// A `LOOKUP` to `users`.
    UserLookup,
    /// A `LOOKUP` to `org-nodes` (a record's `orgNode`, a node's `parent`; kn-dev spec p9/13 R5).
    OrgNodeLookup,
    /// The field `id` of a collection: typed as its own kind, so a token on it is judged, never
    /// skipped as untyped (kn-dev spec p9/13 R5). `org_nodes`: the collection is `org-nodes`.
    Id {
        /// The record's collection is `org-nodes`.
        org_nodes: bool,
    },
    /// Anything else.
    Other,
}

impl FieldKind {
    /// The kind of a field of type `type_key` whose reference target (if any) is `target`.
    #[must_use]
    pub fn of(type_key: &str, target: Option<&str>) -> Self {
        match type_key {
            "DATE" => Self::Date,
            "DATETIME" => Self::DateTime,
            "LOOKUP" if target == Some("users") => Self::UserLookup,
            "LOOKUP" if target == Some(ORG_NODES) => Self::OrgNodeLookup,
            _ => Self::Other,
        }
    }

    /// The kind of the field `id` of `collection` (kn-dev spec p9/13 R5).
    #[must_use]
    pub fn id_of(collection: &str) -> Self {
        Self::Id {
            org_nodes: collection == ORG_NODES,
        }
    }
}

/// The org tree's nodes, whose ids `{"$user": "orgNode"}` names.
const ORG_NODES: &str = "org-nodes";

/// The record id's field name: never a declared field, typed by [`FieldKind::id_of`].
pub const ID_FIELD: &str = "id";

const TAGS: [&str; 3] = ["$user", "$today", "$now"];

/// Whether `value` has a token's shape: one member, `$user`, `$today` or `$now`, holding a
/// string. `{"$user": "id"}` and `{"$user": "orgNode"}` are the only `$user` shapes. In a prop such a value is a literal the
/// prop's schema judges, never a binding (spec p3/12 D4, kn-dev spec p8/18 R14).
#[must_use]
pub fn is_token(value: &Value) -> bool {
    let Some(map) = value.as_object().filter(|map| map.len() == 1) else {
        return false;
    };
    let Some((tag, inner)) = map.iter().next() else {
        return false;
    };
    match tag.as_str() {
        "$user" => matches!(inner.as_str(), Some("id" | "orgNode")),
        "$today" | "$now" => inner.is_string(),
        _ => false,
    }
}

/// Whether `value` is an object whose one member is a token's tag, whatever it holds: what a
/// stored filter must judge as a token rather than a literal.
#[must_use]
pub fn is_tagged(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.len() == 1 && map.keys().any(|key| TAGS.contains(&key.as_str())))
}

/// Parses a signed ISO 8601 duration: `P`, then years, months, weeks and days, then `T` and
/// hours, minutes and seconds; whole numbers only, at least one unit, at most 100 years.
fn duration(text: &str) -> Option<Duration> {
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let rest = rest.strip_prefix('P')?;
    let (date, time) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut out = Duration {
        negative,
        ..Duration::default()
    };
    let mut units = 0;
    let mut read = |part: &str, order: &[char]| -> Option<Vec<(char, i64)>> {
        let mut found = Vec::new();
        let mut digits = String::new();
        let mut next = 0;
        for c in part.chars() {
            if c.is_ascii_digit() {
                digits.push(c);
                continue;
            }
            let at = order.iter().position(|unit| *unit == c)?;
            if digits.is_empty() || digits.len() > 10 || at < next {
                return None;
            }
            found.push((c, digits.parse().ok()?));
            digits.clear();
            next = at + 1;
        }
        if !digits.is_empty() {
            return None;
        }
        units += found.len();
        Some(found)
    };
    for (unit, count) in read(date, &['Y', 'M', 'W', 'D'])? {
        match unit {
            'Y' => out.years = count,
            'M' => out.months = count,
            'W' => out.weeks = count,
            _ => out.days = count,
        }
    }
    if let Some(time) = time {
        let found = read(time, &['H', 'M', 'S'])?;
        if found.is_empty() {
            return None;
        }
        for (unit, count) in found {
            match unit {
                'H' => out.hours = count,
                'M' => out.minutes = count,
                _ => out.seconds = count,
            }
        }
    }
    (units > 0 && out.approximate_seconds() <= MAX_SECONDS).then_some(out)
}

/// The token `value` holds, or why it is not one (R10).
///
/// # Errors
///
/// A message for `invalidToken`.
pub fn parse(value: &Value) -> Result<Token, &'static str> {
    const SHAPE: &str = "A relative value is {\"$user\": \"id\"}, {\"$user\": \"orgNode\"}, {\"$today\": \"<duration>\"} or {\"$now\": \"<duration>\"}";
    let map = value.as_object().filter(|map| map.len() == 1).ok_or(SHAPE)?;
    let (tag, inner) = map.iter().next().ok_or(SHAPE)?;
    match (tag.as_str(), inner.as_str()) {
        ("$user", Some("id")) => Ok(Token::User),
        ("$user", Some("orgNode")) => Ok(Token::OrgNode),
        ("$today", Some(text)) => match duration(text) {
            Some(span) if !span.has_time() => Ok(Token::Today(span)),
            _ => Err("$today takes a signed ISO 8601 duration of years, months, weeks and days, at most 100 years"),
        },
        ("$now", Some(text)) => duration(text)
            .map(Token::Now)
            .ok_or("$now takes a signed ISO 8601 duration, at most 100 years, with no fractions"),
        _ => Err(SHAPE),
    }
}

const DATE_OPERATORS: [&str; 6] = ["eq", "neq", "gt", "gte", "lt", "lte"];

/// Why `value` may not stand on a field of `kind` with operator `op` (R10, R11), or `None`.
#[must_use]
pub fn problem(value: &Value, kind: FieldKind, op: &str) -> Option<&'static str> {
    match parse(value) {
        Err(message) => Some(message),
        Ok(Token::User) if kind != FieldKind::UserLookup => Some("$user stands on a lookup to users"),
        Ok(Token::User) if !matches!(op, "eq" | "neq") => Some("$user takes eq or neq"),
        Ok(Token::OrgNode) if !matches!(kind, FieldKind::OrgNodeLookup | FieldKind::Id { org_nodes: true }) => {
            Some("{\"$user\": \"orgNode\"} stands on the id of org-nodes or a lookup to org-nodes")
        }
        Ok(Token::OrgNode) if !matches!(op, "eq" | "neq") => Some("$user takes eq or neq"),
        Ok(Token::Today(_)) if !matches!(kind, FieldKind::Date | FieldKind::DateTime) => {
            Some("$today stands on a DATE or DATETIME field")
        }
        Ok(Token::Now(_)) if kind != FieldKind::DateTime => Some("$now stands on a DATETIME field"),
        Ok(Token::Today(_) | Token::Now(_)) if !DATE_OPERATORS.contains(&op) => {
            Some("A date token takes eq, neq, gt, gte, lt or lte")
        }
        Ok(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{FieldKind, is_token, problem};

    /// kn-protocol `ui/conformance/relative-value/tokens.json`: each case's value on a field
    /// kind and operator, valid or not (R10, R11). kn-ui-core and `@kn/blocks` run the same file.
    #[test]
    fn tokens_conformance() {
        let text = include_str!("../../../../kn-protocol/ui/conformance/relative-value/tokens.json");
        let file: Value = serde_json::from_str(text).expect("tokens.json parses");
        let cases = file["cases"].as_array().expect("cases");
        assert!(cases.len() > 20, "the file holds the cases");
        for case in cases {
            let kind = match case["field"].as_str() {
                Some("DATE") => FieldKind::Date,
                Some("DATETIME") => FieldKind::DateTime,
                Some("USER") => FieldKind::UserLookup,
                Some("ORG_NODE") => FieldKind::OrgNodeLookup,
                Some("ORG_NODE_ID") => FieldKind::id_of("org-nodes"),
                Some("ID") => FieldKind::id_of("users"),
                _ => FieldKind::Other,
            };
            let op = case["op"].as_str().unwrap_or_default();
            let found = problem(&case["value"], kind, op);
            assert_eq!(
                found.is_none(),
                case["valid"] == json!(true),
                "{}: {found:?}",
                case["name"]
            );
        }
    }

    /// Kn-dev spec p9/13 R5: `{"$user": "orgNode"}` stands only on the id of `org-nodes` or a
    /// lookup to `org-nodes`, with `eq` or `neq`; `id` is a kind of its own, judged, never
    /// skipped as untyped; `{"$user": "id"}` keeps its own placement.
    #[test]
    fn org_node_placements() {
        let node = json!({"$user": "orgNode"});
        let user = json!({"$user": "id"});
        assert!(is_token(&node));
        assert_eq!(FieldKind::of("LOOKUP", Some("org-nodes")), FieldKind::OrgNodeLookup);
        assert_eq!(FieldKind::id_of("org-nodes"), FieldKind::Id { org_nodes: true });
        assert_eq!(FieldKind::id_of("users"), FieldKind::Id { org_nodes: false });
        for (kind, op) in [
            (FieldKind::id_of("org-nodes"), "eq"),
            (FieldKind::id_of("org-nodes"), "neq"),
            (FieldKind::OrgNodeLookup, "eq"),
            (FieldKind::OrgNodeLookup, "neq"),
        ] {
            assert_eq!(problem(&node, kind, op), None, "{kind:?} {op}");
        }
        for (kind, op) in [
            (FieldKind::id_of("users"), "eq"),
            (FieldKind::id_of("gadgets"), "eq"),
            (FieldKind::Other, "eq"),
            (FieldKind::UserLookup, "eq"),
            (FieldKind::Date, "eq"),
            (FieldKind::OrgNodeLookup, "in"),
            (FieldKind::id_of("org-nodes"), "gt"),
        ] {
            assert!(problem(&node, kind, op).is_some(), "{kind:?} {op}");
        }
        assert!(problem(&user, FieldKind::id_of("org-nodes"), "eq").is_some());
        assert!(problem(&user, FieldKind::id_of("users"), "eq").is_some());
        assert!(problem(&user, FieldKind::OrgNodeLookup, "eq").is_some());
        assert_eq!(problem(&user, FieldKind::UserLookup, "eq"), None);
        assert!(problem(&json!({"$user": "profile"}), FieldKind::OrgNodeLookup, "eq").is_some());
    }
}
