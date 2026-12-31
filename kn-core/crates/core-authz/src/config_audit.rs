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
//! - **Pages.** Newest first by `(created_at, id)`, a live keyset: `filter[before]` (the `next`
//!   link) serves the entries just older than an opaque position, `filter[after]` (the `prev` and
//!   `last` links) the entries just newer than one, still newest first. A position is bound to the
//!   request's filters and grants nothing: every page is authorized again. The links are the
//!   JSON:API set (spec p2/40 rule 10): `first` the newest page, `last` the oldest page of the
//!   resolved range, `prev` and `next` `null` when no entry lies that way.
//! - **One entry.** `GET /{slug}/api/admin/config/audit/{id}`, every entry's `links.self` (spec
//!   p2/40 rule 4): the same caller check and the same readable types as the list; anything the
//!   list would not show this caller is `404`.
//! - **Range.** `filter[since]` (inclusive) and `filter[until]` (exclusive), RFC 3339. Unset,
//!   `until` is now and `since` is `until` minus `history.audit.default-range-seconds`;
//!   a range over `history.audit.max-range-seconds` is `400`. The next link carries the
//!   resolved range, so a traversal never slides.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::records::Operation;
use core_metadata::history::{self, AuditEntry, AuditPosition, AuditQuery};
use core_metadata::store::Tx;
use core_model::Prefixes;
use core_settings::api::RequestHead;
use jiff::{SignedDuration, Timestamp};
use kn_jsonapi::{LinkBuilder, Policy, QueryParams};
use serde_json::{Map, Value, json};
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
/// One entry: no query parameter.
pub(crate) const ONE: Policy = Policy::NONE;

/// The filters that take an id.
const RECORD_ID: &str = "filter[recordId][eq]";
const ACTOR_ID: &str = "filter[actorId][eq]";
/// The collection of an actor.
const USERS: &str = "users";
/// The register resource of a history version (kn-dev spec p10/09 R11).
const RECORD_VERSIONS: &str = "record-versions";

/// The version of the position format.
const POSITION_VERSION: &str = "1";

/// The filters a request sent, validated.
#[derive(Debug, Default)]
struct Wanted<'q> {
    config_type: Option<&'q str>,
    /// The record and the config type its id names.
    record_id: Option<(&'q str, Uuid)>,
    actor: Option<Uuid>,
    since: Option<Timestamp>,
    until: Option<Timestamp>,
    before: Option<&'q str>,
    after: Option<&'q str>,
}

/// `filter[recordId][eq]` and `filter[actorId][eq]`: `parameter`'s wire id of `collection` as the
/// stored id (kn-dev spec p10/09 R23, R26).
fn id_filter(prefixes: &Prefixes, parameter: &str, collection: &str, value: &str) -> Result<Uuid, ApiError> {
    prefixes.stored(collection, value).map_err(|problem| {
        let mut meta = Map::new();
        meta.insert("reason".to_owned(), json!(problem.reason()));
        if let Some(expected) = problem.expected() {
            meta.insert("expectedPrefix".to_owned(), json!(expected.to_string()));
        }
        invalid_query(parameter, format!("{parameter} must be an id of {collection}")).with_meta(meta)
    })
}

fn time_filter(parameter: &str, value: &str) -> Result<Timestamp, ApiError> {
    value
        .parse::<Timestamp>()
        .map_err(|_| invalid_query(parameter, format!("{parameter} must be an RFC 3339 instant")))
}

