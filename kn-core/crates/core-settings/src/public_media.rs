//! P6/15 B2, B9: closed native Files public-media policy values, effective bounds, and consent
//! transitions. The core capability separately checks the authoritative collection, field,
//! permissions and durable policy generation in its tenant transaction.

use std::collections::{BTreeMap, BTreeSet};

use kn_settings::{Scope, View};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use uuid::Uuid;

use crate::schema::Violation;

/// The guarded tenant setting key.
pub const KEY: &str = "files.public-media-policies";
/// The maximum number of policies in a tenant.
pub const MAX_POLICIES: usize = 32;
/// The approved upper bound on one public representation.
pub const MAX_OBJECT_BYTES: u64 = 26_214_400;
/// The approved maximum pending moderation and upload intents.
pub const MAX_PENDING: u64 = 1000;
/// The approved maximum moderation time in seconds.
pub const MAX_MODERATION_TTL: u64 = 2_592_000;
/// The four decoded passive image formats that may be published.
pub const PASSIVE_IMAGES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// Whether verified media needs an explicit review before publication.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PublicationMode {
    /// Wait for moderator approval.
    Moderated,
    /// Publish after verification and current Guest readability.
    Automatic,
}

/// Stable IDs are decoded from their typed wire representation at this boundary. No policy
/// carries an arbitrary collection name, owner, storage key or user-supplied field expression.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    #[serde(deserialize_with = "collection_id")]
    /// The stable media collection UUID.
    pub collection_id: Uuid,
    #[serde(deserialize_with = "collection_id")]
    /// The stable catalog collection UUID.
    pub catalog_collection_id: Uuid,
    #[serde(deserialize_with = "field_id")]
    /// The stable media-to-catalog lookup field UUID.
    pub catalog_reference_field_id: Uuid,
    /// Whether Guest public list/content may be admitted.
    pub guest_read_enabled: bool,
    /// Whether Guest upload reservation may be admitted.
    pub guest_intake_enabled: bool,
    /// How verified media is authorized for publication.
    pub publication_mode: PublicationMode,
    #[serde(default)]
    /// Whether a plain-text caption may be made public.
    pub allow_caption: bool,
    /// The exact passive media types the policy permits.
    pub allowed_types: Vec<String>,
    /// The policy ceiling before effective Files and route limits.
    pub max_object_bytes: u64,
    /// The concurrent private-intent ceiling.
    pub max_pending: u64,
    /// The UTC-day reserved attempt ceiling.
    pub max_daily_attempts: u64,
    /// The UTC-day reserved byte ceiling.
    pub max_daily_bytes: u64,
    /// How long verified Guest media may wait for approval.
    pub moderation_ttl_seconds: u64,
}

fn typed_id<'de, D: Deserializer<'de>>(deserializer: D, prefix: &str) -> Result<Uuid, D::Error> {
    let text = String::deserialize(deserializer)?;
    let (found, id) = kn_wire_id::decode(&text).map_err(serde::de::Error::custom)?;
    if found.as_str() != prefix {
        return Err(serde::de::Error::custom("wrong id prefix"));
    }
    Ok(id)
}

fn collection_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
    typed_id(deserializer, "col")
}

fn field_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
    typed_id(deserializer, "fld")
}

fn problem(index: usize, field: &str, code: &'static str, detail: &str) -> Violation {
    let path = if field.is_empty() {
        format!("/{index}")
    } else {
        format!("/{index}/{field}")
    };
    Violation::new(&path, code, detail)
}

