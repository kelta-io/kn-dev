//! The `event-types` catalog (spec p2/11): the package records are data; the writer's closed list
//! is `kn_audit::catalog`, and kn-protocol owns the file both come from.

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use serde_json::{Value, json};

    const RECORDS: &str = include_str!("../../../metadata/system/records/event-types.json");

    #[test]
    fn package_records_match_protocol_catalog() {
        let file: Value = serde_json::from_str(RECORDS).unwrap();
        let records = file["records"].as_array().unwrap();
        let entries = kn_audit::catalog::file_entries().unwrap();
        assert_eq!(records.len(), entries.len());
        for entry in entries {
            let record = records
                .iter()
                .find(|record| record["name"] == entry.event_type.as_str())
                .unwrap_or_else(|| panic!("{} has no record", entry.event_type));
            let name = &entry.event_type;
            assert_eq!(record["category"], json!(entry.category), "{name}");
            assert_eq!(record["scope"], json!(entry.scope), "{name}");
            assert_eq!(record["producers"], json!(entry.producers), "{name}");
            assert_eq!(record["audit"], json!(entry.audit), "{name}");
            if entry.audit {
                assert_eq!(record["severity"], json!(entry.severity.unwrap().as_str()), "{name}");
                assert_eq!(record["detailsSchema"], json!(entry.details_schema), "{name}");
            }
            let stored = record.get("lane").and_then(Value::as_str);
            assert_eq!(stored, entry.lane.map(|lane| lane.as_str()), "{name}");
            // Spec p3/09 C2: a flow may start on a triggerable entry's events.
            let triggerable = record.get("triggerable").and_then(Value::as_bool).unwrap_or(false);
            assert_eq!(triggerable, entry.triggerable, "{name}");
            let permission = record.get("readPermission").and_then(Value::as_str);
            assert_eq!(permission, entry.read_permission.as_deref(), "{name}");
            assert_eq!(record.get("inputSchema"), entry.input_schema.as_ref(), "{name}");
        }
    }

    /// Spec p3/09 C2: a triggerable entry's `inputSchema` is its payload's schema with `details`
    /// the entry's `detailsSchema`, no id in it a stored UUID (spec p10/09 R37), in the JSON Schema subset kn-core validates (no `oneOf`).
    #[test]
    fn input_schema_is_the_payload_with_its_details() {
        let file: Value = serde_json::from_str(RECORDS).unwrap();
        let records = file["records"].as_array().unwrap();
        let triggerable: Vec<&Value> = records.iter().filter(|r| r["triggerable"] == json!(true)).collect();
        assert_eq!(triggerable.len(), 25);
        for record in triggerable {
            let name = record["name"].as_str().unwrap();
            let schema = &record["inputSchema"];
            assert_eq!(schema["type"], json!("object"), "{name}");
            let details = |schema: &Value| -> Option<Vec<String>> {
                Some(schema.get("properties")?.as_object()?.keys().cloned().collect())
            };
            assert_eq!(
                details(&schema["properties"]["details"]),
                details(&record["detailsSchema"]),
                "{name}"
            );
            assert!(!schema.to_string().contains("\"uuid\""), "{name}: a stored UUID");
            assert!(!schema.to_string().contains("\"oneOf\""), "{name}: outside the subset");
            assert!(record["readPermission"].is_string(), "{name}");
        }
        for record in records.iter().filter(|r| r["triggerable"] != json!(true)) {
            assert!(
                record.get("inputSchema").is_none_or(Value::is_null),
                "{}",
                record["name"]
            );
        }
    }
}
