//! The definition rules of a protected field (spec p2/21 R9, R10, R13, R15): what `encrypted` and
//! `classification` may sit on, and what they refuse beside them. Every route that writes a
//! definition reaches these through the `fields` validator, so no route has a list of its own.

use std::collections::BTreeMap;

use base64::Engine as _;
use core_catalogs::{FieldTypeEntry, StorageConfig, StorageType};
use core_model::{Classification, Collection, Field};
use core_protection::{FieldKeys, Plain, Slot, StorageTag};
use kn_config::Secret;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::definitions::{flag, invalid, text};
use crate::error::{FieldError, WriteError};
use crate::messages::render;
use crate::store::{Record, SealedColumn};
use crate::validate::{Mode, check_value};

/// The attribute that carries `encrypted`.
pub const ENCRYPTED: &str = "encrypted";
/// The attribute that carries `classification`.
pub const CLASSIFICATION: &str = "classification";

/// The attributes a protected field refuses: each is a plaintext copy, an oracle or an unbuilt
/// transition (spec p2/21 R13).
pub const REFUSED: [&str; 5] = [
    "uniqueConstraint",
    "immutable",
    "systemMaintained",
    "searchable",
    "trackHistory",
];

/// The catalog keys refused by name: their dependency rules read stored values, and their domain
/// is public in the schema (spec p2/21 C9).
const REFUSED_TYPES: [&str; 2] = ["PICKLIST", "MULTI_PICKLIST"];

fn class(record: &Record) -> Option<Classification> {
    text(record, CLASSIFICATION).and_then(Classification::parse)
}

fn is_secret(record: &Record) -> bool {
    class(record) == Some(Classification::Secret)
}

/// Whether a `fields` row is protected.
pub fn is_protected(record: &Record) -> bool {
    flag(record, ENCRYPTED) || is_secret(record)
}

/// Stage 6, create: a secret is encrypted unless the caller says otherwise, which the validator
/// refuses (spec p2/21 R10). A sent `null` means absent, and the field default then applies.
pub fn fill(record: &mut Record) {
    if record.get(ENCRYPTED).is_none_or(Value::is_null) {
        record.remove(ENCRYPTED);
        if is_secret(record) {
            record.insert(ENCRYPTED.into(), json!(true));
        }
    }
}

fn storable(storage: StorageType, config: &StorageConfig) -> bool {
    StorageTag::of(storage).is_some() && !config.many
}

/// Whether a field of `entry` may be encrypted (spec p2/21 R13): by its storage, its config, its
/// companions and its flags, so a tenant's `CUSTOM_` type follows the same test.
pub fn encryptable(entry: &FieldTypeEntry) -> bool {
    !entry.computed
        && !entry.is_unique()
        && entry.relationship.is_none()
        && !REFUSED_TYPES.contains(&entry.key.as_str())
        && entry
            .storage_type
            .is_some_and(|storage| storable(storage, &entry.config()))
        && entry
            .companions()
            .iter()
            .all(|companion| storable(companion.storage_type, &companion.config()))
}

/// Stage 8: every problem of `after`, a `fields` row. `entry` is its type; `None` leaves the type
/// to the rules that report it. No message echoes a value.
pub fn problems(entry: Option<&FieldTypeEntry>, before: Option<&Record>, after: &Record) -> Vec<FieldError> {
    if let Some(before) = before {
        let fixed = fixed_problems(before, after);
        if !fixed.is_empty() {
            return fixed;
        }
    }
    let encrypted = flag(after, ENCRYPTED);
    let secret = is_secret(after);
    let searchable = flag(after, "searchable");
    if !encrypted && !secret {
        return if class(after) == Some(Classification::Sensitive) && searchable {
            vec![invalid(CLASSIFICATION, "A sensitive field cannot be searchable")]
        } else {
            Vec::new()
        };
    }
    if secret && !encrypted {
        return vec![invalid(ENCRYPTED, "A secret field is always encrypted")];
    }
    // The class names the refusal when it is what protects the field.
    let pointer = if secret { CLASSIFICATION } else { ENCRYPTED };
    let mut errors = Vec::new();
    if entry.is_some_and(|entry| !encryptable(entry)) {
        errors.push(invalid(pointer, "A field of this type cannot be encrypted"));
    }
    for attribute in REFUSED {
        if flag(after, attribute) {
            errors.push(invalid(pointer, format!("A protected field cannot set '{attribute}'")));
        }
    }
    if after.get("defaultValue").is_some_and(|value| !value.is_null()) {
        errors.push(invalid(pointer, "A protected field cannot have a default value"));
    }
    errors
}

