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
        }
    }
}
