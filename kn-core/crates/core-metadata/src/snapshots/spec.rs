//! A `snapshot-specs` row's attributes (kn-dev spec p10/07 R1-R5): the parameters, the selectors
//! and the markers that stand for a parameter. No expression language: a marker is the object
//! `{"param": "<name>"}` where a value stands, and nothing else is evaluated (R2).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

/// The field code of a spec problem (kn-dev spec p10/07 C6).
pub const SNAPSHOT_SPEC: &str = "snapshotSpec";

/// One refusal, at the JSON pointer of the member it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The pointer, `/data/attributes/...`.
    pub pointer: String,
    /// What is wrong, naming no value.
    pub message: String,
}

fn problem(pointer: impl Into<String>, message: impl Into<String>) -> Problem {
    Problem {
        pointer: pointer.into(),
        message: message.into(),
    }
}

/// A parameter's type (R2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    /// Any text.
    String,
    /// A whole number.
    Integer,
    /// `true` or `false`.
    Boolean,
    /// A `YYYY-MM-DD` date.
    Date,
    /// A UUID.
    Uuid,
}

impl ParamType {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "string" => Self::String,
            "integer" => Self::Integer,
            "boolean" => Self::Boolean,
            "date" => Self::Date,
            "uuid" => Self::Uuid,
            _ => return None,
        })
    }

    /// Whether `value` is of this type.
    pub fn admits(self, value: &Value) -> bool {
        match (self, value) {
            (Self::String, Value::String(_)) | (Self::Boolean, Value::Bool(_)) => true,
            (Self::Integer, Value::Number(n)) => n.is_i64() || n.is_u64(),
            (Self::Date, Value::String(s)) => s.parse::<jiff::civil::Date>().is_ok(),
            (Self::Uuid, Value::String(s)) => uuid::Uuid::try_parse(s).is_ok() || kn_wire_id::decode(s).is_ok(),
            _ => false,
        }
    }

    /// Whether a marker of this type may stand where `position` takes a value.
    fn fits(self, position: Position) -> bool {
        match position {
            Position::Id => self == Self::Uuid,
            Position::Limit => self == Self::Integer,
            Position::Operand => true,
        }
    }
}

#[derive(Clone, Copy)]
enum Position {
    Id,
    Limit,
    Operand,
}

/// A declared parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// Its name.
    pub name: String,
    /// Its type.
    pub kind: ParamType,
    /// A capture must supply it unless it has a default.
    pub required: bool,
    /// Used when a capture supplies none.
    pub default: Option<Value>,
}

/// A record selector, markers still in place (R5).
#[derive(Clone, Debug, PartialEq)]
pub struct RecordSelector {
    /// The collection's name.
    pub collection: String,
    /// One record by id (a marker or a literal).
    pub id: Option<Value>,
    /// The filter object.
    pub filter: Option<Map<String, Value>>,
    /// The sort fields, `-` for descending.
    pub sort: Vec<String>,
    /// The rows at most (a marker or a literal).
    pub limit: Option<Value>,
    /// The sparse field list.
    pub fields: Vec<String>,
}

/// A spec's attributes, parsed and checked (R1-R5).
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    /// The parameters.
    pub params: Vec<Param>,
    /// Setting selectors: a key or a prefix.
    pub settings: Vec<Setting>,
    /// Config selectors: `(type, name)`.
    pub config: Vec<(String, String)>,
    /// Record selectors.
    pub records: Vec<RecordSelector>,
}

/// A setting selector (R3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// One key.
    Key(String),
    /// Every key that starts with it.
    Prefix(String),
}

/// The marker's parameter name, when `value` is a marker.
fn marker(value: &Value) -> Option<&str> {
    let object = value.as_object()?;
    if object.len() == 1 {
        object.get("param")?.as_str()
    } else {
        None
    }
}

fn strings(value: Option<&Value>, pointer: &str, problems: &mut Vec<Problem>) -> Vec<String> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| match item.as_str() {
                Some(s) => Some(s.to_owned()),
                None => {
                    problems.push(problem(format!("{pointer}/{i}"), "must be a string"));
                    None
                }
            })
            .collect(),
        Some(_) => {
            problems.push(problem(pointer, "must be a list of strings"));
            Vec::new()
        }
    }
}

