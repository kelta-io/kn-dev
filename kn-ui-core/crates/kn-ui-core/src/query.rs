//! A list's query (kn-dev spec p2/46 R47): spec p1/08's grammar (`filter[f][op]`, `sort`,
//! `page[…]`, `fields[type]`, `include`, implementation params), a list's conditions merged with
//! its fixed filters, the fixed filters' route and user tokens, the `_aggregate` pairs, and the
//! list's URL state (p2/28). The port of `@kn/sdk`'s `query.ts` and `@kn/blocks`' `list/query.ts`,
//! `list/state.ts` and `list/fixed.ts`, on kn-protocol `ui/conformance/query/list.json`.
//!
//! A refused input is `None`: the list reads nothing. Criteria keep the order they were built in
//! (conditions in list order, then fixed filters on new fields); a JSON object's members are read
//! in key order (R35).

use serde_json::{Map, Value};

use crate::json::{is_forbidden, is_token, js_number, object};

pub(crate) type Pair = (String, String);

/// Field name → operator → operand, in insertion order.
pub(crate) type Criteria = Vec<(String, Vec<(String, Value)>)>;

/// Spec p1/08 R13's operators, short forms only, and p2/42's self-lookup walks.
pub(crate) const FILTER_OPERATORS: [&str; 19] = [
    "eq",
    "neq",
    "gt",
    "gte",
    "lt",
    "lte",
    "isnull",
    "contains",
    "containsAny",
    "containsAll",
    "starts",
    "ends",
    "icontains",
    "istarts",
    "iends",
    "ieq",
    "in",
    "ancestorsOf",
    "descendantOf",
];

pub(crate) fn is_filter_operator(name: &str) -> bool {
    FILTER_OPERATORS.contains(&name)
}

