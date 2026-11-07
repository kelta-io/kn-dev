//! The setup audit trail (spec p2/19 R7, C1; annex §4–§5; kn-protocol
//! `openapi/core/config-audit.yaml`): `GET /{slug}/api/admin/config/audit`, a read projection of
//! the metadata history every config write already commits in its own transaction
//! (`record_version`). There is no audit writer here.
//!
//! - **Who.** [`config_api::reader`]: signed in, not a portal user, `VIEW_SETUP`. Then each config
//!   type is served only when the caller reads its collection now with an all-row scope (option
//!   A); a row-scoped read, a denied read or a type with a `personalField` (no trusted owner
//!   policy for its history) is left out of the statement, so nothing of it is read, paged or
//!   counted. `changedFields` keeps only the fields history still tracks and the caller reads.
//! - **Pages.** Newest first by `(created_at, id)`, a live keyset: `filter[before]` is the opaque
//!   position of the last entry served, bound to the request's filters. It grants nothing: every
//!   page is authorized again.
//! - **Range.** `filter[since]` (inclusive) and `filter[until]` (exclusive), RFC 3339. Unset,
//!   `until` is now and `since` is `until` minus `history.audit.default-range-seconds`;
//!   a range over `history.audit.max-range-seconds` is `400`. The next link carries the
//!   resolved range, so a traversal never slides.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::records::Operation;
use core_metadata::history::{self, AuditEntry, AuditQuery};
use core_metadata::store::Tx;
use core_settings::api::RequestHead;
use jiff::{SignedDuration, Timestamp};
use kn_jsonapi::{LinkBuilder, Policy, QueryParams};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::api::{AuthzState, PAGE_SIZE_DEFAULT, PAGE_SIZE_MAX, page};
use crate::caller::Caller;
use crate::config_api::{filters, invalid_query, reader};
use crate::error::{ApiError, document};
use crate::records::RecordCaller;

/// The resource type.
pub const CONFIG_AUDIT_ENTRIES: &str = "config-audit-entries";
/// `history.audit.default-range-seconds`: the range when `filter[since]` is unset.
pub const DEFAULT_RANGE: &str = "history.audit.default-range-seconds";
/// `history.audit.max-range-seconds`: the longest range a request may ask.
pub const MAX_RANGE: &str = "history.audit.max-range-seconds";

/// The filters and `page[size]`.
pub(crate) const POLICY: Policy = Policy::new().filter().page();

/// The version of the position format.
const POSITION_VERSION: &str = "1";

/// The filters a request sent, validated.
#[derive(Debug, Default)]
struct Wanted<'q> {
    config_type: Option<&'q str>,
    record_id: Option<Uuid>,
    actor: Option<Uuid>,
    since: Option<Timestamp>,
    until: Option<Timestamp>,
    before: Option<&'q str>,
}

fn uuid_filter(parameter: &str, value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| invalid_query(parameter, format!("{parameter} must be a UUID")))
}

fn time_filter(parameter: &str, value: &str) -> Result<Timestamp, ApiError> {
    value
        .parse::<Timestamp>()
        .map_err(|_| invalid_query(parameter, format!("{parameter} must be an RFC 3339 instant")))
}

fn wanted(query: &QueryParams) -> Result<Wanted<'_>, ApiError> {
    if query.page_number().is_some() {
        return Err(invalid_query(
            "page[number]",
            "The setup audit trail pages by filter[before], not page[number]",
        ));
    }
    let mut found = Wanted::default();
    for (field, value) in filters(
        query,
        &["configType", "recordUUID", "actorUUID", "since", "until", "before"],
    )? {
        match field {
            "configType" => found.config_type = Some(value),
            "recordUUID" => found.record_id = Some(uuid_filter("filter[recordUUID][eq]", value)?),
            "actorUUID" => found.actor = Some(uuid_filter("filter[actorUUID][eq]", value)?),
            "since" => found.since = Some(time_filter("filter[since]", value)?),
            "until" => found.until = Some(time_filter("filter[until]", value)?),
            _ => found.before = Some(value),
        }
    }
    Ok(found)
}

/// A timestamp as the statement and the position carry it: RFC 3339, UTC, microseconds.
fn micros(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S.%6fZ").to_string()
}