impl Spec {
    /// Parses and checks `attributes` (R2, R5, R6): at most `max_selectors` selectors, every
    /// marker names a declared parameter of a type its position takes, a filter selector has a
    /// `limit`. The collection, field and setting names are checked against the tenant by the
    /// caller (`400 reference`).
    ///
    /// # Errors
    /// Every problem found, each at its pointer.
    pub fn parse(attributes: &Map<String, Value>, max_selectors: usize) -> Result<Self, Vec<Problem>> {
        let base = "/data/attributes";
        let mut problems = Vec::new();
        let mut params: Vec<Param> = Vec::new();
        for (i, item) in attributes
            .get("params")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let at = format!("{base}/params/{i}");
            let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
            let Some(kind) = item.get("type").and_then(Value::as_str).and_then(ParamType::parse) else {
                problems.push(problem(
                    format!("{at}/type"),
                    "must be string, integer, boolean, date or uuid",
                ));
                continue;
            };
            if name.is_empty() || params.iter().any(|p| p.name == name) {
                problems.push(problem(format!("{at}/name"), "must be a name no other parameter has"));
                continue;
            }
            let default = item.get("default").filter(|v| !v.is_null()).cloned();
            if default.as_ref().is_some_and(|d| !kind.admits(d)) {
                problems.push(problem(format!("{at}/default"), "is not of the parameter's type"));
            }
            params.push(Param {
                name: name.to_owned(),
                kind,
                required: item.get("required").and_then(Value::as_bool).unwrap_or(false),
                default,
            });
        }
        let kinds: BTreeMap<&str, ParamType> = params.iter().map(|p| (p.name.as_str(), p.kind)).collect();
        let check = |value: &Value, position: Position, at: &str, problems: &mut Vec<Problem>| {
            if let Some(name) = marker(value) {
                match kinds.get(name) {
                    None => problems.push(problem(at, "names a parameter the spec does not declare")),
                    Some(kind) if !kind.fits(position) => {
                        problems.push(problem(at, "names a parameter of a type this position does not take"));
                    }
                    Some(_) => {}
                }
            } else if value.is_object() {
                problems.push(problem(at, "an object here must be a {\"param\": name} marker"));
            }
        };

        let mut settings = Vec::new();
        for (i, item) in attributes
            .get("settings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let at = format!("{base}/settings/{i}");
            match (
                item.get("key").and_then(Value::as_str),
                item.get("prefix").and_then(Value::as_str),
            ) {
                (Some(key), None) if !key.is_empty() => settings.push(Setting::Key(key.to_owned())),
                (None, Some(prefix)) if !prefix.is_empty() => settings.push(Setting::Prefix(prefix.to_owned())),
                _ => problems.push(problem(at, "names exactly one of key and prefix")),
            }
        }

