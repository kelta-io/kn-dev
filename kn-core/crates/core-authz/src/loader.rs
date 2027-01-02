//! Repeatable tenant compiler inputs (p2/14). This module opens its own REPEATABLE READ
//! READ ONLY transaction; callers cannot accidentally supply an ordinary READ COMMITTED tx.
//! No cache mutation or SQL is part of the pure compiler itself.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use core_model::SystemCollectionRegistry;
use core_storage::definition::{self, UserCollection};
use kn_db::{Db, TenantScope};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::{Action, CatalogEntry, CollectionAccess, Crud, Visibility};
use crate::compiler::{CollectionInput, FieldRow, Input, OwnerRule, ProfileInput, Refused};
use crate::service_grants::{self, Grantable};
use crate::snapshot::Generation;

/// Complete compiler inputs plus the user registry metadata read in that identical snapshot.
/// The lifecycle must install/compare this metadata before publishing its compiled policies.
#[derive(Debug)]
pub struct Loaded {
    /// Tenant lifecycle status read in the same snapshot as the durable revision.
    pub status: kn_service::TenantStatus,
    /// Pure immutable compiler input.
    pub input: Input,
    /// The matching user definitions, including inactive definitions retained by the registry.
    pub user_collections: Vec<UserCollection>,
    /// Resolved active metadata used by the compiler and fingerprint.
    pub served: BTreeMap<Uuid, core_model::Collection>,
}

fn refused(error: impl std::fmt::Display) -> Refused {
    Refused(error.to_string().chars().take(1024).collect())
}

const REVISION: &str = "SELECT revision FROM authz_revision WHERE tenant_id = $1";
/// One [`PROFILES`] row: id, service principal, delegation, delegated user collections, delegated
/// direct actions and (kn-dev spec p8/06 R3) the delegated read-only names.
type ProfileRow = (Uuid, bool, bool, Option<Value>, bool, Option<Value>);

/// The profile read of a bundle build; a test waits for it by its text in `pg_stat_activity`.
pub const PROFILES: &str = "SELECT id, service_principal, delegation, delegated_user_collections, delegated_direct_actions, delegated_read_only_system FROM profile WHERE tenant_id = $1 ORDER BY id";
const GUEST: &str = "SELECT id FROM profile WHERE tenant_id = $1 AND name = 'Guest' AND is_system IS TRUE";
const SYSTEM: &str = "SELECT profile_id, permission_name FROM profile_system_permission WHERE tenant_id = $1 ORDER BY profile_id, permission_name";
const CATALOG: &str = "SELECT name, platform_only, data_actions, coalesce(copies, '[]'::jsonb), service_grantable, delegation_grantable, delegation_readable FROM permission WHERE tenant_id = $1 ORDER BY name";
const COLLECTIONS: &str = "SELECT id, name, coalesce(system_collection, false) FROM collection WHERE tenant_id = $1 AND coalesce(active, true) ORDER BY id";
const OBJECTS: &str = "SELECT g.profile_id, g.collection_id, g.can_create, g.can_read, g.can_edit, g.can_delete, coalesce(g.owner_custodian, false) \
    FROM profile_object_permission g JOIN collection c ON c.tenant_id = g.tenant_id AND c.id = g.collection_id \
    WHERE g.tenant_id = $1 AND coalesce(c.active, true) ORDER BY g.profile_id, g.collection_id";
const FIELD_GRANTS: &str = "SELECT g.profile_id, g.field_id, g.visibility \
    FROM profile_field_permission g JOIN field f ON f.tenant_id = g.tenant_id AND f.id = g.field_id \
    WHERE g.tenant_id = $1 AND coalesce(f.active, true) ORDER BY g.profile_id, g.field_id";
/// The collections only their module writes (kn-dev spec p4/12 C32), each with the module whose
/// package created it; a collection without that provenance has no writer.
pub const MODULE_WRITTEN: &str = "SELECT c.id, p.package_key FROM collection c \
    LEFT JOIN package_resource p ON p.tenant_id = c.tenant_id AND p.resource_type = 'collections' \
    AND p.resource_id = c.id AND p.package_key LIKE 'module:%' \
    WHERE c.tenant_id = $1 AND c.writable_by = 'module' ORDER BY c.id, p.package_key";
