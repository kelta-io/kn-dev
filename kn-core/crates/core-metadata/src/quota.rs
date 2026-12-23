//! The quota stage (kn-dev spec p2/06 → Enforcement: the quota stage): write stage 8b, after the
//! validator hooks and before the stamp. A `count` quota is data (a setting definition's `quota`
//! member); its rule here is that member, resolved against the collection it names. The
//! pipeline asks a [`QuotaRules`] for the rules of the collection written and for the tenant's
//! limit, so the map collection → quotas lives with the settings registry and changes only in
//! its `ConfigChanged` handler (rule 3).
//!
//! For a create, an update or a restore of a row, for each rule of its collection:
//!
//! 1. If the new row does not match `where`, skip. On an update, skip too when the stored row
//!    already matched with the same `per` value: the write adds nothing.
//! 2. Take a transaction-scoped advisory lock on (tenant, quota key, `per` value), so two
//!    concurrent consumes cannot both see room (C5).
//! 3. Read the limit; `None` (no limit) allows.
//! 4. Count the other matching rows (the same `per` value); at or above the limit, refuse with
//!    `409 QUOTA_EXCEEDED`.
//!
//! `Actor::Platform` writes (`migrate`, a package install, the converter) never run it.

pub mod member;
pub mod node;

use std::sync::Arc;

use core_model::Collection;
use futures::future::BoxFuture;
use kn_db::TenantId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::WriteError;
use crate::store::{self, Record, Tx};

/// The error code of a refused consume.
pub const QUOTA_EXCEEDED: &str = "QUOTA_EXCEEDED";

/// One `count` quota on a collection.
#[derive(Clone, Debug, PartialEq)]
pub struct QuotaRule {
    /// The setting key (`quota.max-users`).
    pub key: String,
    /// The setting's label, for the refusal's detail.
    pub label: String,
    /// The collection counted.
    pub collection: String,
    /// Field → the values a counted row's field holds.
    pub matching: Vec<(String, Vec<Value>)>,
    /// The field the limit applies to separately (`collectionId`).
    pub per: Option<String>,
    /// A `DATETIME` field: a row whose value is set and past does not count (kn-dev spec p5/11:
    /// an expired signup holds no seat).
    pub expires: Option<String>,
}

impl QuotaRule {
    /// Whether `record` counts: every listed field holds one of its values, and its `expires`
    /// value, when set, is in the future.
    pub fn matches(&self, record: &Record) -> bool {
        self.matching
            .iter()
            .all(|(field, values)| values.contains(record.get(field).unwrap_or(&Value::Null)))
            && self.unexpired(record)
    }

    fn unexpired(&self, record: &Record) -> bool {
        let Some(field) = &self.expires else {
            return true;
        };
        match record.get(field) {
            None | Some(Value::Null) => true,
            Some(Value::String(at)) => at
                .parse::<jiff::Timestamp>()
                .map_or(true, |at| at > jiff::Timestamp::now()),
            Some(_) => true,
        }
    }

    /// The `per` value of `record` (`Null` without `per`).
    pub fn per_value<'r>(&self, record: &'r Record) -> &'r Value {
        match &self.per {
            Some(per) => record.get(per).unwrap_or(&Value::Null),
            None => &Value::Null,
        }
    }

    /// Whether writing `after` over `before` (`None` on a create) adds to the usage: `after`
    /// counts, and `before` did not count with the same `per` value.
    pub fn adds(&self, before: Option<&Record>, after: &Record) -> bool {
        if !self.matches(after) {
            return false;
        }
        match before {
            Some(before) => !(self.matches(before) && self.per_value(before) == self.per_value(after)),
            None => true,
        }
    }
}

/// Where the quota stage reads its rules and the tenant's limits: kn-core's settings registry.
pub trait QuotaRules: Send + Sync {
    /// The `count` quotas on `collection`.
    fn rules(&self, collection: &str) -> Arc<[QuotaRule]>;

