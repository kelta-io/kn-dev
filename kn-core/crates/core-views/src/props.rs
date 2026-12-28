//! Prop checks that rest on a descriptor's schema alone, tested on the seeded catalog: the
//! catalog's props schema is the check (`value::check`), so no prop has a rule of its own here.

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::value::{Mismatch, check};

    /// `kn.record-form`'s props schema from the seeded components catalog.
    fn record_form_props() -> Value {
        let records: Value =
            serde_json::from_str(include_str!("../../../metadata/system/records/components.json")).expect("components");
        records["records"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["key"] == "kn.record-form")
            .map(|row| row["propsSchema"].clone())
            .expect("kn.record-form")
    }

    /// The pointers of every mismatch.
    fn mismatches(props: &Value) -> Vec<String> {
        let mut out: Vec<Mismatch> = Vec::new();
        check(
            &crate::pattern::Patterns::default(),
            &record_form_props(),
            props,
            "",
            &mut |_, _, _| false,
            &mut out,
        );
        out.into_iter().map(|mismatch| mismatch.pointer).collect()
    }

    /// Kn-dev spec p9/13 R14: `fieldControls.<field>.choicesFrom` is one literal named list of the
    /// workspace's API, `^/api/[a-z][a-z0-9-]*$`: no query, no parameter, no second segment, no
    /// module path, no other origin. kn-ui-core's egress checks it again (`choices_path`).
    #[test]
    fn choices_from_is_a_literal_api_path() {
        let props = |choices: &str| {
            json!({"collection": "org-assignments",
                "fieldControls": {"profile": {"choicesFrom": choices, "choicesLabel": "name"}}})
        };
        assert!(mismatches(&props("/api/assignable-profiles")).is_empty());
        for refused in [
            "/api/assignable-profiles?filter[x]=1",
            "/api/profiles/1",
            "/api/Profiles",
            "/api/",
            "/modules/acme/list",
            "https://a.example/api/profiles",
            "//a.example/api/profiles",
            "/api/../users",
            "api/profiles",
        ] {
            let found = mismatches(&props(refused));
            assert_eq!(found.len(), 1, "{refused}: {found:?}");
            assert_eq!(found[0], "/fieldControls/profile/choicesFrom", "{refused}");
        }
        // A binding is not a literal path: the prop takes no `x-kn-bindable`, so an object is a
        // wrong type.
        let bound = json!({"collection": "org-assignments",
            "fieldControls": {"profile": {"choicesFrom": {"$state": "path"}}}});
        assert_eq!(mismatches(&bound).len(), 1);
    }
}
