//! Lifecycle-owned complete authorization bundles. Public request paths only read a usable
//! bundle; loading and compilation are explicit startup/config operations.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_identity_data::me::Principal;
use core_model::{AuthorizationVersion, SystemCollectionRegistry};
use core_query::{CollectionSnapshotSource, MetadataSnapshot};
use kn_db::{Db, TenantId, TenantScope};
use uuid::Uuid;

use crate::access::Action;
use crate::compiler::{Compiled, Input, Refused};
use crate::snapshot::{Generation, MetadataVersion, Snapshots};
use crate::tenant_edge::PolicyDocument;

#[derive(Debug)]
struct Bundle {
    compiled: Compiled,
    input: Input,
    metadata: Arc<MetadataSnapshot>,
    edge: PolicyDocument,
    served: BTreeMap<Uuid, core_model::Collection>,
}

/// The same gate owns policies, grants, and the exact served metadata. No request can fill
/// this cache or keep a compiled authorizer after the follower invalidates it.
#[derive(Debug)]
pub struct TenantAuthorization {
    db: Db,
    registry: SystemCollectionRegistry,
    snapshots: Snapshots<Bundle>,
}

fn refused(error: impl std::fmt::Display) -> Refused {
    Refused(error.to_string().chars().take(1024).collect())
}

impl TenantAuthorization {
    /// Explicit service wiring; construction begins closed until follower resynchronization.
    pub fn new(db: Db, registry: SystemCollectionRegistry) -> Self {
        Self {
            db,
            registry,
            snapshots: Snapshots::default(),
        }
    }

    /// Observed disconnect, gap, or failed resynchronization closes admission synchronously.
    pub fn follower_lost(&self) {
        self.snapshots.follower_lost();
    }

    /// Enables new lifecycle builds without restoring old bundles.
    pub fn follower_resynchronized(&self) {
        self.snapshots.follower_resynchronized();
    }

    /// Called before any asynchronous handler work, including ordinary metadata events
    /// whose durable revision notification has not yet arrived (minimum zero).
    pub fn invalidate(&self, tenant: TenantId, minimum: Generation) {
        self.snapshots.invalidate(tenant, minimum);
    }

    /// Loads and validates one complete bundle. An invalidation during either await or pure
    /// compilation makes the captured ticket obsolete and prevents publication.
    pub async fn rebuild(&self, scope: &TenantScope) -> Result<bool, Refused> {
        self.invalidate(scope.id(), Generation::default());
        let ticket = self
            .snapshots
            .begin_build(scope.id())
            .ok_or_else(|| refused("authorization follower unavailable"))?;
        let loaded = crate::loader::load(&self.db, scope, &self.registry).await?;
        if !loaded.status.is_routable() {
            return Ok(false);
        }
        let compiled = Compiled::compile(&loaded.input)?;
        let version = compiled.metadata();
        let metadata = Arc::new(MetadataSnapshot {
            version: AuthorizationVersion {
                follower_epoch: ticket.follower_epoch(),
                generation: version.generation.value(),
                input_hash: version.input_hash.0,
            },
            collections: loaded
                .user_collections
                .into_iter()
                .map(|collection| (collection.name.clone(), Arc::new(collection)))
                .collect(),
        });
        let mut served = loaded.served;
        for collection in served.values_mut().filter(|c| c.origin == core_model::Origin::User) {
            collection.to_many = metadata.to_many(collection.name());
        }
        let edge = PolicyDocument::compile(&loaded.input, version)?;
        Ok(self.snapshots.publish_complete(
            ticket,
            version,
            Bundle {
                compiled,
                input: loaded.input,
                metadata,
                edge,
                served,
            },
        ))
    }

    /// A decision is covered by the invalidation read lock and checks the immutable stamp
    /// carried by the resolved collection, including the local follower epoch.
    pub fn allowed(
        &self,
        principal: &Principal,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
        action: Action,
    ) -> bool {
        let Some(generation) = i64::try_from(stamp.generation).ok().and_then(Generation::new) else {
            return false;
        };
        let metadata = MetadataVersion {
            generation,
            input_hash: crate::snapshot::InputHash(stamp.input_hash),
        };
        self.snapshots
            .with_current(principal.tenant_id, metadata, |bundle| {
                bundle.metadata.version == stamp
                    && bundle.served.iter().any(|(id, expected)| {
                        same_metadata(expected, collection)
                            && if matches!(action, Action::Read) {
                                bundle.compiled.read_allowed(principal, *id).unwrap_or(false)
                            } else {
                                bundle.compiled.allowed(principal, *id, action).unwrap_or(false)
                            }
                    })
            })
            .unwrap_or(false)
    }

    /// Extracts a report while the same complete bundle is usable; cached principal permission
    /// bags are never the report's grant source.
    pub fn with_input<R>(&self, tenant: TenantId, read: impl FnOnce(&Input) -> R) -> Option<R> {
        self.snapshots.with_usable(tenant, |bundle, _| read(&bundle.input))
    }

    /// The internal lifecycle RPC checks the authoritative revision head, rather than using
    /// an old complete cache after another replica has observed a committed revocation.
    /// This performs no compilation or request-side cache fill.
    pub async fn edge_document(
        &self,
        scope: &TenantScope,
        minimum: Generation,
    ) -> Result<Option<PolicyDocument>, Refused> {
        let mut tx = self.db.begin_tenant_read(scope).await.map_err(refused)?;
        let (head, status): (i64, String) = sqlx::query_as("SELECT a.revision, t.status FROM authz_revision a JOIN tenant t ON t.id = a.tenant_id WHERE a.tenant_id = $1")
            .bind(scope.id().as_uuid())
            .fetch_one(tx.conn())
            .await
            .map_err(refused)?;
        let status: kn_service::TenantStatus = status.parse().map_err(refused)?;
        let head = Generation::new(head).ok_or_else(|| refused("invalid durable authorization revision"))?;
        tx.rollback().await.map_err(refused)?;
        if !status.is_routable() {
            return Ok(None);
        }
        Ok(self
            .snapshots
            .with_usable(scope.id(), |bundle, metadata| {
                (metadata.generation >= minimum.max(head)).then(|| bundle.edge.clone())
            })
            .flatten())
    }
}

impl CollectionSnapshotSource for TenantAuthorization {
    fn snapshot(&self, tenant: TenantId) -> Option<Arc<MetadataSnapshot>> {
        self.snapshots.with_usable(tenant, |bundle, _| bundle.metadata.clone())
    }
}

fn same_metadata(expected: &core_model::Collection, actual: &core_model::Collection) -> bool {
    if expected.origin != actual.origin
        || expected.to_many != actual.to_many
        || expected.fields.len() != actual.fields.len()
        || expected.unique_keys != actual.unique_keys
    {
        return false;
    }
    let same = |left, right| match (serde_json::to_value(left), serde_json::to_value(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    };
    if !same(&expected.spec, &actual.spec) {
        return false;
    }
    expected.fields.iter().zip(&actual.fields).all(|(left, right)| {
        match (
            serde_json::to_value((&left.spec, &left.entry)),
            serde_json::to_value((&right.spec, &right.entry)),
        ) {
            (Ok(left), Ok(right)) => left == right,
            _ => false,
        }
    })
}
