//! Kn-dev spec p9/09 R24, R25 (C11: core resolves node policy, kn-identity decides): each live
//! assignment of a user-lookup answer carries `orgNodePath` (the assignment's node and its
//! ancestors, nearest first, the root last) and `signInPolicy`, the node-scoped identity settings
//! combined along the tenant and that path by each definition's `combine` (kn-settings
//! `View::with_nodes`), never a profile or user value. The path is read in the lookup's
//! `TenantTx`; the values are the tenant's settings view, fed only by `ConfigChanged` (rule 3), as
//! the sign-in data's branding reads them (spec p9/08 R14). A root assignment's path is `[root]`
//! and its policy the tenant's.

use kn_db::TenantTx;
use kn_settings::View;
use serde_json::{Value, json};
use uuid::Uuid;

/// `identity.sign-in.allowed-methods` (R24): `intersect`, org-node only.
pub const ALLOWED_METHODS: &str = "identity.sign-in.allowed-methods";
/// `identity.mfa.required` (R24): `any`, org-node only.
pub const MFA_REQUIRED: &str = "identity.mfa.required";

/// The `password` members of `signInPolicy`, their keys and the defaults kn-identity's packaged
/// definitions hold (used only when a key is not defined at all).
const PASSWORD: &[(&str, &str)] = &[
    ("minLength", "identity.password.min-length"),
    (
        "requiredCharacterClasses",
        "identity.password.required-character-classes",
    ),
    ("historyDepth", "identity.password.history-depth"),
    ("maxAgeDays", "identity.password.max-age-days"),
    ("dictionaryCheck", "identity.password.dictionary-check"),
    ("personalDataCheck", "identity.password.personal-data-check"),
];

/// The packaged default of a `password` member.
fn password_default(member: &str) -> Value {
    match member {
        "minLength" => json!(15),
        "requiredCharacterClasses" => json!([]),
        "historyDepth" => json!(3),
        "maxAgeDays" => json!(0),
        _ => json!(true),
    }
}

/// The most path entries an answer carries (the schema's `maxItems`).
pub const MAX_PATH: i64 = 64;

/// The path of `node` in `tx`'s tenant, nearest first, the root (the tenant's id) last; `[root]`
/// for the root itself or a node that is not the tenant's.
pub async fn path_of(tx: &mut TenantTx<'_>, node: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    let root = tx.tenant().as_uuid();
    if node == root {
        return Ok(vec![root]);
    }
    let mut path: Vec<Uuid> = sqlx::query_scalar(
        "SELECT ancestor_id FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = $2 \
         ORDER BY depth LIMIT $3",
    )
    .bind(root)
    .bind(node)
    .bind(MAX_PATH)
    .fetch_all(tx.conn())
    .await?;
    path.retain(|id| *id != root);
    path.push(root);
    Ok(path)
}

/// `signInPolicy` at a node: `view` is the tenant's view with the node's path
/// ([`View::with_nodes`]), so each key is its combined value.
pub fn policy(view: &View) -> Value {
    let allowed: Option<Vec<String>> = view.get_or(ALLOWED_METHODS, None);
    let mfa: bool = view.get_or(MFA_REQUIRED, false);
    let mut password = serde_json::Map::new();
    for (member, key) in PASSWORD {
        let value: Value = view
            .get::<Value>(key)
            .ok()
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| password_default(member));
        password.insert((*member).to_owned(), value);
    }
    json!({"allowedMethods": allowed, "mfaRequired": mfa, "password": password})
}

/// Adds `orgNodePath` and `signInPolicy` to each member of `doc`'s `assignments`.
pub async fn annotate(tx: &mut TenantTx<'_>, tenant: &View, doc: &mut Value) -> Result<(), sqlx::Error> {
    let Some(assignments) = doc.get_mut("assignments").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for assignment in assignments {
        let Some(node) = assignment
            .get("orgNodeId")
            .and_then(Value::as_str)
            .and_then(|n| n.parse::<Uuid>().ok())
        else {
            continue;
        };
        let path = path_of(tx, node).await?;
        let policy = policy(&tenant.clone().with_nodes(path.clone()));
        if let Some(object) = assignment.as_object_mut() {
            object.insert("orgNodePath".to_owned(), json!(path));
            object.insert("signInPolicy".to_owned(), policy);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R25: every `password` member has a packaged default, so the answer is complete even
    /// before kn-identity's definitions load.
    #[test]
    fn every_password_member_has_a_default() {
        for (member, key) in PASSWORD {
            assert!(key.starts_with("identity.password."));
            assert!(!password_default(member).is_null());
        }
    }
}