/// R9: `encrypted` and the `secret` class are fixed at creation.
fn fixed_problems(before: &Record, after: &Record) -> Vec<FieldError> {
    let stored = before.get(ENCRYPTED).cloned().unwrap_or(json!(false));
    let mut errors = Vec::new();
    if after.get(ENCRYPTED).unwrap_or(&stored) != &stored {
        errors.push(invalid(ENCRYPTED, "encrypted cannot be changed after creation"));
    }
    if is_secret(before) != is_secret(after) {
        errors.push(invalid(
            CLASSIFICATION,
            "The secret class cannot be added or removed after creation",
        ));
    }
    errors
}

/// The protected values of one write: out of the body before any clone, hook or stage (spec
/// p2/21 Annex B), so nothing but this map holds them until they are sealed.
#[derive(Debug, Default)]
pub struct Protected(BTreeMap<String, Plain>);

impl Protected {
    /// Moves every protected field's value out of `body`.
    pub fn split(collection: &Collection, body: &mut Record) -> Self {
        Self(
            collection
                .protected()
                .filter_map(|field| {
                    let name = field.name();
                    body.remove(name).map(|value| (name.to_owned(), Secret::new(value)))
                })
                .collect(),
        )
    }

    /// Whether the write supplied no protected field.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn value(&self, field: &str) -> Option<&Value> {
        self.0.get(field).map(Secret::expose)
    }

    pub(crate) fn replace(&mut self, field: String, value: Value) {
        self.0.insert(field, Secret::new(value));
    }

    /// The names the write supplied.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    /// The names the write supplied with a value, not `null` (spec p2/30 C8: a create lists these).
    pub fn valued(&self) -> impl Iterator<Item = &String> {
        self.0
            .iter()
            .filter(|(_, value)| !value.expose().is_null())
            .map(|(name, _)| name)
    }

    /// Stages 6 to 8 of the map: the same coercion and per-field rules as a plain field, in
    /// place. `required` is judged here: absent or `null` on create, `null` on update (R12). No
    /// message holds a value.
    pub fn check(&mut self, collection: &Collection, mode: Mode) -> Result<(), WriteError> {
        let mut errors = Vec::new();
        for field in collection.protected() {
            let name = field.name();
            let Some(value) = self.0.get_mut(name) else {
                // Kn-dev spec p8/13 R8: a conditional field's `required` is stage 8a′'s.
                if mode == Mode::Create && field.required && field.applicable_when.is_none() {
                    errors.push(FieldError::new(name, "nullable", render("nullable", &[])));
                }
                continue;
            };
            let config = field.config();
            let coerced = field.coerce(value.expose().clone());
            if check_value(field, &coerced, &mut errors) {
                *value = Secret::new(field.storage().normalize(&config, &coerced));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(WriteError::Validation(errors))
        }
    }

    /// Makes the tenant's `ACTIVE` field DEK available before the stage that seals (spec p10/18
    /// R8, R10): a write that must seal and cannot get it commits nothing, `503 KEY_UNAVAILABLE`
    /// when the provider did not answer and `409 TENANT_KEY_REVOKED` when the key is revoked or
    /// destroyed. A write with no protected value needs no key and is never affected.
    pub async fn ensure_key(&self, keys: Option<&FieldKeys>, tenant: Option<Uuid>) -> Result<(), WriteError> {
        if self.0.values().all(|value| value.expose().is_null()) {
            return Ok(());
        }
        let (Some(keys), Some(tenant)) = (keys, tenant) else {
            return Ok(());
        };
        keys.ensure_seal(core_protection::Owner::Tenant(tenant), core_protection::PURPOSE_FIELD)
            .await
            .map_err(|error| match error {
                core_protection::KeyError::Unavailable => WriteError::Unavailable {
                    code: "KEY_UNAVAILABLE",
                    detail: "The encryption key service did not answer; nothing was written".to_owned(),
                    retry_after_secs: 5,
                },
                core_protection::KeyError::Revoked | core_protection::KeyError::Destroyed => WriteError::Conflict {
                    code: "TENANT_KEY_REVOKED",
                    detail: "This tenant's encryption keys are revoked; protected values cannot be written".to_owned(),
                    meta: serde_json::Map::new(),
                },
                core_protection::KeyError::Unknown | core_protection::KeyError::Invalid => {
                    WriteError::Internal("a protected write could not get its key".into())
                }
            })
    }

    /// [`Self::seal`], asking for the key once more when the cache lost it since [`Self::ensure_key`]
    /// (spec p10/18 R19: a broadcast evicts a pod's keys, the pod's own first key included, so a
    /// seal can meet an evicted cache between the two). A write that still cannot get the key
    /// commits nothing, `503 KEY_UNAVAILABLE`.
    pub async fn seal_ready(
        &self,
        keys: Option<&FieldKeys>,
        tenant: Option<Uuid>,
        collection: &Collection,
        id: Uuid,
    ) -> Result<Vec<SealedColumn>, WriteError> {
        match self.seal(keys, tenant, collection, id) {
            Err(WriteError::Unavailable {
                code: "KEY_UNAVAILABLE",
                ..
            }) => {
                self.ensure_key(keys, tenant).await?;
                self.seal(keys, tenant, collection, id)
            }
            other => other,
        }
    }

    /// The map as columns of record `id`, each value sealed to its slot (R18). A failed seal is
    /// an internal error, and commits nothing (R3).
    pub fn seal(
        &self,
        keys: Option<&FieldKeys>,
        tenant: Option<Uuid>,
        collection: &Collection,
        id: Uuid,
    ) -> Result<Vec<SealedColumn>, WriteError> {
        if self.0.is_empty() {
            return Ok(Vec::new());
        }
        let keys = keys.ok_or_else(|| WriteError::Internal("a protected write needs the field keys".into()))?;
        let tenant = tenant.ok_or_else(|| WriteError::Internal("a protected write needs a tenant".into()))?;
        self.0
            .iter()
            .map(|(name, value)| {
                let field = collection
                    .field(name)
                    .ok_or_else(|| WriteError::Internal(format!("{} has no field {name}", collection.name())))?;
                let envelope = if value.expose().is_null() {
                    None
                } else {
                    let slot = slot(tenant, collection, id, field)
                        .ok_or_else(|| WriteError::Internal(format!("field {name} has no slot")))?;
                    let sealed = keys.seal(&slot, value.expose()).map_err(|error| match error {
                        core_protection::SealFailure::KeyUnavailable => WriteError::Unavailable {
                            code: "KEY_UNAVAILABLE",
                            detail: "The encryption key service did not answer; nothing was written".to_owned(),
                            retry_after_secs: 5,
                        },
                        core_protection::SealFailure::KeyRevoked => WriteError::Conflict {
                            code: "TENANT_KEY_REVOKED",
                            detail: "This tenant's encryption keys are revoked; protected values cannot be written"
                                .to_owned(),
                            meta: serde_json::Map::new(),
                        },
                        other => WriteError::Internal(format!("field {name}: {other}")),
                    })?;
                    Some(sealed)
                };
                Ok(SealedColumn {
                    column: field.column.clone(),
                    envelope,
                })
            })
            .collect()
    }
}

