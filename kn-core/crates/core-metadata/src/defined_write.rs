//! The write stage of defined values (kn-dev spec p10/11 R11, R13–R15, R17–R20, R22, R24–R26):
//! after the column checks, each `DEFINED_VALUES` field of the record is resolved to one published
//! set, pinned, and its `values` judged against the set's items by [`crate::defined::judge`].
//!
//! Every writer takes this stage (a request, a bulk row, a flow's record tool, a module write,
//! the re-validation job): it is the pipeline's, not a route's.
//!
//! **Security path** (spec p10/11): the per-key write gate and the pin are decided here.

use std::collections::{BTreeMap, BTreeSet};

use core_protection::{FieldKeys, Owner, Plain};
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::defined::{self, Candidate, FieldConfig, Item};
use crate::error::{FieldError, WriteError};
use crate::pipeline::Request;
use crate::protection::{self, Protected};
use crate::store::{Record, Tx};
use crate::{Actor, defined_sets};
use core_model::{Collection, Field};

/// `defined-fields.max-value-bytes` (R4).
pub const MAX_VALUE_BYTES: &str = "defined-fields.max-value-bytes";
/// `defined-fields.max-items-per-set` (R4).
pub const MAX_ITEMS_PER_SET: &str = "defined-fields.max-items-per-set";
/// `defined-fields.max-sets-per-field` (R4).
pub const MAX_SETS_PER_FIELD: &str = "defined-fields.max-sets-per-field";
/// `defined-fields.revalidate.batch` (R39).
pub const REVALIDATE_BATCH: &str = "defined-fields.revalidate.batch";

/// A seeded setting of the writer's tenant, `fallback` when no settings are wired.
pub async fn limit(settings: Option<&Settings>, tx: &Tx<'_, '_>, key: &str, fallback: u64) -> u64 {
    let (Some(settings), Some(tenant)) = (settings, tx.tenant()) else {
        return fallback;
    };
    match settings.tenant(tenant).await {
        Ok(view) => view.u64_or(key, fallback),
        Err(_) => fallback,
    }
}

macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
        .map_err(|e| WriteError::Internal(format!("defined values: {e}")))?
    };
}

/// Whether the caller holds a catalog permission (R24): a platform writer holds every one.
struct Caller<'a> {
    request: &'a Request<'a>,
    collection: &'a str,
}

impl defined::Holds for Caller<'_> {
    fn holds(&self, name: &str) -> bool {
        matches!(self.request.actor, Actor::Platform(_)) || self.request.holds(self.collection, name)
    }
}

/// The `DEFINED_VALUES` fields of a collection.
pub fn fields(collection: &Collection) -> impl Iterator<Item = &Field> {
    collection.fields.iter().filter(|f| f.entry.is_defined_values())
}

fn text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    }
}

/// Match the requested subset of a field's selector inputs using the same encoding as resolution.
pub fn matches_selector(record: &Record, inputs: &BTreeMap<&str, &str>) -> bool {
    inputs
        .iter()
        .all(|(field, expected)| text(record.get(*field)).as_deref() == Some(*expected))
}

/// The selector a record resolves with (R11): one string per `select` key; `None` when an input
/// is null (no exact match).
fn selector_of(config: &FieldConfig, merged: &Record) -> Option<BTreeMap<String, String>> {
    let mut selector = BTreeMap::new();
    for (key, field) in &config.select {
        selector.insert(key.clone(), text(merged.get(field))?);
    }
    Some(selector)
}

/// The date a record resolves at (R11): its `asOf` field, else the write's date.
fn as_of(config: &FieldConfig, merged: &Record, now: jiff::Timestamp) -> String {
    config
        .as_of
        .as_ref()
        .and_then(|name| text(merged.get(name)))
        .map(|s| s.chars().take(10).collect())
        .unwrap_or_else(|| now.to_zoned(jiff::tz::TimeZone::UTC).date().to_string())
}

/// Whether a write changes any selector input (R15).
fn inputs_changed(config: &FieldConfig, before: &Record, body: &Record) -> bool {
    config
        .select
        .values()
        .chain(config.as_of.iter())
        .any(|name| body.contains_key(name) && body.get(name) != before.get(name))
}