/// `^[a-zA-Z][a-zA-Z0-9_]*$`.
pub(crate) fn is_name(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// `^[a-z][a-z0-9_-]*$`: a collection name in `fields[…]`.
#[cfg(test)]
fn is_type_name(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

/// `String(value)` of a scalar operand.
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(js_number(number)),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// `JSON.stringify` of a list of strings.
fn string_list_json(items: &[Value]) -> Option<String> {
    items
        .iter()
        .all(Value::is_string)
        .then(|| Value::Array(items.to_vec()).to_string())
}

fn entries(value: Option<&Value>) -> Vec<(String, Value)> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter(|(name, _)| !is_forbidden(name))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// A JSON `filter` object as criteria (members in key order).
pub(crate) fn criteria_of(value: Option<&Value>) -> Criteria {
    entries(value)
        .into_iter()
        .map(|(name, operations)| (name, entries(Some(&operations))))
        .collect()
}

pub(crate) fn criteria_json(criteria: &Criteria) -> Value {
    Value::Object(
        criteria
            .iter()
            .map(|(name, operations)| {
                (
                    name.clone(),
                    Value::Object(operations.iter().cloned().collect::<Map<_, _>>()),
                )
            })
            .collect(),
    )
}

/// The pairs of a filter; `None` when its grammar is wrong.
pub(crate) fn filter_pairs(criteria: &Criteria) -> Option<Vec<Pair>> {
    let mut pairs = Vec::new();
    for (name, operations) in criteria {
        if !is_name(name) {
            return None;
        }
        for (operator, value) in operations {
            if !is_filter_operator(operator) {
                return None;
            }
            let key = format!("filter[{name}][{operator}]");
            let text = if operator == "in" {
                let items = value.as_array().filter(|items| !items.is_empty())?;
                let texts: Vec<String> = items
                    .iter()
                    .map(|item| scalar(item).unwrap_or_else(|| item.to_string()))
                    .collect();
                if texts.iter().any(|text| text.contains(',')) {
                    return None;
                }
                texts.join(",")
            } else if operator == "containsAny"
                || operator == "containsAll"
                || ((operator == "eq" || operator == "neq") && value.is_array())
            {
                string_list_json(value.as_array()?)?
            } else {
                scalar(value)?
            };
            pairs.push((key, text));
        }
    }
    Some(pairs)
}

#[cfg(test)]
fn positive_integer(value: &Value) -> Option<u64> {
    // `Number.isSafeInteger(value) && value > 0`: a JSON integer (or a whole float) in range.
    let float = value.as_f64()?;
    (float.fract() == 0.0 && float > 0.0 && float <= 9_007_199_254_740_991.0).then_some(
        // A whole number in the safe range, so the cast is exact.
        float as u64,
    )
}

/// `@kn/sdk`'s `query`: the pairs of a structured query, in the order filter, sort, page, fields,
/// include, params; `None` for invalid grammar.
#[cfg(test)]
pub(crate) fn query(input: &Value) -> Option<Vec<Pair>> {
    let mut pairs = filter_pairs(&criteria_of(input.get("filter")))?;
    if let Some(sort) = input.get("sort") {
        let levels = sort.as_array().filter(|levels| !levels.is_empty())?;
        let mut seen: Vec<&str> = Vec::new();
        let mut keys = Vec::new();
        for level in levels {
            let key = level.as_str()?;
            let name = key.strip_prefix('-').unwrap_or(key);
            let valid = match name.split_once('.') {
                Some((head, tail)) => is_name(head) && is_name(tail),
                None => is_name(name),
            };
            if !valid || seen.contains(&name) {
                return None;
            }
            seen.push(name);
            keys.push(key);
        }
        pairs.push(("sort".into(), keys.join(",")));
    }
    if let Some(page) = input.get("page") {
        let number = positive_integer(page.get("number")?)?;
        pairs.push(("page[number]".into(), number.to_string()));
        if let Some(size) = page.get("size") {
            pairs.push(("page[size]".into(), positive_integer(size)?.to_string()));
        }
    }
    for (kind, names) in entries(input.get("fields")) {
        if !is_type_name(&kind) {
            return None;
        }
        let names: Vec<&str> = names
            .as_array()
            .into_iter()
            .flatten()
            .map(|name| name.as_str().filter(|name| is_name(name)))
            .collect::<Option<_>>()?;
        pairs.push((format!("fields[{kind}]"), names.join(",")));
    }
    if let Some(include) = input.get("include").and_then(Value::as_array)
        && !include.is_empty()
    {
        let paths: Vec<&str> = include
            .iter()
            .map(|path| path.as_str().filter(|path| path.split('.').all(is_name)))
            .collect::<Option<_>>()?;
        pairs.push(("include".into(), paths.join(",")));
    }
    for (name, value) in entries(input.get("params")) {
        // A name of lowercase letters only is reserved (`search`, `filter`, …).
        if name.bytes().all(|byte| byte.is_ascii_lowercase()) {
            return None;
        }
        pairs.push((name, scalar(&value)?));
    }
    Some(pairs)
}

/// What a list's query reads of a schema field: its name, `computed`, and its type's operators.
#[derive(Debug, Clone)]
pub(crate) struct QueryField {
    pub(crate) name: String,
    pub(crate) computed: bool,
    /// `None`: every short form.
    pub(crate) operators: Option<Vec<(String, Option<String>)>>,
}

impl QueryField {
    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            name: value.get("name")?.as_str()?.to_owned(),
            computed: value
                .get("computed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            operators: value
                .get("operators")
                .and_then(Value::as_array)
                .map(|operators| {
                    operators
                        .iter()
                        .filter_map(|operator| {
                            Some((
                                operator.get("name")?.as_str()?.to_owned(),
                                operator
                                    .get("operand")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            ))
                        })
                        .collect()
                }),
        })
    }

    /// `fields.ts`'s `isQueryable` with an operator.
    fn queryable(&self, operator: &str) -> bool {
        !self.computed
            && self
                .operators
                .as_ref()
                .is_none_or(|operators| operators.iter().any(|(name, _)| name == operator))
    }

    /// The field's type takes this operator (its `operators`, else every short form).
    fn takes(&self, operator: &str) -> bool {
        is_filter_operator(operator)
            && self
                .operators
                .as_ref()
                .is_none_or(|operators| operators.iter().any(|(name, _)| name == operator))
    }

    /// The operator takes a list of strings.
    fn takes_list(&self, operator: &str) -> bool {
        matches!(operator, "in" | "containsAny" | "containsAll")
            || self.operators.as_ref().is_some_and(|operators| {
                operators.iter().any(|(name, operand)| {
                    name == operator && operand.as_deref() == Some("string-array")
                })
            })
    }
}

/// A list operand can be sent: a non-empty list, with no comma in an `in` value.
fn usable_list(items: &[Value], operator: &str) -> bool {
    !items.is_empty()
        && (operator != "in"
            || items
                .iter()
                .all(|item| item.as_str().is_some_and(|text| !text.contains(','))))
}