    /// `tenant`'s limit of `key`: `None` is no limit. An error fails the write (C11).
    fn limit<'a>(&'a self, tenant: TenantId, key: &'a str) -> BoxFuture<'a, Result<Option<i64>, WriteError>>;
    /// Runtime callback while a write owns its connection. DB-backed providers override
    /// this to read the same transaction instead of acquiring a cold-cache second pool slot.
    fn limit_in<'a>(&'a self, tx: &'a mut Tx<'_, '_>, key: &'a str) -> BoxFuture<'a, Result<Option<i64>, WriteError>> {
        Box::pin(async move {
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("quota requires a tenant".into()))?;
            self.limit(tenant, key).await
        })
    }
}

/// The advisory-lock key of one quota of one tenant (and `per` value).
fn lock_key(tenant: TenantId, rule: &QuotaRule, per: &Value) -> String {
    format!("kn.quota:{}:{}:{per}", tenant.as_uuid(), rule.key)
}

/// The refusal (spec p2/06 C6): `409 QUOTA_EXCEEDED` with `meta.quota`, `meta.limit`,
/// `meta.used` and, with `per`, `meta.parentId`.
pub fn exceeded(key: &str, label: &str, limit: i64, used: i64, parent: Option<&str>) -> WriteError {
    let mut meta = Map::new();
    meta.insert("quota".into(), json!(key));
    // Kn-dev spec p4/13 C6: the discriminator of a refusal; member quotas answer `member`.
    meta.insert("kind".into(), json!("tenant"));
    meta.insert("limit".into(), json!(limit));
    meta.insert("used".into(), json!(used));
    if let Some(parent) = parent {
        meta.insert("parentId".into(), json!(parent));
    }
    WriteError::Conflict {
        code: QUOTA_EXCEEDED,
        detail: format!("Quota '{label}' allows {limit}; {used} in use"),
        meta,
    }
}