/// The set R11 resolves for `selector` at `as_of`, as the platform would read the candidates (the
/// writer's own node reach does not decide which set applies). `node` is the record's node.
pub async fn resolve_set(
    tx: &mut Tx<'_, '_>,
    field_id: Uuid,
    config: &FieldConfig,
    selector: Option<&BTreeMap<String, String>>,
    as_of: &str,
    node: Option<Uuid>,
    inherit: bool,
) -> Result<Option<String>, WriteError> {
    let Some(tenant) = tx.tenant().map(|t| t.as_uuid()) else {
        return Ok(None);
    };
    let to_map =
        |m: &BTreeMap<String, String>| -> Map<String, Value> { m.iter().map(|(k, v)| (k.clone(), json!(v))).collect() };
    let mut hashes = vec![defined_sets::selector_hash(&Map::new())];
    if let Some(selector) = selector {
        hashes.push(defined_sets::selector_hash(&to_map(selector)));
    }
    let rows = match tx {
        Tx::Tenant(tx) if inherit => {
            sqlx::query_as::<_, (Uuid, Value, String, Option<String>, i32, Option<i16>, bool)>(
                "SELECT * FROM kn_defined_value_candidates($1, $2, $3, $4)",
            )
            .bind(tenant)
            .bind(field_id)
            .bind(hashes)
            .bind(node)
            .fetch_all(tx.conn())
            .await
            .map_err(|e| WriteError::Internal(format!("defined values: {e}")))?
        }
        _ => {
            let query = sqlx::query_as::<_, (Uuid, Value, String, Option<String>, i32, Option<i16>, bool)>(
                "SELECT s.id, s.selector, s.effective_from::text, s.effective_to::text, s.version, \
                (SELECT min(c.depth) FROM org_node_closure c WHERE c.tenant_id = s.tenant_id \
                   AND c.ancestor_id = s.org_node_id AND c.descendant_id = $4), \
                EXISTS (SELECT 1 FROM org_node n WHERE n.tenant_id = s.tenant_id \
                   AND n.id = s.org_node_id AND n.parent_id IS NULL) \
         FROM field_definition_set s \
         WHERE s.tenant_id = $1 AND s.field_id = $2 AND s.status = 'published' \
           AND s.selector_hash = ANY($3)",
            )
            .bind(tenant)
            .bind(field_id)
            .bind(hashes)
            .bind(node);
            run!(tx, query, fetch_all)
        }
    };
    let mut roots = BTreeSet::new();
    let candidates: Vec<Candidate> = rows
        .into_iter()
        .map(|(id, selector, from, to, version, depth, root)| {
            if root {
                roots.insert(id.to_string());
            }
            Candidate {
                set: id.to_string(),
                selector: selector
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                            .collect()
                    })
                    .unwrap_or_default(),
                from,
                to,
                version: i64::from(version),
                depth: depth.map(i32::from),
            }
        })
        .collect();
    // A null input has no exact match (R11): only the default can answer.
    let exact = selector
        .cloned()
        .unwrap_or_else(|| BTreeMap::from([("\u{0}".to_owned(), String::new())]));
    Ok(defined::resolve(
        &candidates,
        &exact,
        as_of,
        config.fallback_default,
        config.node_inheritance_nearest,
        |c| roots.contains(&c.set),
    )
    .map(|c| c.set.clone()))
}

/// The items of a set, in order.
pub async fn load_items(tx: &mut Tx<'_, '_>, set: Uuid) -> Result<Vec<Item>, WriteError> {
    let Some(tenant) = tx.tenant().map(|t| t.as_uuid()) else {
        return Ok(Vec::new());
    };
    let rows: Vec<Value> = match tx {
        Tx::Tenant(tx) => sqlx::query_scalar("SELECT * FROM kn_defined_value_pinned_items($1, $2)")
            .bind(tenant)
            .bind(set)
            .fetch_all(tx.conn())
            .await
            .map_err(|e| WriteError::Internal(format!("defined values: {e}")))?,
        _ => {
            let query = sqlx::query_scalar::<_, Value>(
                "SELECT to_jsonb(d) FROM field_definition d WHERE d.tenant_id = $1 AND d.set_id = $2 \
         ORDER BY d.item_order NULLS LAST, d.key",
            )
            .bind(tenant)
            .bind(set);
            run!(tx, query, fetch_all)
        }
    };
    rows.iter()
        .map(|row| Item::from_record(&defined_sets::item_attributes(row)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| WriteError::Internal(format!("defined values: a stored item is malformed: {e}")))
}

fn uuid_of(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value).ok()
}

/// The encrypted portion of the write, kept outside the record seen by hooks.
pub(crate) struct EncryptedWrite<'a> {
    pub(crate) values: &'a mut Protected,
    pub(crate) keys: Option<&'a FieldKeys>,
    pub(crate) record: Option<Uuid>,
}

