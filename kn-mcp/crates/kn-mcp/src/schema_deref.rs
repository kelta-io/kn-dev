//! Where a `$ref` of an embedded kn-protocol document points ([`Resolver`]; kn-dev spec p5/15 C4,
//! p8/05 C3). `describe.rs` bundles the schemas with it (kn-dev spec p8/41 R6). `inline`, which
//! replaces every `$ref` by its target, is kept for the tests that compare the bundled schemas with
//! whole copies.

use serde_json::{Map, Value};

/// References nested deeper than this (a `$ref` inside a `$ref`'s target, and so on) are a contract
/// error: the contracts nest a few levels. Plain object nesting does not count.
#[cfg(test)]
pub const MAX_DEPTH: usize = 32;

/// Where a `$ref` points in a document set.
pub trait Resolver {
    /// The target of `reference` met in the document `base`: the target's own base (for the
    /// references inside it) and the target. `None` for a reference the set does not hold.
    fn resolve(&self, reference: &str, base: &'static str) -> Option<(&'static str, &Value)>;
}

/// How a cycle and a schema's own identifiers are treated.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// A reference already being inlined (a recursive schema) becomes `{}` (any value: the
    /// platform still checks the request) instead of failing the whole copy.
    pub open_cycles: bool,
    /// Drop `$id`, `$schema` and `$comment` from the copy: an inlined schema's `$id` would change
    /// the base of nothing, and some clients reject a nested `$schema`.
    pub drop_identifiers: bool,
}

#[cfg(test)]
const IDENTIFIERS: [&str; 3] = ["$id", "$schema", "$comment"];

/// `node` of document `base` with every `$ref` replaced by its target; the `$ref`'s sibling
/// keywords (a `description`) are kept over the target's. `None` for a reference the set does not
/// hold, or a nesting deeper than [`MAX_DEPTH`].
#[cfg(test)]
pub fn inline(
    node: &Value,
    base: &'static str,
    resolver: &dyn Resolver,
    options: Options,
) -> Option<Value> {
    let mut stack = Vec::new();
    walk(node, base, resolver, options, 0, &mut stack)
}

#[cfg(test)]
fn walk(
    node: &Value,
    base: &'static str,
    resolver: &dyn Resolver,
    options: Options,
    depth: usize,
    stack: &mut Vec<String>,
) -> Option<Value> {
    if depth > MAX_DEPTH {
        return None;
    }
    match node {
        Value::Object(members) => {
            let reference = members.get("$ref").and_then(Value::as_str);
            let mut out = match reference {
                Some(reference) => {
                    let (target_base, target) = resolver.resolve(reference, base)?;
                    let key = format!("{target_base}\u{0}{reference}");
                    if stack.contains(&key) {
                        if !options.open_cycles {
                            return None;
                        }
                        Map::new()
                    } else {
                        stack.push(key);
                        let inlined =
                            walk(target, target_base, resolver, options, depth + 1, stack);
                        stack.pop();
                        match inlined? {
                            Value::Object(target) => target,
                            _ => return None,
                        }
                    }
                }
                None => Map::new(),
            };
            for (key, value) in members {
                if key == "$ref"
                    || (options.drop_identifiers && IDENTIFIERS.contains(&key.as_str()))
                {
                    continue;
                }
                out.insert(
                    key.clone(),
                    walk(value, base, resolver, options, depth, stack)?,
                );
            }
            if options.drop_identifiers {
                for keyword in IDENTIFIERS {
                    out.remove(keyword);
                }
            }
            Some(Value::Object(out))
        }
        Value::Array(items) => items
            .iter()
            .map(|item| walk(item, base, resolver, options, depth, stack))
            .collect::<Option<Vec<Value>>>()
            .map(Value::Array),
        other => Some(other.clone()),
    }
}

/// Whether `value` holds a `$ref` anywhere.
#[cfg(test)]
pub fn has_ref(value: &Value) -> bool {
    match value {
        Value::Object(members) => members.contains_key("$ref") || members.values().any(has_ref),
        Value::Array(items) => items.iter().any(has_ref),
        _ => false,
    }
}

