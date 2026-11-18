//! The `subscriptions` contributor (kn-dev spec p4/05 C1–C5, C8, C19): a manifest
//! `subscriptions[]` entry names `event-types` entries, and, for record entries, collections. The
//! plan checks each name against the tenant's catalog and the package, and bounds it by the
//! consent's grants; the apply writes the install's `tenant_module_subscription` rows, which the
//! fan-out reads per event.
//!
//! - **Plan** ([`plan`]). An unknown name is `EVENT_TYPE_UNKNOWN`; a name that never reaches
//!   `KELTA_RECORDS` or `KELTA_EVENTS` for a tenant is `EVENT_TYPE_NOT_SUBSCRIBABLE`; a record
//!   subscription needs `collections`, and any other must not have it (`MODULE_SUBSCRIPTION_INVALID`);
//!   each collection must exist (`COLLECTION_UNKNOWN`) and be readable under the consent's object
//!   grants (`SUBSCRIPTION_NOT_READABLE`); an entry's `readPermission` must be among the consent's
//!   system grants (`SUBSCRIPTION_NOT_PERMITTED`). Each `http` subscription is a consent capability.
//! - **Apply** ([`Subscriptions`]). Install and upgrade replace the install's rows; uninstall deletes
//!   them and the install's dead letters (C19). Install and enable set the install's
//!   `deliveries_from` to the transaction's time (C8); disable and upgrade leave it.
//! - `runtime: native` subscriptions (C5) are neither checked nor listed, and get no rows.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::graph::NodeId;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Contributor, Lifecycle, Planned, Target};
use crate::installs::Finding;
use crate::installs::grants::Catalog;
use crate::plan::Items;
use crate::principals::{API_ACCESS, Grants, RecordAction};

/// The config type of the catalog.
pub const EVENT_TYPES: &str = "event-types";

/// The stream of record entries.
pub const RECORDS_STREAM: &str = "KELTA_RECORDS";

/// The stream of every other subscribable entry.
pub const EVENTS_STREAM: &str = "KELTA_EVENTS";

/// A subscription's deadline when the manifest names none.
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;

/// One manifest subscription, as the host reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subscription {
    /// The manifest key.
    pub key: String,
    /// `http` or `native`.
    pub runtime: String,
    /// The call's deadline.
    pub timeout_ms: u64,
    /// The `event-types` names.
    pub event_types: Vec<String>,
    /// The collection names; `None` when the manifest has no `collections`.
    pub collections: Option<Vec<String>>,
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The manifest's subscriptions; an entry with no key is skipped.
pub fn declared(manifest: &Value) -> Vec<Subscription> {
    manifest
        .get("subscriptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(Subscription {
                key: entry.get("key")?.as_str()?.to_owned(),
                runtime: entry
                    .get("runtime")
                    .and_then(Value::as_str)
                    .unwrap_or("http")
                    .to_owned(),
                timeout_ms: entry
                    .get("timeoutMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_TIMEOUT_MS),
                event_types: strings(entry.get("eventTypes")),
                collections: entry
                    .get("collections")
                    .filter(|v| !v.is_null())
                    .map(|v| strings(Some(v))),
            })
        })
        .collect()
}

/// The manifest's subscription `key`.
pub fn find(manifest: &Value, key: &str) -> Option<Subscription> {
    declared(manifest).into_iter().find(|s| s.key == key)
}

/// What a catalog entry is to a subscriber (C2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A record change on `KELTA_RECORDS`: needs collections.
    Record,
    /// A tenant entry that reaches `KELTA_EVENTS`: triggerable, or a module's.
    Catalog,
    /// Anything else: platform scope, or a stream no subscriber reads.
    NotSubscribable,
}

/// What a catalog entry is to a subscriber (C2): a record entry, a tenant-scope entry that reaches
/// `KELTA_EVENTS` (a `triggerable` entry, or a module's own, C20), or neither.
pub fn kind_of(entry: &Map<String, Value>) -> Kind {
    let text = |name: &str| entry.get(name).and_then(Value::as_str);
    if text("stream") == Some(RECORDS_STREAM) && text("scope") == Some("tenant") {
        return Kind::Record;
    }
    let triggerable = entry.get("triggerable").and_then(Value::as_bool) == Some(true);
    let module = text("owner").is_some_and(|o| o.starts_with("module:"));
    if text("scope") == Some("tenant") && (triggerable || module) {
        Kind::Catalog
    } else {
        Kind::NotSubscribable
    }
}