/// Parse and validate independently of the mutable setting definition, including on a native
/// runtime read. The settings schema reports individual structural errors on normal writes.
pub fn parse(value: &Value) -> Result<Vec<Policy>, Vec<Violation>> {
    let Some(entries) = value.as_array().filter(|entries| entries.len() <= MAX_POLICIES) else {
        return Err(vec![Violation::new(
            "",
            "format",
            "must contain at most 32 media policies",
        )]);
    };
    let mut policies = Vec::with_capacity(entries.len());
    let mut collections = BTreeSet::new();
    let mut problems = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Ok(policy) = serde_json::from_value::<Policy>(entry.clone()) else {
            problems.push(Violation::new(
                &format!("/{index}"),
                "format",
                "invalid closed public-media policy",
            ));
            continue;
        };
        if !collections.insert(policy.collection_id) {
            problems.push(problem(
                index,
                "collectionId",
                "unique",
                "one media policy per collection",
            ));
        }
        if policy.guest_intake_enabled
            && policy.publication_mode == PublicationMode::Automatic
            && !policy.guest_read_enabled
        {
            problems.push(problem(
                index,
                "guestReadEnabled",
                "crossCheck",
                "automatic Guest intake requires Guest read",
            ));
        }
        let types: BTreeSet<&str> = policy.allowed_types.iter().map(String::as_str).collect();
        if types.is_empty()
            || types.len() != policy.allowed_types.len()
            || !types.iter().all(|mime| PASSIVE_IMAGES.contains(mime))
        {
            problems.push(problem(
                index,
                "allowedTypes",
                "enum",
                "use unique passive PNG, JPEG, GIF or WebP types",
            ));
        }
        for (field, number, minimum, maximum) in [
            ("maxObjectBytes", policy.max_object_bytes, 1, MAX_OBJECT_BYTES),
            ("maxPending", policy.max_pending, 1, MAX_PENDING),
            ("maxDailyAttempts", policy.max_daily_attempts, 1, u64::MAX),
            ("maxDailyBytes", policy.max_daily_bytes, 1, u64::MAX),
            (
                "moderationTtlSeconds",
                policy.moderation_ttl_seconds,
                300,
                MAX_MODERATION_TTL,
            ),
        ] {
            if !(minimum..=maximum).contains(&number) {
                problems.push(problem(index, field, "format", "outside public-media policy limits"));
            }
        }
        policies.push(policy);
    }
    if problems.is_empty() {
        Ok(policies)
    } else {
        Err(problems)
    }
}

/// The read-time limits. A lowered ordinary Files or route limit tightens the effective object
/// ceiling immediately. A policy that exceeds another live budget is closed until corrected.
#[derive(Clone, Debug)]
pub struct EffectiveLimits {
    /// The minimum of the current object ceilings.
    pub object_bytes: u64,
    /// The current tenant-wide storage ceiling, including original and derivative reservations.
    pub tenant_bytes: u64,
    /// The policy attempt bound after checking the tenant budget.
    pub daily_attempts: u64,
    /// The policy byte bound after checking the tenant storage budget.
    pub daily_bytes: u64,
    /// The current short upload/secret lifetime.
    pub upload_ttl_seconds: u64,
}