/// A set of named files whose references are `<file>#<pointer>`, `<file>` resolved by its last
/// path segment (kn-protocol's config schemas, spec p5/15 C4).
pub struct Files(pub &'static [(&'static str, Value)]);

impl Resolver for Files {
    fn resolve(&self, reference: &str, base: &'static str) -> Option<(&'static str, &Value)> {
        let (file, pointer) = reference.split_once('#').unwrap_or((reference, ""));
        let target = if file.is_empty() {
            base
        } else {
            let name = file.rsplit('/').next()?;
            self.0
                .iter()
                .map(|(n, _)| *n)
                .find(|known| *known == name)?
        };
        let document = self.0.iter().find(|(n, _)| *n == target).map(|(_, v)| v)?;
        Some((target, document.pointer(pointer)?))
    }
}

/// `agent-tools.json`'s `components` (spec p8/05 C1): every reference is a key of the map.
pub struct Components<'a>(pub &'a Map<String, Value>);

impl Resolver for Components<'_> {
    fn resolve(&self, reference: &str, _base: &'static str) -> Option<(&'static str, &Value)> {
        Some(("components", self.0.get(reference)?))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Kn-dev spec p8/41 R6: the config tools' contracts hold every definition they share once,
    /// and no top-level combinator.
    #[test]
    fn config_schemas_are_bundled() {
        for contract in [
            crate::config_schema::plan_input(),
            crate::config_schema::apply_input(),
            crate::config_schema::export_input(),
        ] {
            let schema = contract.schema();
            assert!(schema.is_object(), "{schema}");
            for keyword in crate::config_schema::TOP_LEVEL_COMBINATORS {
                assert!(schema.get(keyword).is_none(), "{keyword}");
            }
        }
        // The plan's bundle is bundle.v1's BundleRequest, from the other file.
        let plan = crate::config_schema::plan_input().schema();
        let bundle = &plan["properties"]["bundle"];
        let defs = plan["$defs"].as_object().unwrap();
        assert!(
            crate::describe::opened(bundle, defs)["properties"].is_object(),
            "{bundle}"
        );
    }

    /// An identifier is kept when no option drops it.
    #[test]
    fn identifiers_are_kept_by_default() {
        // A config schema keeps its identifiers as before (no option is set for them).
        let files = Files(&[]);
        let copy = inline(
            &json!({"$comment": "x", "type": "string"}),
            "f",
            &files,
            Options::default(),
        )
        .unwrap();
        assert_eq!(copy, json!({"$comment": "x", "type": "string"}));
    }

    /// C3: an operation schema's references are inlined from the components, each `$id` and
    /// `$schema` dropped, a sibling `description` kept and a recursive reference opened.
    #[test]
    fn operation_schemas_inline() {
        let components = json!({
            "a.json#": {"$id": "https://x/a.json", "$schema": "s", "type": "object",
                "properties": {"b": {"$ref": "a.json#/$defs/b", "description": "Kept."}, "self": {"$ref": "a.json#"}},
                "$defs": {"b": {"type": "string", "description": "Lost."}}},
            "a.json#/$defs/b": {"type": "string", "description": "Lost."}
        });
        let map = components.as_object().unwrap();
        let options = Options {
            open_cycles: true,
            drop_identifiers: true,
        };
        let schema = inline(
            &json!({"$ref": "a.json#"}),
            "components",
            &Components(map),
            options,
        )
        .unwrap();
        assert!(!has_ref(&schema), "{schema}");
        assert!(schema.get("$id").is_none() && schema.get("$schema").is_none());
        assert_eq!(
            schema.pointer("/properties/b/description"),
            Some(&json!("Kept."))
        );
        assert_eq!(schema.pointer("/properties/self"), Some(&json!({})));
        let closed = Options {
            open_cycles: false,
            drop_identifiers: true,
        };
        assert!(
            inline(
                &json!({"$ref": "a.json#"}),
                "components",
                &Components(map),
                closed
            )
            .is_none()
        );
        assert!(
            inline(
                &json!({"$ref": "missing#"}),
                "components",
                &Components(map),
                options
            )
            .is_none()
        );
    }
}