async fn previous_value(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    field: &Field,
    id: Uuid,
    keys: Option<&FieldKeys>,
) -> Result<Option<Plain>, WriteError> {
    let Some(envelope) = crate::store::envelope(tx, collection, id, field).await? else {
        return Ok(None);
    };
    let keys = keys.ok_or_else(|| WriteError::Internal("a protected write needs the field keys".into()))?;
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a protected write needs a tenant".into()))?;
    let slot = protection::slot(tenant.as_uuid(), collection, id, field)
        .ok_or_else(|| WriteError::Internal("a protected defined value needs a slot".into()))?;
    let unavailable = |_| WriteError::Unavailable {
        code: "KEY_UNAVAILABLE",
        detail: "The previous encrypted definition values could not be opened; nothing was written".to_owned(),
        retry_after_secs: 5,
    };
    keys.ensure_envelope(Owner::Tenant(tenant.as_uuid()), &envelope)
        .await
        .map_err(unavailable)?;
    keys.open(&slot, &envelope).map(Some).map_err(unavailable)
}

/// The candidate selected by the pipeline for one record and field during revalidation.
#[derive(Debug)]
pub struct Revalidation<'a> {
    collection: &'a str,
    field: &'a str,
    record: Uuid,
    candidate: std::sync::OnceLock<Uuid>,
}

impl<'a> Revalidation<'a> {
    /// Observe one attempt, including the selection made before a validation refusal.
    pub fn new(collection: &'a str, field: &'a str, record: Uuid) -> Self {
        Self {
            collection,
            field,
            record,
            candidate: std::sync::OnceLock::new(),
        }
    }

    /// The resolved candidate, if the write reached resolution and a set applied.
    pub fn candidate(&self) -> Option<Uuid> {
        self.candidate.get().copied()
    }

    fn matches(&self, collection: &str, field: &str, record: Option<Uuid>) -> bool {
        self.collection == collection && self.field == field && Some(self.record) == record
    }
}