/// The ciphertext of one row's encrypted served fields, by field name, beside its [`Record`] (spec
/// p2/21 Annex B). It has no `Serialize`: the response projection is what opens it. `None` is SQL
/// `NULL`, the value `null`.
#[derive(Clone, Default)]
pub struct Sealed(BTreeMap<String, Option<Vec<u8>>>);

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Sealed {
    /// The ciphertext of a row read as JSON text keyed by column, each protected column as
    /// Base64. A field the statement did not select is absent.
    pub fn of_row(collection: &Collection, row: &str) -> Result<Self, WriteError> {
        if !collection.has_protected() {
            return Ok(Self::default());
        }
        let row: serde_json::Map<String, Value> =
            serde_json::from_str(row).map_err(|_| WriteError::Internal(format!("row of {}", collection.table())))?;
        let mut sealed = BTreeMap::new();
        for field in collection.protected().filter(|field| !field.spec.server_only) {
            let envelope = match row.get(&field.column) {
                None => continue,
                Some(Value::String(text)) => {
                    // `encode(…, 'base64')` breaks its lines.
                    let text: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(text)
                        .map_err(|_| WriteError::Internal(format!("column of field {}", field.name())))?;
                    Some(bytes)
                }
                Some(_) => None,
            };
            sealed.insert(field.name().to_owned(), envelope);
        }
        Ok(Self(sealed))
    }

    /// The field's ciphertext: `None` when it was not selected, `Some(None)` for `null`.
    pub fn get(&self, field: &str) -> Option<Option<&[u8]>> {
        self.0.get(field).map(Option::as_deref)
    }

    /// The ciphertexts of the row's selected protected fields.
    pub fn envelopes(&self) -> impl Iterator<Item = &[u8]> {
        self.0.values().filter_map(|envelope| envelope.as_deref())
    }

    /// Whether the row holds no selected protected field.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The companion suffix of `field`, or empty.
pub fn part(field: &Field) -> &str {
    field
        .companion_of
        .as_deref()
        .and_then(|owner| field.name().strip_prefix(owner))
        .and_then(|rest| rest.strip_prefix('_'))
        .unwrap_or_default()
}

/// The slot of `field` of record `id`; `None` when the definition has no identity to bind, which
/// only a system collection lacks, and those refuse `encrypted` (R14).
pub fn slot<'f>(tenant: Uuid, collection: &Collection, id: Uuid, field: &'f Field) -> Option<Slot<'f>> {
    Some(Slot {
        tenant,
        collection: collection.id?,
        record: id,
        field: field.id?,
        part: part(field),
        storage: StorageTag::of(field.storage())?,
    })
}

/// Whether `body` names a protected field: a caller that skipped the split (spec p2/21 Annex B).
pub fn named_in(collection: &Collection, body: &Record) -> bool {
    collection.protected().any(|field| body.contains_key(field.name()))
}

#[cfg(test)]
mod tests;