fn insert(criteria: &mut Criteria, field: &str, operator: &str, value: Value) {
    match criteria.iter_mut().find(|(name, _)| name == field) {
        Some((_, operations)) => match operations.iter_mut().find(|(name, _)| name == operator) {
            Some((_, existing)) => *existing = value,
            None => operations.push((operator.to_owned(), value)),
        },
        None => criteria.push((field.to_owned(), vec![(operator.to_owned(), value)])),
    }
}

/// A list's conditions (`{field, op, value}`) merged with its fixed `base`; `None` when one cannot
/// be sent as written (spec p2/28 C4). A fixed filter wins on its field and operator.
pub(crate) fn condition_criteria(
    conditions: &[Value],
    fields: &[QueryField],
    base: &Criteria,
) -> Option<Criteria> {
    let mut found: Criteria = Vec::new();
    for condition in conditions {
        let name = condition.get("field").and_then(Value::as_str)?;
        let operator = condition.get("op").and_then(Value::as_str)?;
        let field = fields.iter().find(|field| field.name == name)?;
        if !is_filter_operator(operator) || !field.queryable(operator) || !field.takes(operator) {
            return None;
        }
        let list = field.takes_list(operator);
        let value = condition.get("value").cloned().unwrap_or(Value::Null);
        let usable = match &value {
            Value::Array(items) => list && usable_list(items, operator),
            _ => !list,
        };
        let twice = found.iter().any(|(each, operations)| {
            each == name && operations.iter().any(|(op, _)| op == operator)
        });
        if !usable || twice {
            return None;
        }
        insert(&mut found, name, operator, value);
    }
    for (name, operations) in base {
        for (operator, value) in operations {
            insert(&mut found, name, operator, value.clone());
        }
    }
    Some(found)
}

/// `{"$route": "<name>"}`: one own member, a non-empty string.
fn route_token(value: &Value) -> Option<&str> {
    let map = value.as_object().filter(|map| map.len() == 1)?;
    map.get("$route")?.as_str().filter(|name| !name.is_empty())
}

/// A fixed filter's value with its route token filled from `params`; a missing or empty parameter
/// leaves no value (`None`), so the list shows `list-misconfigured`.
pub(crate) fn route_filters(filters: &[Value], params: Option<&Value>) -> Vec<Value> {
    filters
        .iter()
        .map(|filter| {
            let Some(name) = filter.get("value").and_then(route_token) else {
                return filter.clone();
            };
            let param = params
                .and_then(|params| params.get(name))
                .and_then(Value::as_str)
                .filter(|param| !param.is_empty());
            let mut filled = filter.clone();
            if let Some(map) = filled.as_object_mut() {
                match param {
                    Some(param) => map.insert("value".into(), Value::from(param)),
                    None => map.remove("value"),
                };
            }
            filled
        })
        .collect()
}

/// `{"$user": "id"}` filled with the user's id and `{"$user": "orgNode"}` with the binding node
/// (kn-dev spec p9/13 R5); `None` when one needs a user or a node and there is none. A date token
/// stays for `relative::bind_filters`, which needs the field's kind.
pub(crate) fn user_filters(
    filters: Vec<Value>,
    who: crate::relative::Who<'_>,
) -> Option<Vec<Value>> {
    use core_views::relative::Token;
    filters
        .into_iter()
        .map(|mut filter| {
            let principal = match filter.get("value").map(core_views::relative::parse) {
                Some(Ok(Token::User)) => Some(who.user),
                Some(Ok(Token::OrgNode)) => Some(who.org_node),
                _ => None,
            };
            if let Some(principal) = principal {
                let id = principal.filter(|id| !id.is_empty())?;
                if let Some(map) = filter.as_object_mut() {
                    map.insert("value".into(), Value::from(id));
                }
            }
            Some(filter)
        })
        .collect()
}

