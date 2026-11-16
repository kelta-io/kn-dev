//! Packaged message templates (kn-dev spec p4/07 C29): a module may ship `message-templates` rows
//! (`moduleWrite: user`, written as the consenting admin with provenance, so the tenant may edit
//! them and an upgrade keeps the edits). Each packaged template's `key` is in the module's
//! namespace: the module id with `-` written `_`, then a dot (`acc_example.welcome`). Any other key
//! is the blocker `MODULE_TEMPLATE_KEY_NOT_OWN` with `meta.type`, `meta.key` and `meta.file`. The
//! apply writes nothing of its own: the rows are the package's.

use serde_json::{Value, json};

use super::Planned;
use crate::installs::Finding;
use crate::plan::Items;

/// The config type of a template.
pub const MESSAGE_TEMPLATES: &str = "message-templates";

/// The prefix of a module's template keys: `acc-example` → `acc_example.`.
pub fn key_prefix(module_id: &str) -> String {
    format!("{}.", module_id.replace('-', "_"))
}

/// Whether `key` is in `module_id`'s namespace: the prefix and at least one more character.
pub fn is_own(module_id: &str, key: &str) -> bool {
    let prefix = key_prefix(module_id);
    key.len() > prefix.len() && key.starts_with(&prefix)
}

/// The plan of a version's packaged templates.
pub fn plan(module_id: &str, items: &Items) -> Planned {
    let mut out = Planned::default();
    for (node, row) in items.items.iter().filter(|(node, _)| node.kind == MESSAGE_TEMPLATES) {
        let key = row.get("key").and_then(Value::as_str).unwrap_or_default();
        if is_own(module_id, key) {
            continue;
        }
        let file = items.files.get(node).cloned().unwrap_or_default();
        out.blockers.push(
            Finding::new(
                "MODULE_TEMPLATE_KEY_NOT_OWN",
                format!("A template of {module_id} is named {}<name>", key_prefix(module_id)),
            )
            .with_meta(json!({"type": MESSAGE_TEMPLATES, "key": key, "file": file})),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_metadata::graph::NodeId;

    use super::*;

    fn items(keys: &[&str]) -> Items {
        let mut items = Items::default();
        for key in keys {
            let node = NodeId::new(MESSAGE_TEMPLATES, &format!("{key}|en"));
            items
                .files
                .insert(node.clone(), "records/message-templates.json".to_owned());
            items.items.insert(
                node,
                json!({"key": key, "locale": "en", "name": "Welcome"})
                    .as_object()
                    .cloned()
                    .unwrap(),
            );
        }
        // Another type's row is not a template.
        let other = NodeId::new("flow-tools", "other.thing");
        items
            .items
            .insert(other, json!({"key": "other.thing"}).as_object().cloned().unwrap());
        items
    }

    #[test]
    fn key_must_be_the_modules() {
        assert_eq!(key_prefix("acc-example"), "acc_example.");
        let planned = plan(
            "acc-example",
            &items(&["acc_example.welcome", "acc_example.digest.weekly"]),
        );
        assert!(planned.blockers.is_empty(), "{:?}", planned.blockers);

        for key in [
            "welcome",
            "acc-example.welcome",
            "acc_example",
            "acc_example.",
            "acc_examplex.welcome",
            "other.welcome",
        ] {
            let planned = plan("acc-example", &items(&[key]));
            assert_eq!(planned.blockers.len(), 1, "{key}");
            let finding = &planned.blockers[0];
            assert_eq!(finding.code, "MODULE_TEMPLATE_KEY_NOT_OWN");
            assert_eq!(finding.pointer, None);
            let meta = finding.meta.as_ref().unwrap();
            assert_eq!(meta["key"], key);
            assert_eq!(meta["file"], "records/message-templates.json");
            assert_eq!(meta["type"], MESSAGE_TEMPLATES);
        }
    }
}