/// The stage: resolves, pins and judges every `DEFINED_VALUES` field `body` writes (and, on a
/// change of selector input, every one that depends on it). `before` is the stored record of an
/// update. Replaces each field's value in `body` with the stored form.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn stage(
    registry: &core_model::SystemCollectionRegistry,
    settings: Option<&Settings>,
    tx: &mut Tx<'_, '_>,
    request: &Request<'_>,
    collection: &Collection,
    before: Option<&Record>,
    body: &mut Record,
    now: jiff::Timestamp,
    encrypted: EncryptedWrite<'_>,
) -> Result<(), WriteError> {
    let defined: Vec<&Field> = fields(collection).collect();
    if defined.is_empty() {
        return Ok(());
    }
    let caller = Caller {
        request,
        collection: collection.name(),
    };
    let mut errors: Vec<FieldError> = Vec::new();
    let catalog = crate::fields::tenant_catalog(registry, tx).await?;
    let max_bytes = limit(settings, tx, MAX_VALUE_BYTES, 65_536).await as usize;
    for field in defined {
        let name = field.name().to_owned();
        let raw = field.spec.type_config.clone().map(Value::Object);
        let config = match defined::parse_config(raw.as_ref()) {
            Ok(c) => c,
            Err(_) => {
                return Err(WriteError::Internal(format!(
                    "the config of DEFINED_VALUES field {name} is malformed"
                )));
            }
        };
        let revalidation = request
            .revalidation()
            .filter(|target| target.matches(collection.name(), &name, encrypted.record));
        let changed = revalidation.is_some()
            || match before {
                None => true,
                Some(b) => inputs_changed(&config, b, body),
            };
        let (previous, supplied) = if field.spec.encrypted {
            let supplied = encrypted.values.value(&name);
            let previous = match encrypted.record {
                Some(id) if changed || supplied.is_some_and(|value| !value.is_null()) => {
                    previous_value(tx, collection, field, id, encrypted.keys).await?
                }
                _ => None,
            };
            (previous, supplied)
        } else {
            (None, body.get(&name))
        };
        let stored_value = if field.spec.encrypted {
            previous.as_ref().map(core_protection::Plain::expose)
        } else {
            before.and_then(|record| record.get(&name))
        }
        .filter(|value| !value.is_null());
        // The value this write is judged on: the submitted one, else (a changed input) the stored.
        let submitted = match supplied {
            Some(v) => Some(v.clone()),
            None if changed && before.is_some() => stored_value.cloned(),
            None => None,
        };
        let Some(submitted) = submitted else { continue };
        if submitted.is_null() {
            continue;
        }
        let Some((client_set, values)) = defined::split(&submitted) else {
            continue;
        };
        let values = values.clone();
        let client_set = client_set.map(str::to_owned);
        let at = |suffix: &str| {
            if suffix.is_empty() {
                name.clone()
            } else {
                format!("{name}/{suffix}")
            }
        };
        if serde_json::to_vec(&values).map_or(0, |v| v.len()) > max_bytes {
            errors.push(FieldError::new(
                &at(""),
                defined::VALUES_TOO_LARGE,
                format!("The values are larger than {max_bytes} bytes"),
            ));
            continue;
        }
        // The merged record the selector and date read (R11).
        let mut merged = before.cloned().unwrap_or_default();
        merged.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
        // R13, R14: the pin.
        let pinned: Option<String> = stored_value
            .and_then(|v| defined::split(v))
            .and_then(|(s, _)| s.map(str::to_owned));
        let history_pin = request.history_pin(collection.name(), encrypted.record, &name);
        let repinned = history_pin.is_some_and(|set| pinned.as_deref() != Some(set));
        let set: Option<String> = if let Some(set) = history_pin {
            Some(set.to_owned())
        } else if !changed && pinned.is_some() {
            pinned
        } else {
            let Some(field_id) = field.id else {
                return Err(WriteError::Internal("a DEFINED_VALUES field without an id".into()));
            };
            let node = merged
                .get(core_model::tree::ORG_NODE_FIELD)
                .and_then(Value::as_str)
                .and_then(uuid_of);
            let selector = selector_of(&config, &merged);
            resolve_set(
                tx,
                field_id,
                &config,
                selector.as_ref(),
                &as_of(&config, &merged, now),
                node,
                true,
            )
            .await?
        };
        let mut write = |value| {
            if field.spec.encrypted {
                encrypted.values.replace(name.clone(), value);
            } else {
                body.insert(name.clone(), value);
            }
        };
        let Some(set) = set else {
            if values.is_empty() && !field.required {
                write(Value::Null);
            } else {
                errors.push(FieldError::new(
                    &at(""),
                    defined::NO_SET,
                    "No definition set applies to this record",
                ));
            }
            continue;
        };
        if let Some(client) = &client_set
            && collection
                .prefixes
                .stored_or_bare(defined_sets::SETS, client)
                .ok()
                // A version supplies the stored UUID. Only a historical write may accept it
                // for a collection that serves typed IDs.
                .or_else(|| history_pin.and_then(|_| uuid_of(client)))
                .is_none_or(|id| id.to_string() != set)
        {
            errors.push(FieldError::new(
                &at("set"),
                defined::SET_MISMATCH,
                "The set is chosen by the server from the record's own fields",
            ));
            continue;
        }
        let Some(set_id) = uuid_of(&set) else { continue };
        if let Some(revalidation) = revalidation {
            let _ = revalidation.candidate.set(set_id);
        }
        let items = load_items(tx, set_id).await?;
        if history_pin.is_some() && items.is_empty() {
            errors.push(FieldError::new(
                &at("set"),
                defined::NO_SET,
                "The historical definition set is unavailable",
            ));
            continue;
        }
        // R26: a key the caller may not write refuses the whole write; a key they cannot read
        // is kept as stored.
        let refused = defined::forbidden_keys(&items, &values, &caller);
        if let Some(key) = refused.first() {
            return Err(WriteError::Denied {
                detail: format!("The caller may not write the defined value '{key}'"),
                meta: Map::from_iter([(
                    "pointer".to_owned(),
                    json!(format!("/data/attributes/{name}/values/{key}")),
                )]),
            });
        }
        let stored_values: Map<String, Value> = if changed || repinned {
            Map::new()
        } else {
            stored_value
                .and_then(|v| defined::split(v))
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let submitted_values = if changed || repinned {
            values
        } else {
            defined::merge_back_unreadable(&items, &stored_values, &values, &caller)
        };
        let judged = defined::judge(
            &name,
            &items,
            &catalog,
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
            &submitted_values,
            before.is_none(),
        );
        if judged.errors.is_empty() {
            write(defined::join(Some(&set), judged.values));
        } else {
            errors.extend(judged.errors);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(WriteError::Validation(errors))
    }
}