/// The collections a module's package created (not adopted), each with that package's key
/// (`module:<id>`): their owner scope does not narrow that module's install principals (kn-dev spec
/// p6/02 C7b).
pub const MODULE_CREATED: &str = "SELECT p.resource_id, p.package_key FROM package_resource p \
    WHERE p.tenant_id = $1 AND p.resource_type = 'collections' AND p.package_key LIKE 'module:%' \
    AND p.ownership = 'CREATED' ORDER BY p.resource_id, p.package_key";
/// Each install's module and its principal's profile.
pub const MODULE_PROFILES: &str = "SELECT m.module_id, u.profile_id FROM tenant_module m \
    JOIN platform_user u ON u.tenant_id = m.tenant_id AND u.id = m.principal_id \
    WHERE m.tenant_id = $1 AND u.profile_id IS NOT NULL ORDER BY m.module_id";
/// The served set of module routes (kn-dev spec p4/06 C7): the rows of the installs whose `status`
/// is `active`, in one query joined to `tenant_module`, sorted by route id.
pub const SERVED_MODULE_ROUTES: &str = "SELECT r.definition FROM tenant_module_route r \
    JOIN tenant_module m ON m.tenant_id = r.tenant_id AND m.id = r.tenant_module_id \
    WHERE r.tenant_id = $1 AND m.status = 'active' ORDER BY r.definition->>'id' COLLATE \"C\"";
const FIELDS: &str = "SELECT f.id, f.collection_id, f.name, jsonb_build_object(\
    'name', f.name, 'collectionId', f.collection_id, 'type', f.type, 'active', coalesce(f.active, true), \
    'column', f.column_name, 'required', coalesce(f.required, false), 'immutable', coalesce(f.immutable, false), \
    'systemMaintained', coalesce(f.system_maintained, false), 'referenceTarget', f.reference_target, \
    'picklist', f.picklist, \
    'referenceCollectionId', f.reference_collection_id, 'relationshipName', f.relationship_name, 'inverseName', f.inverse_name) \
    FROM field f WHERE f.tenant_id = $1 ORDER BY f.id";

/// A stored `delegatedUserCollections` (kn-dev spec p5/14 C5): a JSON array of record actions.
fn user_collection_actions(actions: &Value) -> Result<Crud, Refused> {
    let mut crud = Crud::default();
    for action in actions
        .as_array()
        .ok_or_else(|| refused("delegatedUserCollections is not an array"))?
    {
        let action = action
            .as_str()
            .and_then(Action::from_word)
            .ok_or_else(|| refused("delegatedUserCollections holds an unknown action"))?;
        crud.set(action);
    }
    Ok(crud)
}

/// The profiles that write a collection `writableBy: module` whose package is `package`
/// (`module:<id>`): the principals of that module's installs. A collection without that provenance
/// has none (kn-dev spec p4/12 C32).
pub fn module_writers(package: Option<&str>, module_profiles: &[(String, Uuid)]) -> BTreeSet<Uuid> {
    let Some(module) = package.and_then(|key| key.strip_prefix("module:")) else {
        return BTreeSet::new();
    };
    module_profiles
        .iter()
        .filter(|(id, _)| id == module)
        .map(|(_, profile)| *profile)
        .collect()
}

/// The profiles that write a core-package collection `writableBy: modules` (kn-dev spec p4/13
/// C2): every install's principal. Whether one may create, edit or delete is its consent's grant.
pub fn all_module_writers(module_profiles: &[(String, Uuid)]) -> BTreeSet<Uuid> {
    module_profiles.iter().map(|(_, profile)| *profile).collect()
}

/// Authoritative lightweight ordinary-lifecycle observation. Missing rows, invalid
/// revisions and unavailable SQL fail closed. Full builds use the complete loader below.
pub(crate) async fn head(db: &Db, scope: &TenantScope) -> Result<(Generation, kn_service::TenantStatus), Refused> {
    let mut tx = db
        .begin_tenant_read(scope, kn_db::NodeBinding::root("core-authz:loader"))
        .await
        .map_err(refused)?;
    let (revision, status): (i64, String) = sqlx::query_as(
        "SELECT a.revision, t.status FROM authz_revision a JOIN tenant t ON t.id = a.tenant_id WHERE a.tenant_id = $1",
    )
    .bind(scope.id().as_uuid())
    .fetch_one(tx.conn())
    .await
    .map_err(refused)?;
    let generation = Generation::new(revision).ok_or_else(|| refused("invalid durable authorization revision"))?;
    let status = status.parse().map_err(refused)?;
    tx.commit().await.map_err(refused)?;
    Ok((generation, status))
}