        let mut config = Vec::new();
        for (i, item) in attributes
            .get("config")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            match (
                item.get("type").and_then(Value::as_str),
                item.get("name").and_then(Value::as_str),
            ) {
                (Some(t), Some(n)) if !t.is_empty() && !n.is_empty() => config.push((t.to_owned(), n.to_owned())),
                _ => problems.push(problem(format!("{base}/config/{i}"), "names a type and a name")),
            }
        }

        let mut records = Vec::new();
        for (i, item) in attributes
            .get("records")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let at = format!("{base}/records/{i}");
            let Some(collection) = item.get("collection").and_then(Value::as_str).filter(|c| !c.is_empty()) else {
                problems.push(problem(format!("{at}/collection"), "names a collection"));
                continue;
            };
            let id = item.get("id").filter(|v| !v.is_null()).cloned();
            let filter = item.get("filter").and_then(Value::as_object).cloned();
            let limit = item.get("limit").filter(|v| !v.is_null()).cloned();
            match (&id, &filter) {
                (Some(_), Some(_)) => problems.push(problem(&at, "names an id or a filter, not both")),
                (None, None) => problems.push(problem(&at, "names an id or a filter")),
                _ => {}
            }
            if let Some(id) = &id {
                match marker(id) {
                    Some(_) => check(id, Position::Id, &format!("{at}/id"), &mut problems),
                    None if ParamType::Uuid.admits(id) => {}
                    None => problems.push(problem(
                        format!("{at}/id"),
                        "must be a record id, a UUID, or a parameter marker",
                    )),
                }
            }
            match (&filter, &limit) {
                (Some(_), None) => problems.push(problem(format!("{at}/limit"), "is required with a filter")),
                (None, Some(_)) => problems.push(problem(format!("{at}/limit"), "belongs to a filter selector")),
                _ => {}
            }
            if let Some(limit) = &limit {
                if marker(limit).is_some() {
                    check(limit, Position::Limit, &format!("{at}/limit"), &mut problems);
                } else if !limit.as_u64().is_some_and(|n| n >= 1) {
                    problems.push(problem(format!("{at}/limit"), "must be a whole number of at least 1"));
                }
            }
            if let Some(filter) = &filter {
                for (field, operand) in filter {
                    let pointer = format!("{at}/filter/{field}");
                    match operand {
                        Value::Object(ops) if marker(operand).is_none() => {
                            for (op, value) in ops {
                                check(value, Position::Operand, &format!("{pointer}/{op}"), &mut problems);
                            }
                        }
                        other => check(other, Position::Operand, &pointer, &mut problems),
                    }
                }
            }
            records.push(RecordSelector {
                collection: collection.to_owned(),
                id,
                filter,
                sort: strings(item.get("sort"), &format!("{at}/sort"), &mut problems),
                limit,
                fields: strings(item.get("fields"), &format!("{at}/fields"), &mut problems),
            });
        }

        let total = settings.len() + config.len() + records.len();
        if total > max_selectors {
            problems.push(problem(
                base,
                format!("names {total} selectors; at most {max_selectors}"),
            ));
        }
        if problems.is_empty() {
            Ok(Self {
                params,
                settings,
                config,
                records,
            })
        } else {
            Err(problems)
        }
    }

    /// The parameter values of a capture: the supplied ones, else defaults (R9 step 1).
    ///
    /// # Errors
    /// A missing required parameter, a value of the wrong type or an undeclared name, each at
    /// `/data/attributes/params/<name>`.
    pub fn arguments(&self, supplied: &Map<String, Value>) -> Result<BTreeMap<String, Value>, Vec<Problem>> {
        let mut out = BTreeMap::new();
        let mut problems = Vec::new();
        for name in supplied.keys().filter(|n| !self.params.iter().any(|p| &p.name == *n)) {
            problems.push(problem(
                format!("/data/attributes/params/{name}"),
                "is not a parameter of the spec",
            ));
        }
        for param in &self.params {
            let at = format!("/data/attributes/params/{}", param.name);
            match supplied
                .get(&param.name)
                .filter(|v| !v.is_null())
                .or(param.default.as_ref())
            {
                Some(value) if param.kind.admits(value) => {
                    out.insert(param.name.clone(), value.clone());
                }
                Some(_) => problems.push(problem(at, "is not of the parameter's type")),
                None if param.required => problems.push(problem(at, "is required")),
                None => {}
            }
        }
        if problems.is_empty() { Ok(out) } else { Err(problems) }
    }

    /// The names of the collections the records name, for the save-time reference check (R5).
    pub fn collections(&self) -> BTreeSet<&str> {
        self.records.iter().map(|r| r.collection.as_str()).collect()
    }
}

/// A record selector with every marker replaced.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundRecords {
    /// The collection.
    pub collection: String,
    /// The one record's id.
    pub id: Option<String>,
    /// The list query's parameters (`filter[..]`, `sort`, `page[size]`, `fields[..]`).
    pub query: Vec<(String, String)>,
    /// The most rows (for a filter selector).
    pub limit: Option<u64>,
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn resolve<'v>(value: &'v Value, args: &'v BTreeMap<String, Value>) -> Option<&'v Value> {
    match marker(value) {
        Some(name) => args.get(name),
        None => Some(value),
    }
}