/// The criteria of the fixed filters; `None` when one cannot be sent as the route wrote it.
pub(crate) fn fixed_criteria(filters: &[Value], fields: &[QueryField]) -> Option<Criteria> {
    let mut found: Criteria = Vec::new();
    for filter in filters {
        let name = filter.get("field").and_then(Value::as_str)?;
        let operator = filter.get("op").and_then(Value::as_str)?;
        let field = fields.iter().find(|field| field.name == name);
        let queryable = field.is_none_or(|field| field.queryable(operator));
        let value = filter.get("value")?;
        if !is_filter_operator(operator)
            || !queryable
            || is_token(value)
            || route_token(value).is_some()
        {
            return None;
        }
        let list = matches!(operator, "in" | "containsAny" | "containsAll")
            || field.is_some_and(|field| field.takes_list(operator));
        let usable = match value {
            Value::String(_) | Value::Number(_) | Value::Bool(_) => !list,
            Value::Array(items) => list && usable_list(items, operator),
            _ => false,
        };
        if !usable {
            return None;
        }
        insert(&mut found, name, operator, value.clone());
    }
    Some(found)
}

/// The pairs of an `_aggregate` read: the filters, `groupBy`, then `sumOf` when it names any.
pub(crate) fn aggregate_pairs(
    filter: &Criteria,
    group_by: &str,
    sum_of: &[String],
) -> Option<Vec<Pair>> {
    let mut pairs = filter_pairs(filter)?;
    pairs.push(("groupBy".into(), group_by.to_owned()));
    if !sum_of.is_empty() {
        pairs.push(("sumOf".into(), sum_of.join(",")));
    }
    Some(pairs)
}

pub(crate) const LIST_MODES: [&str; 5] = ["table", "split", "kanban", "calendar", "gallery"];

fn is_list_mode(value: Option<&str>) -> bool {
    value.is_some_and(|mode| LIST_MODES.contains(&mode))
}

/// `^[1-9][0-9]{0,8}$`.
fn positive_text(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    (!bytes.is_empty()
        && bytes.len() <= 9
        && bytes[0] != b'0'
        && bytes.iter().all(u8::is_ascii_digit))
    .then(|| text.parse().ok())
    .flatten()
}

/// A JSON value as a list of conditions, or `None` when one is not a condition.
pub(crate) fn conditions_of(value: &Value) -> Option<Vec<Value>> {
    value
        .as_array()?
        .iter()
        .map(|item| {
            let field = item.get("field")?.as_str()?;
            let op = item.get("op")?.as_str()?;
            let operand = item.get("value")?;
            // A relative token (kn-dev spec p8/18 R12) is kept; `relative::bind_filters` binds it.
            let ok = matches!(
                operand,
                Value::String(_) | Value::Number(_) | Value::Bool(_)
            ) || crate::relative::is_tagged(operand)
                || operand
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string));
            ok.then(|| serde_json::json!({"field": field, "op": op, "value": operand}))
        })
        .collect()
}

fn level(field: &str, desc: bool) -> Value {
    serde_json::json!({"field": field, "direction": if desc { "desc" } else { "asc" }})
}

/// `a,-b` as sort levels; a malformed or repeated field is left out.
pub(crate) fn parse_sort(text: &str) -> Vec<Value> {
    let mut levels: Vec<Value> = Vec::new();
    for part in text.split(',') {
        let (field, desc) = match part.strip_prefix('-') {
            Some(field) => (field, true),
            None => (part, false),
        };
        if is_name(field) && !levels.iter().any(|level| level["field"] == field) {
            levels.push(level(field, desc));
        }
    }
    levels
}