/// The plan of a version's subscriptions (C1–C3). `tenant_types` are the tenant catalog's
/// `event-types` rows by name; the package's own rows (`items`) are laid over them. `catalog` holds
/// the collections that resolve; `grants` is the consent's declared grants.
pub fn plan(
    manifest: &Value,
    items: &Items,
    tenant_types: &BTreeMap<String, Map<String, Value>>,
    catalog: &Catalog,
    grants: &Grants,
) -> Planned {
    let mut out = Planned::default();
    let readable: BTreeSet<&str> = grants
        .objects
        .iter()
        .filter(|o| o.actions.contains(&RecordAction::Read))
        .map(|o| o.collection.as_str())
        .collect();
    let held: BTreeSet<&str> = grants.system.iter().map(String::as_str).chain([API_ACCESS]).collect();
    for (n, subscription) in declared(manifest).iter().enumerate() {
        if subscription.runtime == "native" {
            continue;
        }
        let mut records = false;
        let mut catalogs = false;
        for (m, name) in subscription.event_types.iter().enumerate() {
            let at = format!("/subscriptions/{n}/eventTypes/{m}");
            let entry = items
                .items
                .get(&NodeId::new(EVENT_TYPES, name))
                .or_else(|| tenant_types.get(name));
            let Some(entry) = entry else {
                out.blockers.push(Finding::at(
                    "EVENT_TYPE_UNKNOWN",
                    format!("No event type named {name}"),
                    &at,
                ));
                continue;
            };
            match kind_of(entry) {
                Kind::Record => records = true,
                Kind::Catalog => catalogs = true,
                Kind::NotSubscribable => {
                    out.blockers.push(Finding::at(
                        "EVENT_TYPE_NOT_SUBSCRIBABLE",
                        format!("Event type {name} is not delivered to a tenant's modules"),
                        &at,
                    ));
                    continue;
                }
            }
            if let Some(permission) = entry.get("readPermission").and_then(Value::as_str)
                && !held.contains(permission)
            {
                out.blockers.push(Finding::at(
                    "SUBSCRIPTION_NOT_PERMITTED",
                    format!("Event type {name} needs {permission}, which the module's grants do not hold"),
                    &at,
                ));
            }
        }
        let invalid = |detail: String| {
            Finding::at("MODULE_SUBSCRIPTION_INVALID", detail, &format!("/subscriptions/{n}"))
                .with_meta(json!({"member": "collections"}))
        };
        match (&subscription.collections, records) {
            (None, true) => out.blockers.push(invalid(format!(
                "Subscription {} names a record event type and needs collections",
                subscription.key
            ))),
            (Some(_), false) if catalogs => out.blockers.push(invalid(format!(
                "Subscription {} names no record event type and takes no collections",
                subscription.key
            ))),
            _ => {}
        }
        if records {
            for (m, collection) in subscription.collections.iter().flatten().enumerate() {
                let at = format!("/subscriptions/{n}/collections/{m}");
                if !catalog.collections.contains_key(collection) {
                    out.blockers.push(Finding::at(
                        "COLLECTION_UNKNOWN",
                        format!("No collection named {collection}"),
                        &at,
                    ));
                } else if !readable.contains(collection.as_str()) {
                    out.blockers.push(Finding::at(
                        "SUBSCRIPTION_NOT_READABLE",
                        format!("The module's grants do not read {collection}"),
                        &at,
                    ));
                }
            }
        }
        out.capabilities.push(json!({
            "kind": "subscription",
            "key": subscription.key,
            "runtime": subscription.runtime,
            "eventTypes": subscription.event_types,
            "collections": subscription.collections.clone().unwrap_or_default(),
            "timeoutMs": subscription.timeout_ms,
        }));
    }
    out
}

/// One `tenant_module_subscription` row: key, event type, collection (`''` for a catalog entry),
/// deadline.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    /// The subscription's key.
    pub key: String,
    /// The `event-types` name.
    pub event_type: String,
    /// The collection, or `''`.
    pub collection: String,
    /// The subscription's deadline.
    pub timeout_ms: u64,
}