/// Stage 8b for one write of `collection`: `before` on an update, `after` the row to store.
pub(crate) async fn check(
    rules: &dyn QuotaRules,
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    before: Option<&Record>,
    after: &Record,
) -> Result<(), WriteError> {
    let quotas = rules.rules(collection.name());
    if quotas.is_empty() {
        return Ok(());
    }
    let Some(tenant) = tx.tenant() else {
        return Ok(());
    };
    let own: Option<Uuid> = before
        .and_then(|b| b.get("id"))
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    for rule in quotas.iter() {
        if !rule.adds(before, after) {
            continue;
        }
        let per = rule.per_value(after).clone();
        store::advisory_lock(tx, &lock_key(tenant, rule, &per)).await?;
        let Some(limit) = rules.limit_in(tx, &rule.key).await? else {
            continue;
        };
        let mut fields = Vec::new();
        for (name, values) in &rule.matching {
            let field = collection.field(name).ok_or_else(|| {
                WriteError::Internal(format!("quota {}: {} has no field {name}", rule.key, collection.name()))
            })?;
            fields.push((field, values.clone()));
        }
        let per_values = [per.clone()];
        if let Some(name) = &rule.per {
            let field = collection.field(name).ok_or_else(|| {
                WriteError::Internal(format!("quota {}: {} has no field {name}", rule.key, collection.name()))
            })?;
            fields.push((field, per_values.to_vec()));
        }
        let matching: Vec<store::Matching<'_>> = fields.iter().map(|(f, v)| (*f, v.as_slice())).collect();
        let expires = match &rule.expires {
            Some(name) => Some(collection.field(name).ok_or_else(|| {
                WriteError::Internal(format!("quota {}: {} has no field {name}", rule.key, collection.name()))
            })?),
            None => None,
        };
        let used = store::count_unexpired(tx, collection, &matching, expires, own).await?;
        if used >= limit {
            // The parent as its resource names it (spec p10/09 R14).
            let target = rule.per.as_deref().and_then(|name| collection.field(name)?.target());
            let parent = per
                .as_str()
                .map(|id| target.map_or_else(|| id.to_owned(), |target| collection.prefixes.wire(target, id)));
            return Err(exceeded(&rule.key, &rule.label, limit, used, parent.as_deref()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn rule(per: Option<&str>) -> QuotaRule {
        QuotaRule {
            key: "quota.max-users".into(),
            label: "Users".into(),
            collection: "users".into(),
            matching: vec![
                ("userType".into(), vec![json!("INTERNAL")]),
                ("status".into(), vec![json!("ACTIVE"), json!("LOCKED")]),
            ],
            per: per.map(str::to_owned),
            expires: None,
        }
    }

    fn record(value: Value) -> Record {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn a_create_that_matches_adds() {
        let rule = rule(None);
        assert!(rule.adds(None, &record(json!({"userType": "INTERNAL", "status": "ACTIVE"}))));
        assert!(!rule.adds(None, &record(json!({"userType": "PORTAL", "status": "ACTIVE"}))));
        assert!(!rule.adds(None, &record(json!({"userType": "INTERNAL", "status": "INACTIVE"}))));
    }

    #[test]
    fn an_update_adds_only_when_the_row_starts_counting() {
        let rule = rule(None);
        let active = record(json!({"userType": "INTERNAL", "status": "ACTIVE"}));
        let locked = record(json!({"userType": "INTERNAL", "status": "LOCKED"}));
        let inactive = record(json!({"userType": "INTERNAL", "status": "INACTIVE"}));
        assert!(rule.adds(Some(&inactive), &active), "a reactivation adds (C4)");
        assert!(!rule.adds(Some(&active), &locked), "still counted: adds nothing");
        assert!(!rule.adds(Some(&active), &inactive), "a deactivation never adds");
    }

    #[test]
    fn a_move_to_another_parent_adds() {
        let rule = QuotaRule {
            matching: vec![("active".into(), vec![json!(true)])],
            per: Some("collectionId".into()),
            ..rule(None)
        };
        let here = record(json!({"active": true, "collectionId": "a"}));
        let there = record(json!({"active": true, "collectionId": "b"}));
        assert!(rule.adds(Some(&here), &there));
        assert!(!rule.adds(Some(&here), &here.clone()));
    }

    /// Kn-dev spec p5/11: a row whose `expires` value is past does not count; an unset one does.
    #[test]
    fn an_expired_row_does_not_count() {
        let rule = QuotaRule {
            matching: vec![("userType".into(), vec![json!("PORTAL")])],
            expires: Some("signupPendingUntil".into()),
            ..rule(None)
        };
        assert!(rule.matches(&record(json!({"userType": "PORTAL"}))));
        assert!(rule.matches(&record(json!({"userType": "PORTAL", "signupPendingUntil": null}))));
        assert!(rule.matches(&record(
            json!({"userType": "PORTAL", "signupPendingUntil": "2999-01-01T00:00:00Z"})
        )));
        assert!(!rule.matches(&record(
            json!({"userType": "PORTAL", "signupPendingUntil": "2000-01-01T00:00:00Z"})
        )));
    }

    #[test]
    fn the_refusal_carries_its_meta() {
        let error = exceeded("quota.max-fields-per-collection", "Fields", 3, 3, Some("p"));
        assert_eq!(error.status(), 409);
        assert_eq!(error.code(), QUOTA_EXCEEDED);
        assert_eq!(error.to_string(), "Quota 'Fields' allows 3; 3 in use");
        let WriteError::Conflict { meta, .. } = error else {
            panic!("a conflict");
        };
        assert_eq!(
            Value::Object(meta),
            json!({"quota": "quota.max-fields-per-collection", "kind": "tenant", "limit": 3, "used": 3, "parentId": "p"})
        );
    }

    /// Kn-dev spec p4/13 C6: spec p2/06's refusals say `kind: "tenant"`, so `kind` is a closed
    /// discriminator beside a member quota's `member`.
    #[test]
    fn tenant_refusal_has_kind() {
        let WriteError::Conflict { meta, .. } = exceeded("quota.max-users", "Users", 5, 5, None) else {
            panic!("a conflict");
        };
        assert_eq!(meta.get("kind"), Some(&json!("tenant")));
    }
}