impl Policy {
    /// Read every current effective bound; refuse unknown or incompatible settings.
    pub fn effective_limits(&self, view: &View, index: usize) -> Result<EffectiveLimits, Vec<Violation>> {
        let unavailable = || {
            vec![problem(
                index,
                "",
                "unavailable",
                "effective media limits are unavailable",
            )]
        };
        let read = |key: &str| view.get::<u64>(key).map_err(|_| unavailable());
        let files_types = view
            .get::<Vec<String>>("files.allowed-types")
            .map_err(|_| unavailable())?;
        let route_types = view
            .get::<Vec<String>>("modules.routes.response-media-types")
            .map_err(|_| unavailable())?;
        let calls = view
            .get::<Option<u64>>("quota.guest-api-calls-per-day")
            .map_err(|_| unavailable())?;
        let records = view
            .get::<Option<u64>>("quota.guest-records-per-day")
            .map_err(|_| unavailable())?;
        let tenant_bytes = read("files.max-tenant-bytes")?;
        let mut problems = Vec::new();
        if calls.is_none_or(|n| n == 0) || records.is_none_or(|n| n == 0 || self.max_daily_attempts > n) {
            problems.push(problem(
                index,
                "maxDailyAttempts",
                "crossCheck",
                "finite Guest call and record budgets must admit this policy",
            ));
        }
        if self.max_daily_bytes > tenant_bytes {
            problems.push(problem(
                index,
                "maxDailyBytes",
                "maxValue",
                "exceeds the effective tenant file storage limit",
            ));
        }
        if self
            .allowed_types
            .iter()
            .any(|mime| !files_types.contains(mime) || !route_types.contains(mime))
        {
            problems.push(problem(
                index,
                "allowedTypes",
                "crossCheck",
                "each type must be allowed by both effective file and route settings",
            ));
        }
        let object_bytes = self
            .max_object_bytes
            .min(read("files.max-upload-bytes")?)
            .min(read("files.max-upload-bytes-ceiling")?)
            .min(read("modules.routes.max-stream-bytes")?);
        let upload_ttl_seconds = 300.min(read("files.upload-url-ttl-seconds")?);
        if object_bytes == 0 || upload_ttl_seconds == 0 {
            problems.extend(unavailable());
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(EffectiveLimits {
            object_bytes,
            tenant_bytes,
            daily_attempts: self.max_daily_attempts,
            daily_bytes: self.max_daily_bytes,
            upload_ttl_seconds,
        })
    }

    fn common_widening(&self, before: &Self) -> bool {
        self.catalog_collection_id != before.catalog_collection_id
            || self.catalog_reference_field_id != before.catalog_reference_field_id
            || self.max_object_bytes > before.max_object_bytes
            || self
                .allowed_types
                .iter()
                .any(|mime| !before.allowed_types.contains(mime))
            || (self.allow_caption && !before.allow_caption)
            || (self.publication_mode == PublicationMode::Automatic
                && before.publication_mode == PublicationMode::Moderated)
    }
}

/// Semantic validation runs after the ordinary bounded settings schema. Empty defaults and a
/// withdrawal remain valid even when another setting is unavailable.
pub fn problems(value: &Value, scope: Scope, view: &View) -> Vec<Violation> {
    let policies = match parse(value) {
        Ok(policies) => policies,
        Err(problems) => return problems,
    };
    if scope != Scope::Tenant && !policies.is_empty() {
        return vec![Violation::new("", "format", "public-media policies are tenant-only")];
    }
    policies
        .iter()
        .enumerate()
        .filter(|(_, policy)| policy.guest_read_enabled || policy.guest_intake_enabled)
        .flat_map(|(index, policy)| policy.effective_limits(view, index).err().unwrap_or_default())
        .collect()
}

/// A new policy is first stored with both flags closed. An enabled flag must be closed in a
/// committed write before widening the policy that it governs. Narrowing and withdrawal are
/// immediate; a second write explicitly opens the already stored policy.
pub fn transition(before: Option<&Value>, after: &Value) -> Vec<Violation> {
    let next = match parse(after) {
        Ok(next) => next,
        Err(problems) => return problems,
    };
    if next.is_empty() {
        return Vec::new();
    }
    let previous = match before.map(parse).transpose() {
        Ok(previous) => previous.unwrap_or_default(),
        Err(_) => {
            return vec![Violation::new(
                "",
                "crossCheck",
                "close the invalid previous media policy before enabling a new one",
            )];
        }
    };
    let by_collection: BTreeMap<_, _> = previous.iter().map(|policy| (policy.collection_id, policy)).collect();
    let mut problems = Vec::new();
    for (index, policy) in next.iter().enumerate() {
        let Some(before) = by_collection.get(&policy.collection_id) else {
            for (flag, enabled) in [
                ("guestReadEnabled", policy.guest_read_enabled),
                ("guestIntakeEnabled", policy.guest_intake_enabled),
            ] {
                if enabled {
                    problems.push(problem(
                        index,
                        flag,
                        "crossCheck",
                        "store a disabled policy before enabling this flag",
                    ));
                }
            }
            continue;
        };
        let common = policy.common_widening(before);
        let intake = common
            || policy.max_pending > before.max_pending
            || policy.max_daily_attempts > before.max_daily_attempts
            || policy.max_daily_bytes > before.max_daily_bytes
            || policy.moderation_ttl_seconds > before.moderation_ttl_seconds;
        for (flag, was_enabled, enabled, widens) in [
            (
                "guestReadEnabled",
                before.guest_read_enabled,
                policy.guest_read_enabled,
                common,
            ),
            (
                "guestIntakeEnabled",
                before.guest_intake_enabled,
                policy.guest_intake_enabled,
                intake,
            ),
        ] {
            if enabled && widens {
                // Even from disabled, first persist the widened binding while disabled.
                let detail = if was_enabled {
                    "close the enabled flag before widening its policy"
                } else {
                    "store the widened policy disabled before enabling this flag"
                };
                problems.push(problem(index, flag, "crossCheck", detail));
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn policy() -> Value {
        let wire =
            |prefix, id| kn_wire_id::encode(kn_wire_id::Prefix::parse(prefix).expect("prefix"), Uuid::from_u128(id));
        json!([{
            "collectionId": wire("col", 1), "catalogCollectionId": wire("col", 2),
            "catalogReferenceFieldId": wire("fld", 3), "guestReadEnabled": false,
            "guestIntakeEnabled": false, "publicationMode": "moderated",
            "allowedTypes": ["image/png"], "maxObjectBytes": 4096,
            "maxPending": 200, "maxDailyAttempts": 100, "maxDailyBytes": 409600,
            "moderationTtlSeconds": 1209600
        }])
    }

    #[test]
    fn closed_values_and_approved_moderation_bounds() {
        let mut value = policy();
        assert!(parse(&value).is_ok());
        value[0]["maxPending"] = json!(MAX_PENDING);
        value[0]["moderationTtlSeconds"] = json!(MAX_MODERATION_TTL);
        assert!(parse(&value).is_ok());
        value[0]["maxPending"] = json!(1001);
        assert!(parse(&value).is_err());
        let mut value = policy();
        value[0]["collectionId"] = value[0]["catalogReferenceFieldId"].clone();
        assert!(parse(&value).is_err());
        let mut value = policy();
        value.as_array_mut().expect("array").push(policy()[0].clone());
        assert!(parse(&value).is_err());
    }

    #[test]
    fn effective_bounds_tighten_and_unknown_guest_budgets_close() {
        use kn_settings::{Definition, Exposure, Layers, Registry};
        use std::sync::Arc;
        let view = |records: Value, file_types: Value| {
            let definitions = [
                ("files.allowed-types", file_types),
                ("modules.routes.response-media-types", json!(["image/png"])),
                ("files.max-tenant-bytes", json!(1_000_000)),
                ("files.max-upload-bytes", json!(2048)),
                ("files.max-upload-bytes-ceiling", json!(1024)),
                ("modules.routes.max-stream-bytes", json!(8192)),
                ("files.upload-url-ttl-seconds", json!(60)),
                ("quota.guest-api-calls-per-day", json!(500)),
                ("quota.guest-records-per-day", records),
            ]
            .into_iter()
            .map(|(key, default)| Definition {
                key: key.into(),
                label: key.into(),
                description: String::new(),
                category: "test".into(),
                schema: json!({}),
                default,
                allowed_scopes: vec![Scope::Platform],
                exposure: Exposure::Platform,
                write_permission: kn_settings::DEFAULT_WRITE_PERMISSION.into(),
                user_editable: false,
                guard: false,
                protected: false,
                local: false,
                combine: None,
                owner: "core".into(),
            })
            .collect();
            View::new(
                Arc::new(Registry::from_layers(Layers {
                    definitions,
                    tiers: vec![],
                    values: vec![],
                    tenant: None,
                })),
                None,
            )
        };
        let policy = parse(&policy()).expect("policy").remove(0);
        let valid = view(json!(100), json!(["image/png"]));
        let limits = policy.effective_limits(&valid, 0).expect("effective limits");
        assert_eq!(limits.object_bytes, 1024);
        assert_eq!(limits.upload_ttl_seconds, 60);
        assert_eq!(limits.daily_attempts, 100);
        assert!(
            policy
                .effective_limits(&view(Value::Null, json!(["image/png"])), 0)
                .is_err()
        );
        assert!(
            policy
                .effective_limits(&view(json!(99), json!(["image/png"])), 0)
                .is_err()
        );
        assert!(
            policy
                .effective_limits(&view(json!(100), json!(["image/jpeg"])), 0)
                .is_err()
        );
    }

    #[test]
    fn explicit_enable_and_reenable_after_widening() {
        let disabled = policy();
        let mut enabled = disabled.clone();
        enabled[0]["guestIntakeEnabled"] = json!(true);
        assert!(transition(None, &disabled).is_empty());
        assert!(!transition(None, &enabled).is_empty());
        assert!(transition(Some(&disabled), &enabled).is_empty());
        let mut wider = enabled.clone();
        wider[0]["maxPending"] = json!(201);
        assert!(!transition(Some(&enabled), &wider).is_empty());
        assert!(!transition(Some(&disabled), &wider).is_empty());
        wider[0]["guestIntakeEnabled"] = json!(false);
        assert!(transition(Some(&enabled), &wider).is_empty());
        let mut reenabled = wider.clone();
        reenabled[0]["guestIntakeEnabled"] = json!(true);
        assert!(transition(Some(&wider), &reenabled).is_empty());
        assert!(transition(Some(&enabled), &json!([])).is_empty());
    }
}