/// The rows of the manifest's `http` subscriptions (C4): each record entry with each collection,
/// each other entry with `''`. `record` says which names are record entries.
pub fn rows(manifest: &Value, record: &dyn Fn(&str) -> bool) -> Vec<Row> {
    let mut out = BTreeSet::new();
    for subscription in declared(manifest).into_iter().filter(|s| s.runtime != "native") {
        for event_type in &subscription.event_types {
            let collections: Vec<String> = if record(event_type) {
                subscription.collections.clone().unwrap_or_default()
            } else {
                vec![String::new()]
            };
            for collection in collections {
                out.insert(Row {
                    key: subscription.key.clone(),
                    event_type: event_type.clone(),
                    collection,
                    timeout_ms: subscription.timeout_ms,
                });
            }
        }
    }
    out.into_iter().collect()
}

const RECORD_TYPES: &str = "SELECT name FROM event_type WHERE tenant_id = $1 AND stream = $2";
const DELETE_ROWS: &str = "DELETE FROM tenant_module_subscription WHERE tenant_id = $1 AND tenant_module_id = $2";
const INSERT_ROW: &str = "INSERT INTO tenant_module_subscription \
     (tenant_id, tenant_module_id, key, event_type, collection, timeout_ms) VALUES ($1, $2, $3, $4, $5, $6)";
const DELETE_DEAD: &str = "DELETE FROM event_dead_letter WHERE tenant_id = $1 AND tenant_module_id = $2";
const DELIVERIES_FROM: &str = "UPDATE tenant_module SET deliveries_from = now() WHERE tenant_id = $1 AND id = $2";

/// Replaces the install's rows with the manifest's (C4).
///
/// # Errors
/// The database's.
pub async fn replace(tx: &mut TenantTx<'_>, install_id: Uuid, manifest: &Value) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let record: BTreeSet<String> = sqlx::query_scalar(RECORD_TYPES)
        .bind(tenant)
        .bind(RECORDS_STREAM)
        .fetch_all(tx.conn())
        .await?
        .into_iter()
        .collect();
    sqlx::query(DELETE_ROWS)
        .bind(tenant)
        .bind(install_id)
        .execute(tx.conn())
        .await?;
    for row in rows(manifest, &|name| record.contains(name)) {
        sqlx::query(INSERT_ROW)
            .bind(tenant)
            .bind(install_id)
            .bind(&row.key)
            .bind(&row.event_type)
            .bind(&row.collection)
            .bind(i32::try_from(row.timeout_ms).unwrap_or(i32::MAX))
            .execute(tx.conn())
            .await?;
    }
    Ok(())
}

/// The install's dead letters (C17, C19).
///
/// # Errors
/// The database's.
pub async fn dead_letters(tx: &mut TenantTx<'_>, install_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM event_dead_letter WHERE tenant_id = $1 AND tenant_module_id = $2")
        .bind(tx.tenant().as_uuid())
        .bind(install_id)
        .fetch_one(tx.conn())
        .await
}

/// The subscriptions contributor.
#[derive(Clone, Copy, Debug)]
pub struct Subscriptions;

