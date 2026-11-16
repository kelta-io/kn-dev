//! Spec p2/32 §9.5 → Definition changes: every definition write that can change what search
//! may index brings the index in line in its own transaction, under the `collection` row lock it
//! took first. Whatever stopped being indexable is purged (R11); whatever became indexable, or
//! moved between `fulltext` and `exact`, enqueues a reindex of the collection (R10).

use core_catalogs::FieldTypeCatalog;
use core_model::Classification;
use core_model::search::{Mode, indexable};
use core_storage::definition::{self, FieldAttributes, UserCollection, UserField};
use core_storage::search;
use kn_db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

use crate::definitions::{flag, text, uuid};
use crate::error::WriteError;
use crate::store::Record;

/// A `fields` record as the indexability rule reads it.
fn field_of(record: &Record) -> UserField {
    UserField {
        id: uuid(record, "id").unwrap_or_default(),
        name: text(record, "name").unwrap_or_default().to_owned(),
        column: text(record, "columnName").unwrap_or_default().to_owned(),
        type_key: text(record, "fieldType").unwrap_or_default().to_owned(),
        unique: false,
        active: record.get("active").and_then(Value::as_bool).unwrap_or(true),
        required: false,
        order: None,
        reference_target: None,
        attributes: FieldAttributes {
            encrypted: flag(record, crate::protection::ENCRYPTED),
            classification: text(record, "classification").and_then(Classification::parse),
            searchable: flag(record, "searchable"),
            ..Default::default()
        },
    }
}

/// How the field row `record` of `collection` is indexed, `None` when it is not.
pub(crate) fn mode_of(collection: &UserCollection, record: &Record, catalog: &FieldTypeCatalog) -> Option<Mode> {
    indexable(&search::facts(collection, &field_of(record), catalog)?)
}

/// Purges every index row of collection `id` that its definition, as `tx` now holds it, no
/// longer makes indexable; a collection that is gone or inactive loses all of them. With
/// `enqueue`, an active collection also gets a reindex job. Runs after the definition write,
/// with the `collection` row locked.
pub(crate) async fn reconcile(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    catalog: &FieldTypeCatalog,
    enqueue: bool,
) -> Result<(), WriteError> {
    let Some(collection) = definition::load_one(tx, id).await? else {
        search::purge_collection(tx, id).await?;
        return Ok(());
    };
    if !collection.active {
        search::purge_collection(tx, id).await?;
        return Ok(());
    }
    let catalog = collection.catalog(catalog);
    let keep: Vec<Uuid> = search::indexable_fields(&collection, &catalog)
        .into_iter()
        .map(|(field, _)| field.id)
        .collect();
    search::purge_except(tx, id, &keep).await?;
    if enqueue {
        search::enqueue(tx, Some(id), None).await?;
    }
    Ok(())
}

/// The collection `id` as `tx` holds it now, for the before-and-after comparison of a field
/// write.
pub(crate) async fn current(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<UserCollection>, WriteError> {
    Ok(definition::load_one(tx, id).await?)
}

/// The collections of the tenant with a field of type `key`, in id order.
const COLLECTIONS_OF_TYPE: &str = "SELECT DISTINCT f.collection_id FROM field f \
     JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND f.type = $2 AND c.system_collection IS NOT TRUE ORDER BY 1";

/// Spec p2/32 §9.5: a tenant's `CUSTOM_*` field type whose `search` changed locks each
/// collection with a field of the type, in id order, then purges what stopped being indexable
/// and reindexes when the type is searched now.
#[derive(Debug)]
pub(crate) struct FieldTypeSearch {
    pub(crate) lock_timeout: kn_config::Live<std::time::Duration>,
}

/// Name of [`FieldTypeSearch`].
pub(crate) const FIELD_TYPE_SEARCH: &str = "field-type-search";

impl crate::hooks::EffectHook for FieldTypeSearch {
    fn after_write<'a>(
        &'a self,
        context: crate::hooks::HookContext<'a>,
        tx: &'a mut crate::store::Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> futures::future::BoxFuture<'a, Result<Vec<kn_outbox::PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let Some(previous) = previous else {
                return Ok(Vec::new());
            };
            let key = text(stored, "key").unwrap_or_default().to_owned();
            if previous.get("search") == stored.get("search")
                || !key.starts_with(definition::TENANT_TYPE_PREFIX)
                || !matches!(tx, crate::store::Tx::Tenant(_))
            {
                return Ok(Vec::new());
            }
            let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
            let tenant = crate::definitions::tenant_tx(tx)?;
            let predicate = tenant.tenant_predicate(kn_db::TableTenancy::Tenant).value();
            let ids: Vec<Uuid> = sqlx::query_scalar(COLLECTIONS_OF_TYPE)
                .bind(predicate)
                .bind(&key)
                .fetch_all(tenant.conn())
                .await
                .map_err(|e| WriteError::Db(e.into()))?;
            let searched = !matches!(text(stored, "search"), None | Some("none"));
            for id in ids {
                crate::definitions::lock_collection(tenant, self.lock_timeout.get(), id).await?;
                reconcile(tenant, id, &catalog, searched).await?;
            }
            Ok(Vec::new())
        })
    }
}