pub(crate) fn write_sort(levels: &[Value]) -> String {
    levels
        .iter()
        .map(|level| {
            let field = level["field"].as_str().unwrap_or_default();
            if level["direction"] == "desc" {
                format!("-{field}")
            } else {
                field.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The list's parameters of the page's query (`list/state.ts`'s `parseUrl`).
pub(crate) fn parse_url(read: impl Fn(&str) -> Option<String>) -> Map<String, Value> {
    let mut state = Map::new();
    if let Some(view) = read("view") {
        state.insert(
            "view".into(),
            if view.is_empty() {
                Value::Null
            } else {
                Value::from(view)
            },
        );
    }
    if let Some(filter) = read("filter") {
        let parsed = serde_json::from_str::<Value>(&filter).ok();
        state.insert(
            "filter".into(),
            parsed
                .as_ref()
                .and_then(conditions_of)
                .map_or_else(|| Value::from("invalid"), Value::Array),
        );
    }
    if let Some(sort) = read("sort") {
        state.insert("sort".into(), Value::Array(parse_sort(&sort)));
    }
    if let Some(page) = read("page").as_deref().and_then(positive_text) {
        state.insert("page".into(), Value::from(page));
    }
    if let Some(size) = read("pageSize").as_deref().and_then(positive_text) {
        state.insert("pageSize".into(), Value::from(size));
    }
    if let Some(group) = read("group") {
        state.insert(
            "group".into(),
            if is_name(&group) {
                Value::from(group)
            } else {
                Value::Null
            },
        );
    }
    if let Some(mode) = read("mode").filter(|mode| is_list_mode(Some(mode))) {
        state.insert("mode".into(), Value::from(mode));
    }
    if let Some(cols) = read("cols") {
        let mut names: Vec<&str> = Vec::new();
        for name in cols.split(',') {
            if is_name(name) && !names.contains(&name) {
                names.push(name);
            }
        }
        if !names.is_empty() {
            state.insert("cols".into(), Value::from(names));
        }
    }
    state
}

/// `JSON.stringify` of conditions, members in `{field, op, value}` order.
fn conditions_json(conditions: &[Value]) -> String {
    let items: Vec<String> = conditions
        .iter()
        .map(|condition| {
            format!(
                "{{\"field\":{},\"op\":{},\"value\":{}}}",
                condition["field"],
                condition["op"],
                match &condition["value"] {
                    Value::Number(number) => js_number(number),
                    other => other.to_string(),
                }
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// The list query of one reference's children (kn-dev spec p2/34 R9): `filter` with `<field> eq
/// <id>`, the URL state a views-mode list reads (`parse_url`), as `@kn/blocks`' `writeUrl` writes it.
pub(crate) fn reference_query(field: &str, id: &str) -> Map<String, Value> {
    let condition = serde_json::json!({"field": field, "op": "eq", "value": id});
    Map::from_iter([(
        "filter".to_owned(),
        Value::from(conditions_json(&[condition])),
    )])
}

/// A list read's own query (`filter[<field>][<op>]`, `sort`) as the URL state of a page's list
/// (kn-dev spec p11/02 R31), or `None` when it says something that state cannot.
pub(crate) fn list_url(query: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut conditions = Vec::new();
    let mut out = Map::new();
    for (name, value) in query {
        let text = value.as_str()?;
        if name == "sort" {
            out.insert("sort".to_owned(), Value::from(text));
            continue;
        }
        let (field, op) = name
            .strip_prefix("filter[")?
            .strip_suffix(']')?
            .split_once("][")
            .unwrap_or((name.strip_prefix("filter[")?.strip_suffix(']')?, "eq"));
        if !is_name(field) || !is_filter_operator(op) {
            return None;
        }
        let value = match op {
            "in" => Value::from(text.split(',').map(str::to_owned).collect::<Vec<_>>()),
            "isnull" => Value::Bool(text == "true"),
            "containsAny" | "containsAll" => serde_json::from_str(text).ok()?,
            _ => Value::from(text),
        };
        conditions.push(serde_json::json!({"field": field, "op": op, "value": value}));
    }
    if !conditions.is_empty() {
        out.insert(
            "filter".to_owned(),
            Value::from(conditions_json(&conditions)),
        );
    }
    Some(out)
}

/// The query string of a state (text values); members left out are not written.
pub(crate) fn write_url(state: &Map<String, Value>) -> Map<String, Value> {
    let mut query = Map::new();
    let mut put = |name: &str, text: String| {
        query.insert(name.to_owned(), Value::from(text));
    };
    if let Some(view) = state.get("view") {
        put("view", view.as_str().unwrap_or_default().to_owned());
    }
    if let Some(Value::Array(filter)) = state.get("filter") {
        put("filter", conditions_json(filter));
    }
    if let Some(Value::Array(sort)) = state.get("sort") {
        put("sort", write_sort(sort));
    }
    if let Some(page) = state.get("page").and_then(Value::as_u64)
        && page > 1
    {
        put("page", page.to_string());
    }
    if let Some(size) = state.get("pageSize").and_then(Value::as_u64) {
        put("pageSize", size.to_string());
    }
    if let Some(group) = state.get("group") {
        put("group", group.as_str().unwrap_or_default().to_owned());
    }
    if let Some(mode) = state.get("mode").and_then(Value::as_str) {
        put("mode", mode.to_owned());
    }
    if let Some(Value::Array(cols)) = state.get("cols") {
        let names: Vec<&str> = cols.iter().filter_map(Value::as_str).collect();
        put("cols", names.join(","));
    }
    query
}

/// The query parameters a views list owns (`list/state.ts`'s `LIST_PARAMS`). `row` is the split
/// list's chosen record (kn-dev spec p8/36 R26, `controller/split.rs`), not part of its URL state.
pub(crate) const LIST_PARAMS: [&str; 9] = [
    "view", "filter", "sort", "page", "pageSize", "group", "mode", "cols", "row",
];

/// What two URL states are compared by: the query `write_url` writes, and whether the filter
/// cannot be read (it is not written).
pub(crate) fn state_key(state: &Map<String, Value>) -> (Map<String, Value>, bool) {
    let invalid = state
        .get("filter")
        .is_some_and(|filter| filter == "invalid");
    (write_url(state), invalid)
}

/// A sort after a header click: alone it replaces the sort, `add` (Shift) adds or flips a level.
pub(crate) fn next_sort(current: &[Value], field: &str, add: bool, max: usize) -> Vec<Value> {
    let found = current.iter().find(|level| level["field"] == field);
    let flipped = |each: &Value| {
        level(
            each["field"].as_str().unwrap_or_default(),
            each["direction"] != "desc",
        )
    };
    if !add {
        let first = current.first().is_some_and(|level| level["field"] == field);
        return vec![match found {
            Some(found) if first => flipped(found),
            _ => level(field, false),
        }];
    }
    if found.is_some() {
        return current
            .iter()
            .map(|each| {
                if each["field"] == field {
                    flipped(each)
                } else {
                    each.clone()
                }
            })
            .collect();
    }
    let mut next = current.to_vec();
    if next.len() < max {
        next.push(level(field, false));
    }
    next
}

fn non_empty_list(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
}

/// Spec p2/28 → URL state, R5 and R7: each member from the URL, else the view, else the block's
/// defaults; the mode from the URL, else the user's switch for this view, else the view's, else
/// the table. An unset member (`columns`, `pageSize`) is left out.
pub(crate) fn effective_state(
    url: &Value,
    view: &Value,
    defaults: &Value,
    choice: Option<&str>,
) -> Value {
    let view = view.as_object();
    let from_view = |name: &str| {
        view.and_then(|view| view.get(name))
            .filter(|value| !value.is_null())
    };
    let mut out = Map::new();
    if let Some(columns) = url
        .get("cols")
        .or_else(|| non_empty_list(from_view("columns")))
        .or_else(|| defaults.get("columns"))
    {
        out.insert("columns".into(), columns.clone());
    }
    out.insert(
        "filters".into(),
        url.get("filter")
            .or_else(|| from_view("filters"))
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    out.insert(
        "sort".into(),
        url.get("sort")
            .or_else(|| non_empty_list(from_view("sort")))
            .or_else(|| defaults.get("sort"))
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    out.insert(
        "page".into(),
        url.get("page").cloned().unwrap_or_else(|| Value::from(1)),
    );
    if let Some(size) = url.get("pageSize").or_else(|| from_view("pageSize")) {
        out.insert("pageSize".into(), size.clone());
    }
    let group = match url.get("group") {
        Some(group) => group.clone(),
        None => from_view("groupBy").cloned().unwrap_or(Value::Null),
    };
    out.insert("group".into(), group);
    let view_mode = from_view("mode")
        .and_then(Value::as_str)
        .filter(|mode| is_list_mode(Some(mode)));
    let mode = url
        .get("mode")
        .and_then(Value::as_str)
        .or(choice)
        .or(view_mode)
        .unwrap_or("table");
    out.insert("mode".into(), Value::from(mode));
    out.insert(
        "modeConfig".into(),
        from_view("modeConfig")
            .cloned()
            .unwrap_or_else(|| object([])),
    );
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::same_json;

    fn file() -> Value {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/query/list.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
    }

    fn pairs_json(pairs: &[Pair]) -> Value {
        Value::Array(
            pairs
                .iter()
                .map(|(name, value)| Value::from(vec![name.clone(), value.clone()]))
                .collect(),
        )
    }

    fn refused() -> Value {
        serde_json::json!({"refused": true})
    }

    fn with_pairs(criteria: Option<Criteria>) -> Value {
        match criteria {
            None => refused(),
            Some(criteria) => serde_json::json!({
                "criteria": criteria_json(&criteria),
                "pairs": pairs_json(&filter_pairs(&criteria).unwrap()),
            }),
        }
    }

    fn check(group: &str, case: &Value, got: &Value) {
        assert!(
            same_json(got, &case["expect"]),
            "{group} › {}\n got: {got}\nwant: {}",
            case["name"],
            case["expect"]
        );
    }

    fn fields(file: &Value) -> Vec<QueryField> {
        file["fields"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(QueryField::from_json)
            .collect()
    }

    #[test]
    fn query_vectors() {
        let file = file();
        for case in file["query"].as_array().unwrap() {
            let got = query(&case["input"]).map_or_else(refused, |pairs| pairs_json(&pairs));
            check("query", case, &got);
        }
    }

    #[test]
    fn condition_vectors() {
        let file = file();
        let fields = fields(&file);
        for case in file["conditions"].as_array().unwrap() {
            let base = criteria_of(case.get("base"));
            let got = with_pairs(condition_criteria(
                case["conditions"].as_array().unwrap(),
                &fields,
                &base,
            ));
            check("conditions", case, &got);
        }
    }

    #[test]
    fn fixed_vectors() {
        let file = file();
        let fields = fields(&file);
        for case in file["fixed"].as_array().unwrap() {
            let routed = route_filters(case["filters"].as_array().unwrap(), case.get("params"));
            let who = crate::relative::Who {
                user: case.get("userId").and_then(Value::as_str),
                org_node: None,
            };
            let filled = user_filters(routed, who);
            let got = with_pairs(filled.and_then(|filters| fixed_criteria(&filters, &fields)));
            check("fixed", case, &got);
        }
    }

    #[test]
    fn aggregate_vectors() {
        let file = file();
        for case in file["aggregate"].as_array().unwrap() {
            let sum_of: Vec<String> = case["sumOf"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap().to_owned())
                .collect();
            let pairs = aggregate_pairs(
                &criteria_of(case.get("filter")),
                case["groupBy"].as_str().unwrap(),
                &sum_of,
            );
            check("aggregate", case, &pairs_json(&pairs.unwrap()));
        }
    }

    #[test]
    fn url_vectors() {
        let file = file();
        for case in file["url"].as_array().unwrap() {
            let query = &case["query"];
            let parsed =
                parse_url(|name| query.get(name).and_then(Value::as_str).map(str::to_owned));
            let written = write_url(&parsed);
            let got = serde_json::json!({"parsed": parsed, "written": written});
            check("url", case, &got);
        }
    }

    #[test]
    fn sort_vectors() {
        let file = file();
        for case in file["sort"].as_array().unwrap() {
            let next = next_sort(
                case["current"].as_array().unwrap(),
                case["field"].as_str().unwrap(),
                case["add"].as_bool().unwrap(),
                5,
            );
            let written = write_sort(&next);
            let got = serde_json::json!({"next": next, "written": written, "reparsed": parse_sort(&written)});
            check("sort", case, &got);
        }
    }

    #[test]
    fn effective_vectors() {
        let file = file();
        for case in file["effective"].as_array().unwrap() {
            let got = effective_state(
                &case["url"],
                &case["view"],
                &case["defaults"],
                case.get("choice").and_then(Value::as_str),
            );
            check("effective", case, &got);
        }
    }

    #[test]
    fn filter_text_is_json_in_field_op_value_order() {
        let conditions = vec![serde_json::json!({"value": 1.0, "op": "gt", "field": "a"})];
        assert_eq!(
            conditions_json(&conditions),
            r#"[{"field":"a","op":"gt","value":1}]"#
        );
    }

    /// Spec p2/34 R9: a related list's "show all" query is the list's own URL state: one `eq`
    /// condition on the reference field, read back by `parse_url` as that filter alone.
    #[test]
    fn reference_query_is_the_lists_url_filter() {
        let query = reference_query("account", "0190a1b2-c3d4");
        assert_eq!(query.len(), 1);
        assert_eq!(
            query["filter"],
            r#"[{"field":"account","op":"eq","value":"0190a1b2-c3d4"}]"#
        );
        let parsed = parse_url(|name| query.get(name).and_then(Value::as_str).map(str::to_owned));
        assert_eq!(
            Value::Object(parsed),
            serde_json::json!({"filter": [{"field": "account", "op": "eq", "value": "0190a1b2-c3d4"}]})
        );
    }
}