impl Contributor for Subscriptions {
    fn list(&self) -> &'static str {
        "subscriptions"
    }

    /// The checks need the tenant's catalog and the consent: [`plan`] runs beside the list.
    fn plan(&self, _: &Value, _: Lifecycle) -> Planned {
        Planned::default()
    }

    fn apply<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        target: Target<'a>,
        lifecycle: Lifecycle,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
        Box::pin(async move {
            let tenant = tx.tenant().as_uuid();
            let fail = |e: sqlx::Error| e.to_string();
            match lifecycle {
                Lifecycle::Install | Lifecycle::Upgrade => {
                    replace(tx, target.install_id, target.manifest).await.map_err(fail)?;
                }
                Lifecycle::Uninstall => {
                    for statement in [DELETE_ROWS, DELETE_DEAD] {
                        sqlx::query(statement)
                            .bind(tenant)
                            .bind(target.install_id)
                            .execute(tx.conn())
                            .await
                            .map_err(fail)?;
                    }
                }
                Lifecycle::Enable | Lifecycle::Disable => {}
            }
            if matches!(lifecycle, Lifecycle::Install | Lifecycle::Enable) {
                sqlx::query(DELIVERIES_FROM)
                    .bind(tenant)
                    .bind(target.install_id)
                    .execute(tx.conn())
                    .await
                    .map_err(fail)?;
            }
            Ok(Vec::new())
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::installs::grants::CollectionFacts;
    use crate::principals::ObjectGrant;

    fn entry(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn tenant_types() -> BTreeMap<String, Map<String, Value>> {
        [
            ("record.created", json!({"scope": "tenant", "stream": "KELTA_RECORDS"})),
            ("record.updated", json!({"scope": "tenant", "stream": "KELTA_RECORDS"})),
            (
                "user.locked",
                json!({"scope": "tenant", "stream": "KN_AUDIT", "triggerable": true, "readPermission": "MANAGE_USERS"}),
            ),
            ("sign-in.failed", json!({"scope": "tenant", "stream": "KN_AUDIT"})),
            (
                "platform.settings-changed",
                json!({"scope": "platform", "stream": "KN_AUDIT", "triggerable": true}),
            ),
            (
                "other.published",
                json!({"scope": "tenant", "stream": "KELTA_EVENTS", "owner": "module:other"}),
            ),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), entry(value)))
        .collect()
    }

    fn catalog() -> Catalog {
        let mut catalog = Catalog::default();
        for name in ["orders", "invoices"] {
            catalog.collections.insert(name.to_owned(), CollectionFacts::default());
        }
        catalog
    }

    fn grants() -> Grants {
        Grants {
            system: vec!["MANAGE_USERS".to_owned()],
            objects: vec![
                ObjectGrant {
                    collection: "orders".to_owned(),
                    actions: vec![RecordAction::Read],
                },
                ObjectGrant {
                    collection: "invoices".to_owned(),
                    actions: vec![RecordAction::Create],
                },
            ],
            fields: Vec::new(),
            ..Grants::default()
        }
    }

    fn planned(subscriptions: Value) -> Planned {
        plan(
            &json!({"subscriptions": subscriptions}),
            &Items::default(),
            &tenant_types(),
            &catalog(),
            &grants(),
        )
    }

    fn codes(planned: &Planned) -> Vec<(&str, Option<&str>)> {
        planned
            .blockers
            .iter()
            .map(|b| (b.code, b.pointer.as_deref()))
            .collect()
    }

    /// Kn-dev spec p4/13 C3: a subscription's `collections` may name a hyphenated core collection
    /// (`user-entitlements`) the consent reads; one it only writes, and an unknown one, are
    /// refused at the entry's pointer.
    #[test]
    fn a_subscription_may_name_a_hyphenated_core_collection() {
        let mut catalog = catalog();
        for name in ["user-entitlements", "tenant-modules"] {
            catalog.collections.insert(name.to_owned(), CollectionFacts::default());
        }
        let mut grants = grants();
        grants.objects.push(ObjectGrant {
            collection: "user-entitlements".to_owned(),
            actions: vec![RecordAction::Read, RecordAction::Edit],
        });
        grants.objects.push(ObjectGrant {
            collection: "tenant-modules".to_owned(),
            actions: vec![RecordAction::Edit],
        });
        let found = plan(
            &json!({"subscriptions": [
                {"key": "a", "eventTypes": ["record.updated"], "collections": ["user-entitlements"]},
                {"key": "b", "eventTypes": ["record.updated"], "collections": ["tenant-modules", "no-such-collection"]},
            ]}),
            &Items::default(),
            &tenant_types(),
            &catalog,
            &grants,
        );
        assert!(
            found.blockers.iter().all(|b| b
                .pointer
                .as_deref()
                .is_some_and(|p| p.starts_with("/subscriptions/1/collections"))),
            "{:?}",
            codes(&found)
        );
        assert_eq!(found.blockers.len(), 2, "{:?}", codes(&found));
        assert_eq!(found.capabilities.len(), 2);
    }

    /// C1, C3: a valid record subscription and a catalog one plan clean, and each is a consent
    /// capability; a native one is neither checked nor listed (C5).
    #[test]
    fn consent_lists_each_http_subscription() {
        let found = planned(json!([
            {"key": "orders", "eventTypes": ["record.created", "record.updated"], "collections": ["orders"], "timeoutMs": 5000},
            {"key": "locks", "eventTypes": ["user.locked", "other.published"]},
            {"key": "mail", "runtime": "native", "eventTypes": ["nothing.here"]},
        ]));
        assert!(found.blockers.is_empty(), "{:?}", found.blockers);
        assert_eq!(
            found.capabilities,
            vec![
                json!({"kind": "subscription", "key": "orders", "runtime": "http",
                    "eventTypes": ["record.created", "record.updated"], "collections": ["orders"], "timeoutMs": 5000}),
                json!({"kind": "subscription", "key": "locks", "runtime": "http",
                    "eventTypes": ["user.locked", "other.published"], "collections": [], "timeoutMs": 10000}),
            ]
        );
    }

    /// C2: an unknown name, a platform entry and a tenant entry that never leaves the audit log.
    #[test]
    fn unknown_and_unsubscribable_entries_are_blockers_at_their_pointer() {
        let found = planned(json!([
            {"key": "a", "eventTypes": ["nothing.here", "platform.settings-changed", "sign-in.failed"]},
        ]));
        assert_eq!(
            codes(&found),
            vec![
                ("EVENT_TYPE_UNKNOWN", Some("/subscriptions/0/eventTypes/0")),
                ("EVENT_TYPE_NOT_SUBSCRIBABLE", Some("/subscriptions/0/eventTypes/1")),
                ("EVENT_TYPE_NOT_SUBSCRIBABLE", Some("/subscriptions/0/eventTypes/2")),
            ]
        );
    }

    /// C3: a record subscription needs `read` on each collection; an unknown collection; a
    /// permission the consent lacks.
    #[test]
    fn the_consent_bounds_each_subscription() {
        let found = planned(json!([
            {"key": "a", "eventTypes": ["record.created"], "collections": ["orders", "invoices", "ghosts"]},
        ]));
        assert_eq!(
            codes(&found),
            vec![
                ("SUBSCRIPTION_NOT_READABLE", Some("/subscriptions/0/collections/1")),
                ("COLLECTION_UNKNOWN", Some("/subscriptions/0/collections/2")),
            ]
        );
        let without = plan(
            &json!({"subscriptions": [{"key": "b", "eventTypes": ["user.locked"]}]}),
            &Items::default(),
            &tenant_types(),
            &catalog(),
            &Grants::default(),
        );
        assert_eq!(
            codes(&without),
            vec![("SUBSCRIPTION_NOT_PERMITTED", Some("/subscriptions/0/eventTypes/0"))]
        );
    }

    /// C1, C3: `collections` is required with a record entry and absent without one; a mixed
    /// subscription takes it for its record entries.
    #[test]
    fn collections_present_or_absent() {
        let found = planned(json!([
            {"key": "a", "eventTypes": ["record.created"]},
            {"key": "b", "eventTypes": ["user.locked"], "collections": ["orders"]},
            {"key": "c", "eventTypes": ["record.created", "user.locked"], "collections": ["orders"]},
        ]));
        assert_eq!(
            codes(&found),
            vec![
                ("MODULE_SUBSCRIPTION_INVALID", Some("/subscriptions/0")),
                ("MODULE_SUBSCRIPTION_INVALID", Some("/subscriptions/1")),
            ]
        );
        assert!(
            found
                .blockers
                .iter()
                .all(|b| b.meta == Some(json!({"member": "collections"})))
        );
    }

    /// C2, C20: the package's own module entries resolve before the tenant has them.
    #[test]
    fn a_packaged_entry_resolves() {
        let mut items = Items::default();
        items.items.insert(
            NodeId::new(EVENT_TYPES, "acc-billing.paid"),
            entry(json!({"scope": "tenant", "stream": "KELTA_EVENTS", "owner": "module:acc-billing"})),
        );
        let found = plan(
            &json!({"subscriptions": [{"key": "a", "eventTypes": ["acc-billing.paid"]}]}),
            &items,
            &tenant_types(),
            &catalog(),
            &grants(),
        );
        assert!(found.blockers.is_empty(), "{:?}", found.blockers);
    }

    /// C4, C5: a record entry gets a row per collection, a catalog entry one row with `''`, and a
    /// native subscription none.
    #[test]
    fn rows_pair_record_entries_with_collections() {
        let manifest = json!({"subscriptions": [
            {"key": "c", "eventTypes": ["record.created", "user.locked"], "collections": ["orders", "invoices"], "timeoutMs": 2000},
            {"key": "n", "runtime": "native", "eventTypes": ["record.created"], "collections": ["orders"]},
        ]});
        let rows = rows(&manifest, &|name| name.starts_with("record."));
        let shown: Vec<(&str, &str, &str, u64)> = rows
            .iter()
            .map(|r| {
                (
                    r.key.as_str(),
                    r.event_type.as_str(),
                    r.collection.as_str(),
                    r.timeout_ms,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("c", "record.created", "invoices", 2000),
                ("c", "record.created", "orders", 2000),
                ("c", "user.locked", "", 2000),
            ]
        );
    }
}
