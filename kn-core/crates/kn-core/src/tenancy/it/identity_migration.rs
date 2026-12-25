//! The isolated source fixture and actual KN provisioner/identity schema prove the P7 identity
//! mapping, transaction rollback, stable replay, and scoped readback. The tenant never activates.

use super::*;
use core_tenancy::migration::{
    MigrationError, SyntheticImporter,
    identity::{Stage, installed_identity_schema_digest},
};
use kn_db::NodeBinding;
use kn_migrate_from_kelta::synthetic_target::{Approval, load_identity_plan, load_plan};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const SOURCE_TAG: &str = "migration-source/v227-8c7ea76";
const RAW_PAT: &str = "klt_test012345678901234567890123456789012345";
const PASSWORD: &str = "synthetic-migration-password";

#[sqlx::test(migrations = false)]
#[ignore = "requires acceptance/migration isolated identity artifact rehearsal"]
async fn phase7_identity_artifact_to_target(pool: PgPoolOptions, connect: PgConnectOptions) {
    let artifact = PathBuf::from(std::env::var("KN_MIGRATION_SYNTHETIC_ARTIFACT").unwrap());
    let key = PathBuf::from(std::env::var("KN_MIGRATION_SYNTHETIC_KEY").unwrap());
    let commitment = std::env::var("KN_MIGRATION_SYNTHETIC_COMMITMENT").unwrap();
    let manifest_digest: [u8; 32] = (0..32)
        .map(|n| u8::from_str_radix(&commitment[n * 2..n * 2 + 2], 16).unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let expected: Value =
        serde_json::from_str(&std::env::var("KN_MIGRATION_SYNTHETIC_IDENTITY_EXPECTED").unwrap()).unwrap();

    let f = Fixture::new(pool, connect).await;
    let migration = sqlx::migrate!("../../../kn-identity/crates/kn-identity/migrations");
    let mut schema = Sha256::new();
    for m in migration.iter().filter(|m| !m.migration_type.is_down_migration()) {
        schema.update(m.version.to_be_bytes());
        schema.update((m.checksum.len() as u64).to_be_bytes());
        schema.update(&m.checksum);
    }
    let identity_schema_digest: [u8; 32] = schema.finalize().into();
    kn_db::migrate::run(
        &f.tdb.database(),
        &[kn_db::migrate::Migrations::new("identity", migration)],
        &[],
        &kn_db::DbOptions::default(),
    )
    .await
    .unwrap();
    let mut schema_tx = f.db.begin_platform("identity-stage-test-schema-proof").await.unwrap();
    assert_eq!(
        installed_identity_schema_digest(&mut schema_tx).await.unwrap(),
        identity_schema_digest
    );
    schema_tx.rollback().await.unwrap();

    let fixture = phase7_test_plan(&f, "unused-identity-fixture").await;
    let base = load_plan(
        &artifact,
        &key,
        SOURCE_TAG,
        "migration-alpha",
        Approval {
            manifest_digest,
            target_schema_digest: fixture.target_schema_digest,
            target: fixture.target,
        },
    )
    .unwrap();
    let identity = || load_identity_plan(&artifact, &key, SOURCE_TAG, &base, identity_schema_digest).unwrap();
    let plan = identity();
    let importer = || {
        SyntheticImporter::new(
            f.db.clone(),
            f.pipeline.clone(),
            f.provisioner.clone(),
            f.emitter.clone(),
        )
    };
    assert_eq!(base.collections.len(), 3);
    let original = base.collections.iter().find(|c| c.name == "fixture_records").unwrap();
    assert_eq!((original.fields.len(), original.records.len()), (9, 3));
    assert_eq!(base.collections.iter().map(|c| c.records.len()).sum::<usize>(), 5);
    assert_eq!(plan.users.len(), 2);
    assert_eq!(plan.profiles.len(), 1);
    assert_eq!(plan.grants.iter().filter(|g| g.held).count(), 1);
    assert_eq!(plan.passwords.len(), 1);
    assert_eq!(plan.histories.len(), 1);
    assert_eq!(plan.pats.len(), 3);
    assert_eq!(plan.skipped_pats.len(), 1);
    let user = plan
        .users
        .iter()
        .find(|u| u.email == "migration-alpha@example.invalid")
        .unwrap();
    assert_eq!(user.identity.target.to_string(), expected["userId"]);
    assert_eq!(user.profile.unwrap().to_string(), expected["profileId"]);
    assert_eq!(user.manager.unwrap().to_string(), expected["managerId"]);
    assert_eq!(plan.passwords[0].identity.target.to_string(), expected["passwordId"]);
    assert_eq!(plan.histories[0].identity.target.to_string(), expected["historyId"]);
    let live = plan.pats.iter().find(|p| p.name == "fixture-live").unwrap();
    assert_eq!(live.identity.target.to_string(), expected["patId"]);

    assert_eq!(
        importer().provision(&base).await.unwrap(),
        core_tenancy::migration::ImportStage::Provisioned
    );
    assert!(importer().verify_identity(&base, &plan).await.is_err());

    // Target-global digest uniqueness must make a mid-stage failure roll back the users,
    // grants, credential writes, and stage receipt. Use a separate, disposable tenant.
    let (other, other_user) = f.provision(new_tenant("migration-other-target")).await.unwrap();
    let digest = core_identity_data::pats::hash(RAW_PAT);
    assert!(core_identity_data::pats::is_token_shape(RAW_PAT));
    let collision = Uuid::now_v7();
    let mut admin = f.tdb.admin().await;
    sqlx::query("INSERT INTO personal_access_token (id,tenant_id,user_id,name,token_prefix,token_hash,expires_at) VALUES ($1,$2,$3,'collision','klt_test',$4,now()+interval '1 day')")
        .bind(collision).bind(other.as_uuid()).bind(other_user).bind(digest.expose().as_slice()).execute(&mut admin).await.unwrap();
    assert!(importer().map_identity(&base, &plan).await.is_err());
    let remaining: (i64,i64,i64,Option<String>) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM platform_user WHERE tenant_id=$1 AND user_type<>'SERVICE'),(SELECT count(*) FROM identity.password_credential WHERE tenant_id=$1),(SELECT count(*) FROM profile_system_permission WHERE tenant_id=$1 AND profile_id=$2),(SELECT identity_stage FROM legacy_migration_run WHERE tenant_id=$1)"
    ).bind(plan.tenant).bind(user.profile.unwrap()).fetch_one(&mut admin).await.unwrap();
    assert_eq!(remaining, (0, 0, 0, None));
    sqlx::query("DELETE FROM personal_access_token WHERE id=$1")
        .bind(collision)
        .execute(&mut admin)
        .await
        .unwrap();

    assert_eq!(importer().map_identity(&base, &plan).await.unwrap(), Stage::Mapped);
    // Keep both record and identity stages independently reconcilable.
    assert_eq!(
        importer().map(&base).await.unwrap(),
        core_tenancy::migration::ImportStage::Mapped
    );
    let restarted = identity();
    assert_eq!(importer().map_identity(&base, &restarted).await.unwrap(), Stage::Mapped);
    assert_eq!(
        importer().verify(&base).await.unwrap(),
        core_tenancy::migration::ImportStage::Verified
    );
    assert_eq!(
        importer().verify_identity(&base, &restarted).await.unwrap(),
        Stage::Verified
    );
    assert_eq!(
        importer().map_identity(&base, &restarted).await.unwrap(),
        Stage::Verified
    );
    assert!(matches!(importer().activate(), Err(MigrationError::ActivationBlocked)));

    // Prove the existing normalized sign-in read and PAT hash lookup on imported target rows.
    // Actual edge/OIDC requests remain refused while the tenant is PROVISIONING.
    let tenant = TenantId::from_uuid(plan.tenant).unwrap();
    let scope = TenantRegistry::new(f.db.clone()).scope(tenant).await.unwrap().unwrap();
    let mut tx =
        f.db.begin_tenant(&scope, NodeBinding::root("phase7-identity-proof"))
            .await
            .unwrap();
    let login = signin::lookup(&mut tx, "  MIGRATION-ALPHA@EXAMPLE.INVALID  ")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(login.user_id, user.identity.target);
    assert_eq!(login.profile_id, user.profile);
    let stored: String =
        sqlx::query_scalar("SELECT password_hash FROM identity.password_credential WHERE tenant_id=$1 AND user_id=$2")
            .bind(plan.tenant)
            .bind(user.identity.target)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    let stored = zeroize::Zeroizing::new(stored);
    assert!(bcrypt::verify(PASSWORD, stored.as_str()).unwrap());
    assert!(!bcrypt::verify("fixture-wrong-password", stored.as_str()).unwrap());
    let looked_up = core_identity_data::pats::lookup(&mut tx, digest.expose())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(looked_up.id, live.identity.target);
    assert_eq!(looked_up.user_id, user.identity.target);
    assert_eq!(looked_up.org_node_id, Some(plan.tenant));
    assert!(looked_up.org_assignment_id.is_some());
    for row in &plan.pats {
        if row.name == "fixture-revoked" {
            assert!(
                core_identity_data::pats::lookup(&mut tx, row.digest.expose())
                    .await
                    .unwrap()
                    .is_none()
            );
        } else if row.name == "fixture-expired" {
            assert!(
                core_identity_data::pats::lookup(&mut tx, row.digest.expose())
                    .await
                    .unwrap()
                    .unwrap()
                    .expires_at
                    < jiff::Timestamp::now()
            );
        }
    }
    tx.rollback().await.unwrap();
    let other_scope = TenantRegistry::new(f.db.clone()).scope(other).await.unwrap().unwrap();
    let mut other_tx =
        f.db.begin_tenant(&other_scope, NodeBinding::root("phase7-identity-other-proof"))
            .await
            .unwrap();
    assert!(
        signin::lookup(&mut other_tx, "migration-alpha@example.invalid")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        core_identity_data::pats::lookup(&mut other_tx, digest.expose())
            .await
            .unwrap()
            .is_none()
    );
    other_tx.rollback().await.unwrap();

    // An independently altered credential is not silently adopted or overwritten on retry.
    let credential = plan.passwords[0].identity.target;
    sqlx::query(
        "UPDATE identity.password_credential SET failed_attempts=failed_attempts+1 WHERE tenant_id=$1 AND id=$2",
    )
    .bind(plan.tenant)
    .bind(credential)
    .execute(&mut admin)
    .await
    .unwrap();
    assert!(matches!(
        importer().map_identity(&base, &restarted).await,
        Err(MigrationError::Readback)
    ));
    assert!(matches!(
        importer().verify_identity(&base, &restarted).await,
        Err(MigrationError::Readback)
    ));
    let (tenant_status, stage): (String, String) = sqlx::query_as(
        "SELECT t.status,r.identity_stage FROM tenant t JOIN legacy_migration_run r ON r.tenant_id=t.id WHERE t.id=$1",
    )
    .bind(plan.tenant)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!((tenant_status.as_str(), stage.as_str()), ("PROVISIONING", "VERIFIED"));
}
