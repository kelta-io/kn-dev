//! Bounded, canonical text conversion independent of serde_json map feature unification.
use std::io::Write;

use serde::Serialize;
use serde_json::Value as Json;

use crate::error::Result;
use crate::limits::{Budget, exceeded};
use crate::value::Value;

struct Writer<'a> {
    bytes: Vec<u8>,
    budget: &'a mut Budget,
}
impl Write for Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.budget.output(bytes.len()).map_err(std::io::Error::other)?;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn input_text<'a>(value: &'a Value, budget: &mut Budget) -> Result<std::borrow::Cow<'a, str>> {
    if let Value::Text(text) = value {
        budget.work(text.len())?;
        return Ok(std::borrow::Cow::Borrowed(text));
    }
    to_text(value, budget).map(std::borrow::Cow::Owned)
}

pub(crate) fn to_text(value: &Value, budget: &mut Budget) -> Result<String> {
    if let Value::Json(json) = value {
        return canonical_json(json, budget);
    }
    if let Value::Text(text) = value {
        budget.output(text.len())?;
        budget.work(text.len())?;
        return Ok(text.to_string());
    }
    let text = crate::coerce::to_text(value);
    budget.output(text.len())?;
    Ok(text)
}

pub(crate) fn canonical_json(value: &Json, budget: &mut Budget) -> Result<String> {
    enum Task<'a> {
        Value(&'a Json, usize),
        String(&'a str),
        Raw(&'static [u8]),
    }
    let mut tasks = vec![Task::Value(value, 0)];
    let mut writer = Writer {
        bytes: Vec::new(),
        budget,
    };
    while let Some(task) = tasks.pop() {
        writer.budget.work(1)?;
        match task {
            Task::Raw(raw) => writer.write_all(raw).map_err(|_| exceeded())?,
            Task::String(text) => {
                writer.budget.work(text.len())?;
                text.serialize(&mut serde_json::Serializer::new(&mut writer))
                    .map_err(|_| exceeded())?;
            }
            Task::Value(Json::Array(values), depth) => {
                if depth > 512 {
                    return Err(exceeded());
                }
                writer.budget.work(values.len())?;
                writer.write_all(b"[").map_err(|_| exceeded())?;
                tasks.push(Task::Raw(b"]"));
                for (i, value) in values.iter().enumerate().rev() {
                    tasks.push(Task::Value(value, depth + 1));
                    if i > 0 {
                        tasks.push(Task::Raw(b","));
                    }
                }
            }
            Task::Value(Json::Object(values), depth) => {
                if depth > 512 {
                    return Err(exceeded());
                }
                writer.budget.work(values.len())?;
                let mut entries: Vec<_> = values.iter().collect();
                entries.sort_unstable_by_key(|(left, _)| *left);
                writer.write_all(b"{").map_err(|_| exceeded())?;
                tasks.push(Task::Raw(b"}"));
                for (i, (key, value)) in entries.into_iter().enumerate().rev() {
                    tasks.push(Task::Value(value, depth + 1));
                    tasks.push(Task::Raw(b":"));
                    tasks.push(Task::String(key));
                    if i > 0 {
                        tasks.push(Task::Raw(b","));
                    }
                }
            }
            Task::Value(value, depth) => {
                if depth > 512 {
                    return Err(exceeded());
                }
                if let Json::Number(number) = value {
                    let text = crate::json_number::canonical(number, writer.budget)?;
                    writer.write_all(text.as_bytes()).map_err(|_| exceeded())?;
                    continue;
                }
                if let Json::String(text) = value {
                    writer.budget.work(text.len())?;
                }
                value
                    .serialize(&mut serde_json::Serializer::new(&mut writer))
                    .map_err(|_| exceeded())?;
            }
        }
    }
    String::from_utf8(writer.bytes).map_err(|_| exceeded())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::Limits;
    use std::sync::Arc;

    #[test]
    fn canonical_json_sorts_keys_and_enforces_output_before_writing() {
        let value = Value::Json(Arc::new(serde_json::json!({"z": [1, "x"], "a": true})));
        let mut budget = Budget::new(Limits::default()).unwrap();
        assert_eq!(to_text(&value, &mut budget).unwrap(), "{\"a\":true,\"z\":[1,\"x\"]}");
        let mut budget = Budget::new(Limits {
            max_output_bytes: 5,
            ..Limits::default()
        })
        .unwrap();
        assert!(to_text(&value, &mut budget).is_err());
    }
}