/// What a position is bound to: every filter but the position itself, the range resolved.
fn binding(wanted: &Wanted<'_>, since: &str, until: &str) -> String {
    let mut hash = Sha256::new();
    for part in [
        wanted.config_type.unwrap_or_default().to_owned(),
        wanted.record_id.map(|id| id.to_string()).unwrap_or_default(),
        wanted.actor.map(|id| id.to_string()).unwrap_or_default(),
        since.to_owned(),
        until.to_owned(),
    ] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    let digest = hash.finalize();
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// `<version>-<microseconds since the epoch>-<history id, simple>-<binding>`.
fn position(entry: &AuditEntry, binding: &str) -> Result<String, ApiError> {
    let at = entry
        .changed_at
        .parse::<Timestamp>()
        .map_err(|e| ApiError::internal(&e))?;
    Ok(format!(
        "{POSITION_VERSION}-{}-{}-{binding}",
        at.as_microsecond(),
        entry.id.simple()
    ))
}

/// The keyset tuple of a position sent back, if it was made for these filters.
fn parse_position(sent: &str, binding: &str) -> Result<(String, Uuid), ApiError> {
    let refused = || invalid_query("filter[before]", "filter[before] is not a position of this query");
    let mut parts = sent.split('-');
    let (Some(POSITION_VERSION), Some(at), Some(id), Some(bound), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(refused());
    };
    if bound != binding {
        return Err(refused());
    }
    let at = at
        .parse::<i64>()
        .ok()
        .and_then(|n| Timestamp::from_microsecond(n).ok())
        .ok_or_else(refused)?;
    let id = Uuid::try_parse(id).map_err(|_| refused())?;
    Ok((micros(at), id))
}

/// The config types the caller reads now with an all-row scope, and per type the field names
/// `changedFields` may show (spec p2/19 annex §4–§5). A personal type is never served.
fn readable(state: &AuthzState, caller: &Caller) -> Result<BTreeMap<String, BTreeSet<String>>, ApiError> {
    let types = state.config_types.get(state);
    let unavailable = || ApiError::busy(&"authorization snapshot unavailable");
    let record_caller = RecordCaller::User(Box::new(caller.principal.clone()));
    let (stamp, hidden) = match &state.authorization {
        Some(authorization) => {
            let evidence = crate::records::verified_evidence(authorization, &caller.principal, caller.amr)
                .ok_or_else(unavailable)?;
            let hidden = authorization
                .hidden_by_collection(&caller.principal)
                .ok_or_else(unavailable)?;
            (Some(evidence.authorization_version()), hidden)
        }
        None => (None, BTreeMap::new()),
    };
    let mut readable = BTreeMap::new();
    for config_type in types.iter() {
        let Some(collection) = types.collection(&config_type.name) else {
            continue;
        };
        if collection.spec.personal_field.is_some() {
            continue;
        }
        let scope = match (&state.authorization, stamp) {
            (Some(authorization), Some(stamp)) => {
                let mut stamped = collection.clone();
                stamped.authorization_version = Some(stamp);
                crate::read_scope::cedar_access(authorization, &record_caller, &stamped, Operation::Read)
            }
            _ => crate::read_scope::access(&record_caller, collection, Operation::Read),
        };
        match scope {
            Ok(scope) if scope.is_all() => {}
            Ok(_) => continue,
            Err(error) if error.status() == StatusCode::FORBIDDEN => continue,
            Err(error) => return Err(error.into()),
        }
        let hidden = hidden.get(collection.name());
        let fields = history::tracked_fields(collection)
            .filter(|name| !hidden.is_some_and(|hidden| hidden.iter().any(|h| h == name)))
            .map(str::to_owned)
            .collect();
        readable.insert(config_type.name.clone(), fields);
    }
    Ok(readable)
}

fn resource(entry: AuditEntry, fields: &BTreeSet<String>, links: &LinkBuilder) -> Value {
    let record = entry.record_id.to_string();
    let version = entry.version.to_string();
    let changed: Vec<String> = entry
        .changed_fields
        .into_iter()
        .filter(|name| fields.contains(name))
        .collect();
    json!({
        "type": CONFIG_AUDIT_ENTRIES,
        "id": format!("{}/{record}/{}", entry.collection, entry.id),
        "attributes": {
            "configType": entry.collection,
            "recordId": record,
            "version": version,
            "operation": entry.change_type,
            "source": entry.change_source,
            "changedAt": entry.changed_at,
            "actorId": entry.changed_by,
            "changedFields": changed,
        },
        "links": { "history": links.path(&[&entry.collection, &record, "_history", &version]) },
    })
}

/// A link to the audit trail with `pairs`, in order.
fn link(links: &LinkBuilder, pairs: &[(&str, String)]) -> String {
    let path = links.path(&["admin", "config", "audit"]);
    if pairs.is_empty() {
        return path;
    }
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in pairs {
        query.append_pair(name, value);
    }
    format!("{path}?{}", query.finish())
}

/// `GET /{slug}/api/admin/config/audit`.
pub(crate) async fn list(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let wanted = wanted(&query)?;
    let platform = state.settings.platform();
    let size = page(
        &query,
        platform.u64_or(PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(PAGE_SIZE_MAX, 200),
    );
    let max_range = platform.u64_or(MAX_RANGE, 2_678_400);
    let default_range = platform.u64_or(DEFAULT_RANGE, 86_400).min(max_range);
    let seconds = |n: u64| SignedDuration::from_secs(i64::try_from(n).unwrap_or(i64::MAX));
    let until = wanted.until.unwrap_or_else(Timestamp::now);
    let since = match wanted.since {
        Some(since) => since,
        None => until
            .checked_sub(seconds(default_range))
            .map_err(|_| invalid_query("filter[until]", "filter[until] is out of range"))?,
    };
    if since >= until {
        return Err(invalid_query(
            "filter[since]",
            "filter[since] must be before filter[until]",
        ));
    }
    if until.duration_since(since) > seconds(max_range) {
        return Err(invalid_query(
            "filter[since]",
            format!("The range may be at most {max_range} seconds ({MAX_RANGE})"),
        ));
    }
    let (since, until) = (micros(since), micros(until));
    let bound = binding(&wanted, &since, &until);
    let before = wanted.before.map(|sent| parse_position(sent, &bound)).transpose()?;

    let readable = readable(&state, &caller)?;
    let types: Vec<String> = match wanted.config_type {
        Some(name) if readable.contains_key(name) => vec![name.to_owned()],
        Some(_) => {
            return Err(invalid_query(
                "filter[configType][eq]",
                "filter[configType][eq] is not a config type this caller may audit",
            ));
        }
        None => readable.keys().cloned().collect(),
    };
    let limit = i64::try_from(size.size).unwrap_or(i64::MAX);
    let audit = AuditQuery {
        types: &types,
        record_id: wanted.record_id,
        actor: wanted.actor,
        since: &since,
        until: &until,
        before: before.as_ref().map(|(at, id)| (at.as_str(), *id)),
        // One more than the page: whether a next page exists, without a count.
        limit: limit.saturating_add(1),
    };
    let mut tx = state.db.begin_tenant(&caller.tenant.scope()).await?;
    let found = match history::audit(&mut Tx::Tenant(&mut tx), &audit).await {
        Ok(found) => found,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;

    let links = LinkBuilder::new(&slug);
    let more = found.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    let page_entries: Vec<AuditEntry> = found.into_iter().take(usize::try_from(limit).unwrap_or(0)).collect();
    let mut base: Vec<(&str, String)> = Vec::new();
    if let Some(name) = wanted.config_type {
        base.push(("filter[configType][eq]", name.to_owned()));
    }
    if let Some(id) = wanted.record_id {
        base.push(("filter[recordUUID][eq]", id.to_string()));
    }
    if let Some(id) = wanted.actor {
        base.push(("filter[actorUUID][eq]", id.to_string()));
    }
    let mut first = base.clone();
    if wanted.until.is_some() || wanted.since.is_some() {
        first.push(("filter[since]", since.clone()));
        first.push(("filter[until]", until.clone()));
    }
    let mut resolved = base.clone();
    resolved.push(("filter[since]", since.clone()));
    resolved.push(("filter[until]", until.clone()));
    resolved.push(("page[size]", size.size.to_string()));
    first.push(("page[size]", size.size.to_string()));
    let next = match (more, page_entries.last()) {
        (true, Some(last)) => {
            let mut pairs = resolved.clone();
            pairs.push(("filter[before]", position(last, &bound)?));
            Some(link(&links, &pairs))
        }
        _ => None,
    };
    let mut self_pairs = resolved.clone();
    if let Some(sent) = wanted.before {
        self_pairs.push(("filter[before]", sent.to_owned()));
    }
    let data: Vec<Value> = page_entries
        .into_iter()
        .map(|entry| {
            let fields = readable.get(&entry.collection).cloned().unwrap_or_default();
            resource(entry, &fields, &links)
        })
        .collect();
    let mut page_meta = json!({ "size": size.size });
    if let Some(requested) = size.requested {
        page_meta["requestedSize"] = json!(requested);
        page_meta["clamped"] = json!(true);
    }
    let mut response = document(
        StatusCode::OK,
        json!({
            "data": data,
            "links": {
                "self": link(&links, &self_pairs),
                "first": link(&links, &first),
                "next": next,
            },
            "meta": { "page": page_meta, "range": { "since": since, "until": until } },
        }),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_round_trips_and_is_bound_to_its_filters() {
        let entry = AuditEntry {
            id: Uuid::nil(),
            collection: "profiles".into(),
            record_id: Uuid::nil(),
            version: 2,
            change_type: "UPDATED".into(),
            change_source: "API".into(),
            changed_by: None,
            changed_fields: vec![],
            changed_at: "2026-11-07T09:15:02.123456Z".into(),
        };
        let wanted = Wanted::default();
        let bound = binding(&wanted, "a", "b");
        let sent = position(&entry, &bound).unwrap();
        assert!(sent.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        let (at, id) = parse_position(&sent, &bound).unwrap();
        assert_eq!(at, "2026-11-07T09:15:02.123456Z");
        assert_eq!(id, Uuid::nil());
        let other = binding(
            &Wanted {
                config_type: Some("profiles"),
                ..Wanted::default()
            },
            "a",
            "b",
        );
        assert_eq!(
            parse_position(&sent, &other).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(parse_position("2-1-x-y", &bound).is_err());
        assert!(parse_position("garbage", &bound).is_err());
    }
}
