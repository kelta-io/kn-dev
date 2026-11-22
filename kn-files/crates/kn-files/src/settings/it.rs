//! Settings against the integration stack (kn-dev spec p6/04 C4, C3; rule 3).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::{
    MAX_UPLOAD_BYTES, PUBLIC_BASE_URL, STORE_BUCKET, STORE_CREDENTIAL, STORE_ENDPOINT,
    STORE_PUBLIC_ENDPOINT,
};
use crate::it::{PDF, Slot, Stack, create_input, layers};
use crate::ops::FilesError;
use crate::store::slot::State;
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

fn code(state: &State) -> Option<&'static str> {
    state.code()
}

/// C4, rule 3: a stored change is read, and the store is rebuilt and rechecked (C3), only after
/// the `ConfigChanged` delivery applies it.
#[sqlx::test(migrations = false)]
async fn a_setting_change_applies_from_config_changed(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let small = [(MAX_UPLOAD_BYTES, Value::from(8))];
    let s = Stack::with_slot(pool, connect, &small, Slot::Real).await;
    s.files
        .store_slot()
        .refresh(&s.files.settings().platform(), true)
        .await;
    assert_eq!(
        code(&s.files.store_slot().state()),
        Some("FILES_STORE_UNCONFIGURED")
    );

    let store = |public: &str| {
        vec![
            (MAX_UPLOAD_BYTES, Value::from(1_048_576)),
            (PUBLIC_BASE_URL, Value::from("https://kn.example.com")),
            (STORE_ENDPOINT, Value::from("http://127.0.0.1:1")),
            (STORE_PUBLIC_ENDPOINT, Value::from(public)),
            (STORE_BUCKET, Value::from("attachments")),
            (STORE_CREDENTIAL, Value::from("files-store")),
        ]
    };
    s.source
        .set_platform(layers(&store("https://files.example.com")));
    // Stored, not applied.
    assert_eq!(
        code(&s.files.store_slot().state()),
        Some("FILES_STORE_UNCONFIGURED")
    );
    assert_eq!(s.files.settings().platform().effective_limit(), 8);
    crate::wiring::on_settings(&kn_nats::testing::reloaded_delivery(), &s.files)
        .await
        .unwrap();
    assert_eq!(s.files.settings().platform().effective_limit(), 1_048_576);
    assert_eq!(
        code(&s.files.store_slot().state()),
        Some("FILES_STORE_SAME_SITE")
    );

    s.source
        .set_platform(layers(&store("https://files.example.net")));
    assert_eq!(
        code(&s.files.store_slot().state()),
        Some("FILES_STORE_SAME_SITE")
    );
    crate::wiring::on_settings(&kn_nats::testing::reloaded_delivery(), &s.files)
        .await
        .unwrap();
    // Another site now: built, and the credential core's stand-in does not hold is unavailable.
    assert_eq!(
        code(&s.files.store_slot().state()),
        Some("FILES_STORE_UNAVAILABLE")
    );
    let refused = s
        .files
        .create(&s.caller(), create_input("cases", "r1", PDF))
        .await;
    assert!(
        matches!(refused, Err(FilesError::StoreUnavailable)),
        "{:?}",
        refused.err()
    );

    // A tenant's settings event never rebuilds the store, which reads platform values only.
    let reads = || s.core.unanswered.load(std::sync::atomic::Ordering::Relaxed);
    let before = reads();
    let tenant = kn_nats::testing::config_delivery(
        kn_settings::SETTING_VALUES,
        Some(s.tenant),
        uuid::Uuid::now_v7(),
        kn_nats::config::ConfigChange::Updated,
    );
    crate::wiring::on_settings(&tenant, &s.files).await.unwrap();
    assert_eq!(reads(), before, "no credential read");
    crate::wiring::on_settings(&kn_nats::testing::reloaded_delivery(), &s.files)
        .await
        .unwrap();
    assert_eq!(
        reads(),
        before + 1,
        "a platform rebuild reads the credential again"
    );
}