/// Reads all tenant inputs and matching user registry metadata in one repeatable snapshot.
/// Called only from startup/config lifecycle, never to fill a request-side cache.
pub async fn load(db: &Db, scope: &TenantScope, registry: &SystemCollectionRegistry) -> Result<Loaded, Refused> {
    load_after_revision(db, scope, registry, || std::future::ready(())).await
}

// The private hook lets repository fixtures pause between reads without adding a production
// debug endpoint, operator switch or externally supplied transaction/isolation choice.
async fn load_after_revision<F, Fut>(
    db: &Db,
    scope: &TenantScope,
    registry: &SystemCollectionRegistry,
    after_revision: F,
) -> Result<Loaded, Refused>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tx = db
        .begin_tenant_read(scope, kn_db::NodeBinding::root("core-authz:loader"))
        .await
        .map_err(refused)?;
    let tenant = scope.id();
    let id = tenant.as_uuid();
    let generation = sqlx::query_scalar::<_, i64>(REVISION)
        .bind(id)
        .fetch_one(tx.conn())
        .await
        .map_err(refused)?;
    let generation = Generation::new(generation).ok_or_else(|| refused("invalid durable authorization revision"))?;
    let status: String = sqlx::query_scalar("SELECT status FROM tenant WHERE id = $1")
        .bind(id)
        .fetch_one(tx.conn())
        .await
        .map_err(refused)?;
    let status = status.parse().map_err(refused)?;
    after_revision().await;
    let profile_rows: Vec<ProfileRow> = sqlx::query_as(PROFILES)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    // Kn-dev spec p5/14 C5: a delegation profile's actions on every user collection. Only a
    // delegation profile's count; an unknown word fails closed, as an unknown data action does.
    let mut user_collections: BTreeMap<Uuid, Crud> = BTreeMap::new();
    for (profile, _, delegation, actions, _, _) in &profile_rows {
        let Some(actions) = actions.as_ref().filter(|_| *delegation) else {
            continue;
        };
        user_collections.insert(*profile, user_collection_actions(actions)?);
    }
    // Kn-dev spec p5/16 C6: the delegation profiles with `delegatedDirectActions`.
    let direct_actions: BTreeSet<Uuid> = profile_rows
        .iter()
        .filter(|(_, _, delegation, _, direct, _)| *delegation && *direct)
        .map(|(id, ..)| *id)
        .collect();
    // Kn-dev spec p8/06 R3: a delegation profile's read-only system names, filtered by the catalog
    // below (`delegationReadable`, not `platformOnly`).
    let read_only_named: BTreeMap<Uuid, BTreeSet<String>> = profile_rows
        .iter()
        .filter(|(_, _, delegation, ..)| *delegation)
        .filter_map(|(id, _, _, _, _, names)| {
            let names = names.as_ref()?.as_array()?;
            Some((*id, names.iter().filter_map(Value::as_str).map(str::to_owned).collect()))
        })
        .collect();
    let profile_rows: Vec<(Uuid, bool, bool)> = profile_rows
        .into_iter()
        .map(|(id, service, delegation, _, _, _)| (id, service, delegation))
        .collect();
    // Kn-dev spec p5/01 C2, C6: a delegation profile is a service profile whose grants follow
    // `delegationGrantable`, not the service rule.
    let service_profiles: BTreeSet<Uuid> = profile_rows
        .iter()
        .filter(|(_, service, delegation)| *service && !*delegation)
        .map(|(id, _, _)| *id)
        .collect();
    let delegation_profiles: BTreeSet<Uuid> = profile_rows
        .iter()
        .filter(|(_, _, delegation)| *delegation)
        .map(|(id, _, _)| *id)
        .collect();
    let profile_ids = profile_rows.into_iter().map(|(id, _, _)| id);
    let guest_profile: Option<Uuid> = sqlx::query_scalar(GUEST)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(refused)?;
    let mut profiles: BTreeMap<Uuid, ProfileInput> = profile_ids
        .map(|id| {
            let profile = ProfileInput {
                user_collections: user_collections.get(&id).copied().unwrap_or_default(),
                ..ProfileInput::default()
            };
            (id, profile)
        })
        .collect();
    let catalog_rows: Vec<(String, bool, Value, Value, bool, bool, bool)> = sqlx::query_as(CATALOG)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    let mut catalog = Vec::new();
    let mut flagged = BTreeSet::new();
    let mut not_delegable = BTreeSet::new();
    let mut readable = BTreeSet::new();
    for (name, platform_only, actions, copies, service_grantable, delegation_grantable, delegation_readable) in
        catalog_rows
    {
        if delegation_readable && !platform_only {
            readable.insert(name.clone());
        }
        if !service_grantable {
            flagged.insert(name.clone());
        }
        if !delegation_grantable || platform_only {
            not_delegable.insert(name.clone());
        }
        let actions = actions
            .as_array()
            .ok_or_else(|| refused("catalog dataActions is not an array"))?;
        let data_actions = actions
            .iter()
            .map(|action| {
                action
                    .as_str()
                    .and_then(Action::from_word)
                    .ok_or_else(|| refused("catalog contains an unknown data action"))
            })
            .collect::<Result<_, _>>()?;
        let copies = serde_json::from_value(copies).map_err(refused)?;
        catalog.push(CatalogEntry {
            name,
            platform_only,
            data_actions,
            copies,
        });
    }
    let system: Vec<(Uuid, String)> = sqlx::query_as(SYSTEM)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    for (profile, name) in system {
        profiles
            .get_mut(&profile)
            .ok_or_else(|| refused("unknown system-grant profile"))?
            .permissions
            .insert(name);
    }
    type ObjectRow = (Uuid, Uuid, bool, bool, bool, bool, bool);
    let object_rows: Vec<ObjectRow> = sqlx::query_as(OBJECTS)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    let mut custodians: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
    for (profile, collection, create, read, edit, delete, custodian) in object_rows {
        // Explicit custody never adds a record action. A grant must include read to
        // qualify, keeping the reference lookup exception limited to readable rows.
        if custodian
            && read
            && Some(profile) != guest_profile
            && !service_profiles.contains(&profile)
            && !delegation_profiles.contains(&profile)
        {
            custodians.entry(collection).or_default().insert(profile);
        }
        profiles
            .get_mut(&profile)
            .ok_or_else(|| refused("unknown object-grant profile"))?
            .objects
            .insert(
                collection,
                Crud {
                    create,
                    read,
                    edit,
                    delete,
                },
            );
    }
    let field_grants: Vec<(Uuid, Uuid, String)> = sqlx::query_as(FIELD_GRANTS)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    for (profile, field, visibility) in field_grants {
        // An unknown stored visibility is the tightest: it never reads as VISIBLE.
        let visibility = Visibility::parse(&visibility).unwrap_or(Visibility::Hidden);
        profiles
            .get_mut(&profile)
            .ok_or_else(|| refused("unknown field-grant profile"))?
            .field_grants
            .insert(field, visibility);
    }
    let user_collections = definition::load_all(&mut tx).await.map_err(refused)?;
    let data: BTreeMap<Uuid, &UserCollection> = user_collections.iter().map(|c| (c.id, c)).collect();
    let rows: Vec<(Uuid, String, bool)> = sqlx::query_as(COLLECTIONS)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    let module_profiles: Vec<(String, Uuid)> = sqlx::query_as(MODULE_PROFILES)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    let module_written: Vec<(Uuid, Option<String>)> = sqlx::query_as(MODULE_WRITTEN)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    let mut writers: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
    for (collection, package) in module_written {
        writers.insert(collection, module_writers(package.as_deref(), &module_profiles));
    }
    let module_created: Vec<(Uuid, String)> = sqlx::query_as(MODULE_CREATED)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    for (collection, package) in module_created {
        custodians
            .entry(collection)
            .or_default()
            .extend(module_writers(Some(&package), &module_profiles));
    }
    let mut collections = Vec::new();
    let mut served = BTreeMap::new();
    for (id, name, system) in rows {
        let resolved = if system {
            registry
                .get(&name)
                .ok_or_else(|| refused("active system metadata is not served by this registry"))?
                .clone()
        } else {
            data.get(&id)
                .ok_or_else(|| refused("missing user collection definition"))?
                .resolve(registry)
                .map_err(|errors| refused(errors.join("; ")))?
        };
        // Kn-dev spec p4/13 C2: a core-package collection `writableBy: modules` is written by the
        // install principals of every module, under the grants each one's consent holds.
        let modules_written = system && resolved.spec.writable_by == Some(core_model::WritableBy::Modules);
        let writers = if modules_written {
            Some(all_module_writers(&module_profiles))
        } else {
            writers.remove(&id)
        };
        let access = CollectionAccess {
            name,
            system,
            read_only: resolved.spec.read_only,
            read_permission: resolved.spec.read_permission.clone(),
            write_permission: resolved.spec.write_permission.clone(),
            create_permission: resolved.spec.sharing.as_ref().map(|s| s.create_permission.clone()),
            writers,
        };
        // A stored owner the definition could not resolve closes this collection alone (spec
        // p2/25 C17); the rest of the tenant keeps working.
        let closed = !system && resolved.spec.owner.is_none() && data.get(&id).is_some_and(|c| c.owner_declared());
        if closed {
            tracing::error!(
                target: "security",
                event = "authz.error",
                tenant = %tenant,
                collection = access.name,
                "invalid owner configuration; collection closed"
            );
        }
        let owner = resolved.spec.owner.as_ref().map(|owner| OwnerRule {
            field: owner.field.clone(),
            scope: owner.scope,
            reads: owner.scope_reads,
            ownerless_readable: owner.null_owner_readable,
            custodians: if system {
                BTreeSet::new()
            } else {
                custodians.remove(&id).unwrap_or_default()
            },
        });
        collections.push(CollectionInput {
            id,
            access,
            owner,
            config: resolved.spec.kind == core_model::Kind::Config,
            closed,
        });
        served.insert(id, resolved);
    }
    let field_rows: Vec<(Uuid, Uuid, String, Value)> = sqlx::query_as(FIELDS)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    let mut fields = BTreeMap::new();
    let mut rows = Vec::with_capacity(field_rows.len());
    for (id, collection, name, metadata) in field_rows {
        rows.push(FieldRow {
            id,
            collection,
            active: metadata.pointer("/active").and_then(Value::as_bool).unwrap_or(true),
            name: name.clone(),
        });
        let descriptor = served
            .get(&collection)
            .and_then(|c| c.fields.iter().find(|f| f.name() == name))
            .map(|field| serde_json::to_value(json!({"spec": field.spec, "type": field.entry})))
            .transpose()
            .map_err(refused)?;
        fields.insert(id, json!({"stored": metadata, "served": descriptor}));
    }
    let module_routes: Vec<Value> = sqlx::query_scalar(SERVED_MODULE_ROUTES)
        .bind(id)
        .fetch_all(tx.conn())
        .await
        .map_err(refused)?;
    tx.rollback().await.map_err(refused)?;
    // Kn-dev spec p4/03 C9: a service profile holds a grant only while it is grantable.
    let grantable = Grantable::of(&catalog, &flagged, &collections);
    let mut withheld = 0;
    for profile in &service_profiles {
        if let Some(input) = profiles.get_mut(profile) {
            withheld += grantable.withhold(input);
        }
    }
    let delegable = Grantable::delegation(&not_delegable);
    for profile in &delegation_profiles {
        if let Some(input) = profiles.get_mut(profile) {
            withheld += delegable.withhold(input);
        }
    }
    // Kn-dev spec p5/16 C6: what `delegatedDirectActions` passes, read from the same catalog, so a
    // permission whose `delegationGrantable` turns false stops passing at the next build.
    let grantable_names = crate::delegated::direct_action_grants(&catalog, &not_delegable);
    for profile in &direct_actions {
        if let Some(input) = profiles.get_mut(profile) {
            input.direct_actions.clone_from(&grantable_names);
        }
    }
    for (profile, names) in &read_only_named {
        if let Some(input) = profiles.get_mut(profile) {
            input.read_only = names.intersection(&readable).cloned().collect();
        }
    }
    service_grants::count(withheld);
    Ok(Loaded {
        served,
        status,
        input: Input {
            tenant,
            generation,
            profiles,
            catalog,
            collections,
            fields,
            field_rows: rows,
            guest_profile,
            module_routes,
        },
        user_collections,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use kn_db::migrate::Migrations;
    use kn_db::testing::TestDatabase;
    use kn_db::{DbOptions, SchemaName, TenantId};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use std::sync::Arc;

    fn registry() -> SystemCollectionRegistry {
        let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(
            &files,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap()
    }

    struct Fixture {
        _tdb: TestDatabase,
        db: Db,
        scope: TenantScope,
        profile: Uuid,
        field: Uuid,
        collection: Uuid,
    }

    impl Fixture {
        async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
            let tdb = TestDatabase::provision(pool, connect).await;
            let migrations = Migrations::new("core", sqlx::migrate!("../kn-core/migrations"));
            kn_db::migrate::run(&tdb.database(), &[migrations], &[], &DbOptions::default())
                .await
                .unwrap();
            let db = tdb.db();
            let tenant = TenantId::generate();
            let schema = format!("t_{}", tenant.as_uuid().simple());
            let scope = TenantScope::new(tenant, SchemaName::parse(&schema).unwrap());
            let profile = Uuid::now_v7();
            let collection = Uuid::now_v7();
            let field = Uuid::now_v7();
            let mut tx = db.begin_platform("test: seed compiler inputs").await.unwrap();
            tx.security_metadata_exclusive(tenant).await.unwrap();
            sqlx::query(
                "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
                VALUES ($1, $2, $3, 'Test tenant', 'PROFESSIONAL', 'ACTIVE', now())",
            )
            .bind(tenant.as_uuid())
            .bind(format!("t-{}", tenant.as_uuid().simple()))
            .bind(schema)
            .execute(tx.conn())
            .await
            .unwrap();
            sqlx::query("INSERT INTO profile (id, tenant_id, name, updated_at) VALUES ($1, $2, 'Member', now())")
                .bind(profile)
                .bind(tenant.as_uuid())
                .execute(tx.conn())
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO collection (id, tenant_id, name, active, system_collection, current_version, updated_at, id_prefix) \
                VALUES ($1, $2, 'items', true, false, 1, now(), 'itm')",
            )
            .bind(collection)
            .bind(tenant.as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO field (id, tenant_id, collection_id, name, type, column_name, active, updated_at) \
                VALUES ($1, $2, $3, 'label', 'STRING', 'label', true, now())",
            )
            .bind(field)
            .bind(tenant.as_uuid())
            .bind(collection)
            .execute(tx.conn())
            .await
            .unwrap();
            sqlx::query("INSERT INTO profile_object_permission (id, tenant_id, profile_id, collection_id, can_read, updated_at) \
                VALUES ($1, $2, $3, $4, true, now())")
                .bind(Uuid::now_v7()).bind(tenant.as_uuid()).bind(profile).bind(collection).execute(tx.conn()).await.unwrap();
            sqlx::query("UPDATE authz_revision SET revision = 1 WHERE tenant_id = $1")
                .bind(tenant.as_uuid())
                .execute(tx.conn())
                .await
                .unwrap();
            tx.commit().await.unwrap();
            Self {
                _tdb: tdb,
                db,
                scope,
                profile,
                field,
                collection,
            }
        }
    }

    #[sqlx::test(migrations = false)]
    async fn compiler_reads_one_revision_and_matching_metadata_during_concurrent_revoke(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let f = Fixture::new(pool, connect).await;
        let registry = Arc::new(registry());
        let (paused, observed) = tokio::sync::oneshot::channel();
        let (resume, released) = tokio::sync::oneshot::channel();
        let (db, scope, build_registry) = (f.db.clone(), f.scope.clone(), registry.clone());
        let loading = tokio::spawn(async move {
            load_after_revision(&db, &scope, &build_registry, || async move {
                paused.send(()).unwrap();
                released.await.unwrap();
            })
            .await
            .unwrap()
        });
        observed.await.unwrap();
        // One committed transaction revokes a grant and changes served field metadata while
        // the compiler is paused after its revision read. No public debug control exists.
        let mut writer =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        writer.security_metadata_exclusive(f.scope.id()).await.unwrap();
        sqlx::query("UPDATE profile_object_permission SET can_read = false WHERE tenant_id = $1 AND profile_id = $2")
            .bind(f.scope.id().as_uuid())
            .bind(f.profile)
            .execute(writer.conn())
            .await
            .unwrap();
        sqlx::query("UPDATE field SET active = false WHERE tenant_id = $1 AND id = $2")
            .bind(f.scope.id().as_uuid())
            .bind(f.field)
            .execute(writer.conn())
            .await
            .unwrap();
        sqlx::query("UPDATE authz_revision SET revision = 2 WHERE tenant_id = $1")
            .bind(f.scope.id().as_uuid())
            .execute(writer.conn())
            .await
            .unwrap();
        writer.commit().await.unwrap();
        resume.send(()).unwrap();
        let old = loading.await.unwrap();
        assert_eq!(old.input.generation.value(), 1);
        assert!(old.input.profiles[&f.profile].objects[&f.collection].read);
        assert_eq!(old.input.fields[&f.field]["stored"]["active"], true);
        assert!(old.user_collections[0].fields[0].active);
        let current = load(&f.db, &f.scope, &registry).await.unwrap();
        assert_eq!(current.input.generation.value(), 2);
        assert!(!current.input.profiles[&f.profile].objects[&f.collection].read);
        assert_eq!(current.input.fields[&f.field]["stored"]["active"], false);
        assert!(!current.user_collections[0].fields[0].active);
        assert_ne!(
            crate::compiler::Compiled::compile(&old.input)
                .unwrap()
                .metadata()
                .input_hash,
            crate::compiler::Compiled::compile(&current.input)
                .unwrap()
                .metadata()
                .input_hash
        );
    }

    #[sqlx::test(migrations = false)]
    async fn loader_uses_only_bound_tenant_inputs(pool: PgPoolOptions, connect: PgConnectOptions) {
        let f = Fixture::new(pool, connect).await;
        let other = TenantId::generate();
        let mut tx = f.db.begin_platform("test: foreign tenant inputs").await.unwrap();
        tx.security_metadata_exclusive(other).await.unwrap();
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
            VALUES ($1, $2, $3, 'Other tenant', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(other.as_uuid())
        .bind(format!("t-{}", other.as_uuid().simple()))
        .bind(format!("t_{}", other.as_uuid().simple()))
        .execute(tx.conn())
        .await
        .unwrap();
        let foreign_profile = Uuid::now_v7();
        sqlx::query("INSERT INTO profile (id, tenant_id, name, updated_at) VALUES ($1, $2, 'Member', now())")
            .bind(foreign_profile)
            .bind(other.as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO collection (id, tenant_id, name, active, system_collection, current_version, updated_at, id_prefix) \
            VALUES ($1, $2, 'items', true, false, 1, now(), 'itm')",
        )
        .bind(Uuid::now_v7())
        .bind(other.as_uuid())
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let loaded = load(&f.db, &f.scope, &registry()).await.unwrap();
        assert_eq!(loaded.input.tenant, f.scope.id());
        assert_eq!(
            loaded.input.profiles.keys().copied().collect::<Vec<_>>(),
            vec![f.profile]
        );
        assert_eq!(
            loaded.input.collections.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![f.collection]
        );
        assert_eq!(loaded.input.fields.keys().copied().collect::<Vec<_>>(), vec![f.field]);
    }
    #[sqlx::test(migrations = false)]
    async fn lightweight_head_refuses_missing_rows_and_reads_current_status(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let f = Fixture::new(pool, connect).await;
        let (generation, status) = head(&f.db, &f.scope).await.unwrap();
        assert_eq!(generation, Generation::new(1).unwrap());
        assert!(status.is_routable());
        let mut tx = f.db.begin_platform("test: suspend authoritative tenant").await.unwrap();
        tx.security_metadata_exclusive(f.scope.id()).await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(0x6b6e_5f61_646d_696e_i64)
            .execute(tx.conn())
            .await
            .unwrap();
        sqlx::query("UPDATE tenant SET status = 'SUSPENDED' WHERE id = $1")
            .bind(f.scope.id().as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(!head(&f.db, &f.scope).await.unwrap().1.is_routable());
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        sqlx::query("DELETE FROM authz_revision WHERE tenant_id = $1")
            .bind(f.scope.id().as_uuid())
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(
            head(&f.db, &f.scope).await.is_err(),
            "missing head is never an implicit unchanged revision"
        );
    }
}
