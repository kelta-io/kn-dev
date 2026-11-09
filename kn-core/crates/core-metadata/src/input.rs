//! Input-only attributes (spec p3/05 C3): values a write accepts that no stage of the pipeline
//! may see. The route takes them out of the body before the field gate, the body parser and the
//! pipeline run, holds them as [`Secret`]s, and hands them to the write on a request-local
//! pipeline clone ([`crate::Pipeline::with_input_only`]). Only the hooks the collection's
//! extension binds read them; the stored record, its events, its history and its echo never
//! hold them.
//!
//! A hook reports what the route must add to the answer's `meta` (`secretCleared`) through
//! [`InputOnly::report`].

use std::collections::BTreeMap;
use std::sync::Mutex;

use kn_config::Secret;
use serde_json::{Map, Value};

/// The input-only values of one write of one collection.
pub struct InputOnly {
    collection: String,
    values: BTreeMap<String, Secret<Value>>,
    reported: Mutex<Map<String, Value>>,
}

impl std::fmt::Debug for InputOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputOnly")
            .field("collection", &self.collection)
            .field("supplied", &self.values.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl InputOnly {
    /// The values `values` (by attribute name) of a write of `collection`. A JSON `null` is a
    /// value: it asks the write to clear.
    pub fn new(collection: impl Into<String>, values: BTreeMap<String, Secret<Value>>) -> Self {
        Self {
            collection: collection.into(),
            values,
            reported: Mutex::new(Map::new()),
        }
    }

    /// The collection the values were sent to.
    pub fn collection(&self) -> &str {
        &self.collection
    }

    /// The value sent for `name`; `None` when the body omitted it.
    pub fn get(&self, name: &str) -> Option<&Secret<Value>> {
        self.values.get(name)
    }

    /// Whether the body sent `name`, `null` included.
    pub fn supplied(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// Whether the body sent none.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Adds `key` to the answer's `meta`. A later report of one key replaces the earlier.
    pub fn report(&self, key: &str, value: Value) {
        if let Ok(mut reported) = self.reported.lock() {
            reported.insert(key.to_owned(), value);
        }
    }

    /// What the hooks reported, for the answer's `meta`.
    pub fn reported(&self) -> Map<String, Value> {
        self.reported.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debug_names_the_attributes_and_never_a_value() {
        let input = InputOnly::new(
            "credentials",
            BTreeMap::from([("secret".to_owned(), Secret::new(json!({"token": "canary-value"})))]),
        );
        let shown = format!("{input:?}");
        assert!(shown.contains("secret"));
        assert!(!shown.contains("canary-value"));
    }

    #[test]
    fn null_is_supplied_and_absence_is_not() {
        let input = InputOnly::new(
            "credentials",
            BTreeMap::from([("secret".to_owned(), Secret::new(Value::Null))]),
        );
        assert!(input.supplied("secret"));
        assert!(input.get("secret").is_some_and(|v| v.expose().is_null()));
        assert!(!input.supplied("other"));
    }

    #[test]
    fn a_report_reaches_the_meta() {
        let input = InputOnly::new("credentials", BTreeMap::new());
        input.report("secretCleared", Value::Bool(true));
        assert_eq!(input.reported().get("secretCleared"), Some(&Value::Bool(true)));
    }
}