impl RecordSelector {
    /// The selector with `args` in place of its markers. A marker whose optional parameter was
    /// not supplied drops its filter operand.
    pub fn bind(&self, args: &BTreeMap<String, Value>) -> BoundRecords {
        let id = self.id.as_ref().and_then(|v| resolve(v, args)).map(scalar);
        let limit = self
            .limit
            .as_ref()
            .and_then(|v| resolve(v, args))
            .and_then(Value::as_u64);
        let mut query = Vec::new();
        for (field, operand) in self.filter.iter().flatten() {
            let ops: Vec<(Option<&str>, &Value)> = match operand {
                Value::Object(ops) if marker(operand).is_none() => {
                    ops.iter().map(|(k, v)| (Some(k.as_str()), v)).collect()
                }
                other => vec![(None, other)],
            };
            for (op, value) in ops {
                let Some(value) = resolve(value, args) else { continue };
                let name = match op {
                    Some(op) => format!("filter[{field}][{op}]"),
                    None => format!("filter[{field}]"),
                };
                query.push((name, scalar(value)));
            }
        }
        if !self.sort.is_empty() {
            query.push(("sort".to_owned(), self.sort.join(",")));
        }
        if let Some(limit) = limit {
            query.push(("page[size]".to_owned(), limit.to_string()));
        }
        if !self.fields.is_empty() {
            query.push((format!("fields[{}]", self.collection), self.fields.join(",")));
        }
        BoundRecords {
            collection: self.collection.clone(),
            id,
            query,
            limit,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn attributes(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn marker_types() {
        let ok = attributes(json!({
            "params": [
                {"name": "day", "type": "date", "required": true},
                {"name": "rate", "type": "uuid"},
                {"name": "n", "type": "integer", "default": 10}
            ],
            "records": [
                {"collection": "rates", "filter": {"validFrom": {"lte": {"param": "day"}}}, "sort": ["-validFrom"], "limit": {"param": "n"}},
                {"collection": "rates", "id": {"param": "rate"}}
            ]
        }));
        assert!(Spec::parse(&ok, 50).is_ok());

        let wrong = attributes(json!({
            "params": [{"name": "day", "type": "date"}, {"name": "n", "type": "string"}],
            "records": [
                {"collection": "c", "id": {"param": "day"}},
                {"collection": "c", "filter": {"x": {"param": "nope"}}, "limit": {"param": "n"}},
                {"collection": "c", "filter": {"x": 1}}
            ]
        }));
        let problems = Spec::parse(&wrong, 50).unwrap_err();
        let at: Vec<&str> = problems.iter().map(|p| p.pointer.as_str()).collect();
        assert!(at.contains(&"/data/attributes/records/0/id"));
        assert!(at.contains(&"/data/attributes/records/1/filter/x"));
        assert!(at.contains(&"/data/attributes/records/1/limit"));
        assert!(at.contains(&"/data/attributes/records/2/limit"));
    }

    #[test]
    fn selector_count_is_bounded() {
        let many = attributes(json!({"settings": [{"key": "a"}, {"key": "b"}, {"prefix": "c."}]}));
        assert!(Spec::parse(&many, 3).is_ok());
        assert_eq!(Spec::parse(&many, 2).unwrap_err()[0].pointer, "/data/attributes");
    }

    #[test]
    fn arguments_default_check_and_refuse() {
        let spec = Spec::parse(
            &attributes(json!({"params": [
                {"name": "day", "type": "date", "required": true},
                {"name": "n", "type": "integer", "default": 5}
            ]})),
            50,
        )
        .unwrap();
        let args = spec.arguments(&attributes(json!({"day": "2026-12-01"}))).unwrap();
        assert_eq!(args["n"], json!(5));
        let bad = spec
            .arguments(&attributes(json!({"day": "tomorrow", "extra": 1})))
            .unwrap_err();
        assert_eq!(bad.len(), 2);
        assert!(spec.arguments(&Map::new()).is_err());
    }

    #[test]
    fn bind_builds_the_list_query() {
        let spec = Spec::parse(
            &attributes(json!({
                "params": [{"name": "day", "type": "date", "required": true}, {"name": "n", "type": "integer", "default": 7}],
                "records": [{"collection": "rates", "filter": {"validFrom": {"lte": {"param": "day"}}, "kind": "fx"},
                             "sort": ["-validFrom"], "limit": {"param": "n"}, "fields": ["rate"]}]
            })),
            50,
        )
        .unwrap();
        let args = spec.arguments(&attributes(json!({"day": "2026-12-01"}))).unwrap();
        let bound = spec.records[0].bind(&args);
        assert_eq!(bound.limit, Some(7));
        assert!(
            bound
                .query
                .contains(&("filter[validFrom][lte]".to_owned(), "2026-12-01".to_owned()))
        );
        assert!(bound.query.contains(&("filter[kind]".to_owned(), "fx".to_owned())));
        assert!(bound.query.contains(&("sort".to_owned(), "-validFrom".to_owned())));
        assert!(bound.query.contains(&("page[size]".to_owned(), "7".to_owned())));
        assert!(bound.query.contains(&("fields[rates]".to_owned(), "rate".to_owned())));
    }
}