fn wanted<'q>(query: &'q QueryParams, prefixes: &'q Prefixes) -> Result<Wanted<'q>, ApiError> {
    if query.page_number().is_some() {
        return Err(invalid_query(
            "page[number]",
            "The setup audit trail pages by filter[before], not page[number]",
        ));
    }
    let mut found = Wanted::default();
    let mut record = None;
    for (field, value) in filters(
        query,
        &["configType", "recordId", "actorId", "since", "until", "before", "after"],
    )? {
        match field {
            "configType" => found.config_type = Some(value),
            "recordId" => record = Some(value),
            "actorId" => found.actor = Some(id_filter(prefixes, ACTOR_ID, USERS, value)?),
            "since" => found.since = Some(time_filter("filter[since]", value)?),
            "until" => found.until = Some(time_filter("filter[until]", value)?),
            "before" => found.before = Some(value),
            _ => found.after = Some(value),
        }
    }
    if let Some(value) = record {
        // An id names its collection, so it decides the type when the request names none.
        let Some(config_type) = found.config_type.or_else(|| prefixes.collection_of_id(value)) else {
            return Err(invalid_query(RECORD_ID, format!("{RECORD_ID} must be a record's id")));
        };
        found.record_id = Some((config_type, id_filter(prefixes, RECORD_ID, config_type, value)?));
    }
    if found.before.is_some() && found.after.is_some() {
        return Err(invalid_query(
            "filter[after]",
            "filter[after] and filter[before] cannot be sent together",
        ));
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
        wanted.record_id.map(|(_, id)| id.to_string()).unwrap_or_default(),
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
fn position_at(microseconds: i64, id: Uuid, binding: &str) -> String {
    format!("{POSITION_VERSION}-{microseconds}-{}-{binding}", id.simple())
}

/// The position of an entry served.
fn position(entry: &AuditEntry, binding: &str) -> Result<String, ApiError> {
    let at = entry
        .changed_at
        .parse::<Timestamp>()
        .map_err(|e| ApiError::internal(&e))?;
    Ok(position_at(at.as_microsecond(), entry.id, binding))
}

/// The position just below the range's inclusive start: `filter[after]` it is the oldest page.
fn start_position(since: Timestamp, binding: &str) -> String {
    position_at(since.as_microsecond().saturating_sub(1), Uuid::max(), binding)
}

/// The keyset tuple of a position sent back as `parameter`, if it was made for these filters.
fn parse_position(parameter: &str, sent: &str, binding: &str) -> Result<(String, Uuid), ApiError> {
    let refused = || invalid_query(parameter, format!("{parameter} is not a position of this query"));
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
        if collection.spec.user_field().is_some() {
            continue;
        }
        let scope = match (&state.authorization, stamp) {
            (Some(authorization), Some(stamp)) => {
                let mut stamped = collection.clone();
                stamped.authorization_version = Some(stamp);
                // The setup audit is `root-only` (kn-dev spec p9/04): the caller is at the root.
                let root = crate::read_scope::Bound {
                    node: caller.principal.tenant_id.as_uuid(),
                    root: true,
                };
                crate::read_scope::cedar_access(authorization, &record_caller, &stamped, Operation::Read, root)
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

fn resource(entry: AuditEntry, fields: &BTreeSet<String>, prefixes: &Prefixes, links: &LinkBuilder) -> Value {
    let wire = |collection: &str, id: Uuid| prefixes.wire(collection, &id.to_string());
    let record = wire(&entry.collection, entry.record_id);
    let id = format!("{}/{record}/{}", entry.collection, wire(RECORD_VERSIONS, entry.id));
    let self_link = links.path(&["admin", "config", "audit", &id]);
    let version = entry.version.to_string();
    let changed: Vec<String> = entry
        .changed_fields
        .into_iter()
        .filter(|name| fields.contains(name))
        .collect();
    json!({
        "type": CONFIG_AUDIT_ENTRIES,
        "id": id,
        "attributes": {
            "configType": entry.collection,
            "recordId": record,
            "version": version,
            "operation": entry.change_type,
            "source": entry.change_source,
            "changedAt": entry.changed_at,
            "actorId": entry.changed_by.map(|actor| wire(USERS, actor)),
            "changedFields": changed,
        },
        "links": {
            "self": self_link,
            "history": links.path(&[&entry.collection, &record, "_history", &version]),
        },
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
    let prefixes = state.pipeline.registry().prefixes();
    let wanted = wanted(&query, prefixes)?;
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
    let since_at = since;
    let (since, until) = (micros(since), micros(until));
    let bound = binding(&wanted, &since, &until);
    let start = start_position(since_at, &bound);
    let before = wanted
        .before
        .map(|sent| parse_position("filter[before]", sent, &bound))
        .transpose()?;
    let after = wanted
        .after
        .map(|sent| parse_position("filter[after]", sent, &bound))
        .transpose()?;

    let readable = readable(&state, &caller)?;
    let types: Vec<String> = match wanted.config_type {
        Some(name) if readable.contains_key(name) => vec![name.to_owned()],
        Some(_) => {
            return Err(invalid_query(
                "filter[configType][eq]",
                "filter[configType][eq] is not a config type this caller may audit",
            ));
        }
        // An id of a type this caller may not audit matches nothing, as an unknown id does.
        None => match wanted.record_id {
            Some((name, _)) => readable.keys().filter(|t| *t == name).cloned().collect(),
            None => readable.keys().cloned().collect(),
        },
    };
    let limit = i64::try_from(size.size).unwrap_or(i64::MAX);
    let take = usize::try_from(limit).unwrap_or(usize::MAX);
    let keyset = match (&before, &after) {
        (Some((at, id)), _) => Some(AuditPosition::Before(at.as_str(), *id)),
        (_, Some((at, id))) => Some(AuditPosition::After(at.as_str(), *id)),
        _ => None,
    };
    let audit = AuditQuery {
        types: &types,
        record_id: wanted.record_id.map(|(_, id)| id),
        actor: wanted.actor,
        entry: None,
        since: Some(&since),
        until: Some(&until),
        position: keyset,
        // One more than the page: whether another page lies that way, without a count.
        limit: limit.saturating_add(1),
    };
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:config_audit"),
        )
        .await?;
    let read = page_and_neighbours(&mut tx, &audit, take).await;
    let (page_entries, newer, older) = match read {
        Ok(read) => read,
        Err(error) => {
            tx.rollback().await?;
            return Err(error);
        }
    };
    tx.commit().await?;

    let links = LinkBuilder::new(&slug);
    let mut base: Vec<(&str, String)> = Vec::new();
    if let Some(name) = wanted.config_type {
        base.push(("filter[configType][eq]", name.to_owned()));
    }
    if let Some((name, id)) = wanted.record_id {
        base.push((RECORD_ID, prefixes.wire(name, &id.to_string())));
    }
    if let Some(id) = wanted.actor {
        base.push((ACTOR_ID, prefixes.wire(USERS, &id.to_string())));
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
    let at = |name: &'static str, position: String| {
        let mut pairs = resolved.clone();
        pairs.push((name, position));
        link(&links, &pairs)
    };
    let next = match (older, page_entries.last()) {
        (true, Some(last)) => Some(at("filter[before]", position(last, &bound)?)),
        _ => None,
    };
    let prev = match (newer, page_entries.first()) {
        (true, Some(newest)) => Some(at("filter[after]", position(newest, &bound)?)),
        _ => None,
    };
    let last = at("filter[after]", start);
    let mut self_pairs = resolved.clone();
    if let Some(sent) = wanted.before {
        self_pairs.push(("filter[before]", sent.to_owned()));
    }
    if let Some(sent) = wanted.after {
        self_pairs.push(("filter[after]", sent.to_owned()));
    }
    let data: Vec<Value> = page_entries
        .into_iter()
        .map(|entry| {
            let fields = readable.get(&entry.collection).cloned().unwrap_or_default();
            resource(entry, &fields, prefixes, &links)
        })
        .collect();
    let mut page_meta = json!({ "size": size.size });
    if let Some(requested) = size.requested {
        page_meta["requestedSize"] = json!(requested);
        page_meta["clamped"] = json!(true);
    }
    Ok(no_store(document(
        StatusCode::OK,
        json!({
            "data": data,
            "links": {
                "self": link(&links, &self_pairs),
                "first": link(&links, &first),
                "last": last,
                "prev": prev,
                "next": next,
            },
            "meta": { "page": page_meta, "range": { "since": since, "until": until } },
        }),
    )))
}

/// One page of `audit` (its `limit` is the page size plus one), newest first, and whether
/// entries lie newer (`prev`) and older (`next`) than it. The extra row answers the direction the
/// page read; one probe of a single row answers the other.
async fn page_and_neighbours(
    tx: &mut kn_db::TenantTx<'_>,
    audit: &AuditQuery<'_>,
    take: usize,
) -> Result<(Vec<AuditEntry>, bool, bool), ApiError> {
    let mut found = history::audit(&mut Tx::Tenant(tx), audit).await?;
    let more = found.len() > take;
    let reads_newer = matches!(audit.position, Some(AuditPosition::After(..)));
    if more {
        if reads_newer {
            // The extra row is the newest: it lies beyond the page, above it.
            found.remove(0);
        } else {
            found.truncate(take);
        }
    }
    let (newer, older) = match audit.position {
        // The newest page: nothing is newer.
        None => (false, more),
        Some(AuditPosition::Before(..)) => {
            let newer = match found.first() {
                Some(entry) => exists(tx, audit, AuditPosition::After(&entry.changed_at, entry.id)).await?,
                None => false,
            };
            (newer, more)
        }
        Some(AuditPosition::After(..)) => {
            let older = match found.last() {
                Some(entry) => exists(tx, audit, AuditPosition::Before(&entry.changed_at, entry.id)).await?,
                None => false,
            };
            (more, older)
        }
    };
    Ok((found, newer, older))
}

/// Whether one entry of `audit`'s filters lies past `position`.
async fn exists(
    tx: &mut kn_db::TenantTx<'_>,
    audit: &AuditQuery<'_>,
    position: AuditPosition<'_>,
) -> Result<bool, ApiError> {
    let probe = AuditQuery {
        position: Some(position),
        limit: 1,
        ..audit.clone()
    };
    Ok(!history::audit(&mut Tx::Tenant(tx), &probe).await?.is_empty())
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

fn entry_not_found() -> ApiError {
    ApiError::not_found("Config audit entry not found")
}

/// The parts of `<configType>/<recordId>/<versionId>`, or `None` when either id is no wire id of its
/// place (kn-dev spec p10/09 R21).
fn parse_entry_id<'i>(prefixes: &Prefixes, id: &'i str) -> Option<(&'i str, Uuid, Uuid)> {
    let mut parts = id.split('/');
    let (Some(config_type), Some(record), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some((
        config_type,
        prefixes.stored(config_type, record).ok()?,
        prefixes.stored(RECORD_VERSIONS, version).ok()?,
    ))
}

/// `GET /{slug}/api/admin/config/audit/{id}`: one entry, under the list's caller check and
/// readable types. An id the list would not show this caller is `404`.
pub(crate) async fn one(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &head).await?;
    let prefixes = state.pipeline.registry().prefixes();
    let (config_type, record, version) = parse_entry_id(prefixes, &id).ok_or_else(entry_not_found)?;
    let readable = readable(&state, &caller)?;
    let Some(fields) = readable.get(config_type) else {
        return Err(entry_not_found());
    };
    let types = [config_type.to_owned()];
    let audit = AuditQuery {
        types: &types,
        record_id: Some(record),
        actor: None,
        entry: Some(version),
        since: None,
        until: None,
        position: None,
        limit: 1,
    };
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("core-authz:config_audit"),
        )
        .await?;
    let found = match history::audit(&mut Tx::Tenant(&mut tx), &audit).await {
        Ok(found) => found,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    tx.commit().await?;
    let entry = found.into_iter().next().ok_or_else(entry_not_found)?;
    let links = LinkBuilder::new(&slug);
    Ok(no_store(document(
        StatusCode::OK,
        json!({ "data": resource(entry, fields, prefixes, &links) }),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefixes() -> Prefixes {
        Prefixes::of([
            ("profiles", "prf"),
            ("flows", "flw"),
            (USERS, "usr"),
            (RECORD_VERSIONS, "rvn"),
        ])
    }

    fn query(pairs: &str) -> QueryParams {
        kn_jsonapi::admit(Some(pairs), &POLICY).unwrap()
    }

    /// Kn-dev spec p10/09 R14, R18: every id of an entry and of its links is a wire id, and the
    /// entry's own id reads back.
    #[test]
    fn an_entry_serves_wire_ids() {
        let prefixes = prefixes();
        let (record, version, actor) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let entry = AuditEntry {
            id: version,
            collection: "profiles".into(),
            record_id: record,
            version: 2,
            change_type: "UPDATED".into(),
            change_source: "API".into(),
            changed_by: Some(actor),
            changed_fields: vec![],
            changed_at: "2026-11-07T09:15:02.123456Z".into(),
        };
        let served = resource(entry, &BTreeSet::new(), &prefixes, &LinkBuilder::new("acme"));
        let wire = |collection: &str, id: Uuid| prefixes.wire(collection, &id.to_string());
        let record_id = wire("profiles", record);
        let id = format!("profiles/{record_id}/{}", wire(RECORD_VERSIONS, version));
        assert_eq!(served["id"], json!(id));
        assert_eq!(served["attributes"]["recordId"], json!(record_id));
        assert_eq!(served["attributes"]["actorId"], json!(wire(USERS, actor)));
        assert_eq!(
            served["links"]["history"],
            json!(format!("/acme/api/profiles/{record_id}/_history/2"))
        );
        for uuid in [record, version, actor] {
            assert!(!served.to_string().contains(&uuid.to_string()), "{served}");
        }
        assert_eq!(parse_entry_id(&prefixes, &id), Some(("profiles", record, version)));
        for refused in [
            format!("profiles/{record}/{version}"),
            format!("flows/{record_id}/{}", wire(RECORD_VERSIONS, version)),
            format!("profiles/{record_id}/{record_id}"),
            format!("profiles/{record_id}"),
        ] {
            assert_eq!(parse_entry_id(&prefixes, &refused), None, "{refused}");
        }
    }

    /// Kn-dev spec p10/09 R23, R26: the id filters take wire ids of their place only.
    #[test]
    fn the_id_filters_take_wire_ids_only() {
        let prefixes = prefixes();
        let id = Uuid::now_v7();
        let profile = prefixes.wire("profiles", &id.to_string());
        let user = prefixes.wire(USERS, &id.to_string());
        let sent = query(&format!("{RECORD_ID}={profile}&{ACTOR_ID}={user}"));
        let found = wanted(&sent, &prefixes).unwrap();
        assert_eq!(found.record_id, Some(("profiles", id)), "the prefix names the type");
        assert_eq!(found.actor, Some(id));
        for refused in [
            format!("{RECORD_ID}={id}"),
            format!("{RECORD_ID}=12"),
            format!("filter[configType][eq]=flows&{RECORD_ID}={profile}"),
            format!("{ACTOR_ID}={id}"),
            format!("{ACTOR_ID}={profile}"),
            format!("filter[recordUUID][eq]={profile}"),
        ] {
            let error = wanted(&query(&refused), &prefixes).unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{refused}");
        }
    }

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
        let (at, id) = parse_position("filter[before]", &sent, &bound).unwrap();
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
            parse_position("filter[before]", &sent, &other).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(parse_position("filter[before]", "2-1-x-y", &bound).is_err());
        assert!(parse_position("filter[after]", "garbage", &bound).is_err());
    }
}
