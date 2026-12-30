//! A value format as p8/14 admits it: `value-format.v1`'s shape and the members its kind takes.

use std::sync::LazyLock;

use core_catalogs::document_schema::{Resources, is_valid};
use serde_json::Value;

const ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/ui/value-format.v1.schema.json";

static SCHEMA: LazyLock<Resources> = LazyLock::new(|| {
    let schema: Value =
        serde_json::from_str(include_str!("../../../schemas/ui/value-format.v1.schema.json")).unwrap_or(Value::Null);
    Resources::new([&schema])
});

/// Whether `format` is a value format.
pub(crate) fn valid(format: &Value) -> bool {
    SCHEMA
        .get(ID)
        .is_some_and(|schema| is_valid(&SCHEMA, ID, schema, format))
        && core_views::value_format::problems(format).is_empty()
}
