//! The `notify.fcm` read capability (kn-dev spec p10/13 R40): kn-notify's FCM service account
//! (project, client email and private key) for one native Android app. p3/05 C13's shape for a platform credential: the request names the
//! app only (`{"appId": "<android application id>"}`), never a credential. In one `PlatformTx`, core:
//!
//! 1. refuses an app id that is not in the platform setting `native.android.app-ids`;
//! 2. finds the active platform credentials of type `fcm-service-account` bound to that app id (the type's
//!    binding property `appId`, compared after normalization), and refuses unless there is
//!    exactly one;
//! 3. opens its secret, only if it has one whose envelope opens.
//!
//! Every refusal is `CREDENTIAL_UNAVAILABLE`. The answer is p3/05 C14's (`credential`,
//! `credentialType`, `properties`, `secret`). A read sets `lastUsedAt` (at most once a minute),
//! counts `kn_vault_reads_total{capability="notify.fcm",outcome}` and is audited
//! `platform-credential.read` through the coalescing window of [`super::capability`].

use core_metadata::store::Tx;
use core_protection::vault::VaultScope;
use core_vault::{CredentialTypes, Slot};
use kn_db::PlatformTx;
use serde_json::{Value, json};
use uuid::Uuid;

use super::VaultState;
use super::capability::{NOTIFY, READ_AUDIT_WINDOW, Refusal, UNAVAILABLE, close, open_event};
use super::store::{self, Read};

/// The capability's key.
pub const NOTIFY_FCM: &str = "notify.fcm";
/// The credential type it opens (kn-notify's package).
pub const FCM: &str = "fcm-service-account";
/// The platform setting that lists the platform's Android apps.
pub const ANDROID_APP_IDS: &str = "native.android.app-ids";
/// The capability read's platform transaction's label.
const READ_TX: &str = "vault: fcm read";

/// The request body: exactly `{"appId": "<android application id>"}`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Request {
    app_id: String,
}

impl Request {
    /// The body, or `None` for any other shape.
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(body).ok()?;
        let request: Self = value
            .is_object()
            .then(|| serde_json::from_value(value).ok())
            .flatten()?;
        (!request.app_id.is_empty() && request.app_id.len() <= 255).then_some(request)
    }
}

const fn refused(reason: &'static str) -> Refusal {
    Refusal {
        code: UNAVAILABLE,
        reason,
    }
}

/// A platform credential of type `fcm-service-account`.
pub(crate) struct Row {
    id: Uuid,
    name: String,
    active: bool,
    properties: Value,
}

async fn fcm_rows(tx: &mut PlatformTx<'_>) -> Result<Vec<Row>, sqlx::Error> {
    let rows: Vec<(Uuid, String, bool, Value)> = sqlx::query_as(
        "SELECT id, name, active, properties FROM platform_credential WHERE credential_type = $1 ORDER BY name",
    )
    .bind(FCM)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, active, properties)| Row {
            id,
            name,
            active,
            properties,
        })
        .collect())
}

/// Steps 1 and 2: the app id is the platform's, and exactly one active `fcm-service-account` credential is bound
/// to it. Answers that row's index and binding.
pub(crate) fn choose(
    types: &CredentialTypes,
    app_ids: &[String],
    app_id: &str,
    rows: &[Row],
) -> Result<(usize, core_vault::BindingDigest), Refusal> {
    if !app_ids.iter().any(|id| id == app_id) {
        return Err(refused("the app id is not in native.android.app-ids"));
    }
    let Some(kind) = types.get(FCM) else {
        return Err(refused("the fcm-service-account type is not in the catalog"));
    };
    let Some(wanted) = kind.binding_digest(&json!({ "appId": app_id })) else {
        return Err(refused("the app id does not normalize"));
    };
    let mut found = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.active && kind.binding_digest(&row.properties).as_ref() == Some(&wanted));
    match (found.next(), found.next()) {
        (Some((index, _)), None) => Ok((index, wanted)),
        (None, _) => Err(refused(
            "no active fcm-service-account credential is bound to the app id",
        )),
        (Some(_), Some(_)) => Err(refused(
            "more than one active fcm-service-account credential is bound to the app id",
        )),
    }
}

/// The read for `request`.
pub(crate) async fn read(
    state: &VaultState,
    request: &Request,
) -> Result<Result<Value, Refusal>, kn_service::BoxError> {
    let platform = state.settings.platform();
    let app_ids = platform.get::<Vec<String>>(ANDROID_APP_IDS).unwrap_or_default();
    let window = platform.u64_or(READ_AUDIT_WINDOW, 3600).clamp(60, 86_400);
    let mut tx = state.db.begin_platform(READ_TX).await?;
    let rows = fcm_rows(&mut tx).await?;
    let (index, binding) = match choose(state.types, &app_ids, &request.app_id, &rows) {
        Ok(chosen) => chosen,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let Some(row) = rows.into_iter().nth(index) else {
        return Ok(Err(refused("the chosen credential is gone")));
    };
    let mut owner = Tx::Platform(&mut tx);
    let Some(envelope) = store::envelope(&mut owner, row.id).await? else {
        return Ok(Err(refused("the credential has no secret")));
    };
    let slot = Slot {
        scope: VaultScope::Platform,
        credential: row.id,
        credential_type: FCM,
        binding,
    };
    let Ok(secret) = core_vault::open(&state.keys, &slot, &envelope).await else {
        return Ok(Err(refused("the credential's envelope does not open")));
    };
    store::mark_used(&mut owner, row.id).await?;
    let (closed, read) = store::read_window(&mut tx, row.id, &row.name, NOTIFY_FCM, NOTIFY, window).await?;
    let mut pending = Vec::new();
    if let Some(closed) = closed {
        pending.push(close(&state.emitter, &mut tx, &closed).await?);
    }
    if let Read::Opened(opened) = read {
        pending.push(open_event(&state.emitter, &mut tx, &opened).await?);
    }
    state.emitter.outbox().commit_platform(tx, pending).await?;
    let answer = json!({
        "credential": row.name,
        "credentialType": FCM,
        "properties": row.properties,
        "secret": secret.expose(),
    });
    drop(secret);
    Ok(Ok(answer))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn types() -> CredentialTypes {
        let mut set = core_modules::seed::modules().unwrap().to_vec();
        set.push(crate::testing::kn_notify());
        super::super::types_of(&set).unwrap()
    }

    fn row(name: &str, active: bool, app_id: &str) -> Row {
        Row {
            id: Uuid::nil(),
            name: name.into(),
            active,
            properties: json!({"appId": app_id, "projectId": "example-project", "clientEmail": "push@example-project.iam.gserviceaccount.com"}),
        }
    }

    const APP: &str = "io.example.app";

    #[test]
    fn reads_only_the_bound_app() {
        let types = types();
        let ids = vec![APP.to_owned()];
        let rows = [
            row("a", false, APP),
            row("b", true, APP),
            row("c", true, "io.other.app"),
        ];
        assert_eq!(choose(&types, &ids, APP, &rows).unwrap().0, 1);
        let reason = |ids: &[String], rows: &[Row]| choose(&types, ids, APP, rows).unwrap_err().reason;
        assert_eq!(reason(&[], &rows), "the app id is not in native.android.app-ids");
        assert_eq!(
            reason(&ids, &[row("a", false, APP)]),
            "no active fcm-service-account credential is bound to the app id"
        );
        assert_eq!(
            reason(&ids, &[row("a", true, APP), row("b", true, APP)]),
            "more than one active fcm-service-account credential is bound to the app id"
        );
    }

    #[test]
    fn the_request_names_the_app_only() {
        assert_eq!(
            Request::parse(json!({"appId": APP}).to_string().as_bytes())
                .unwrap()
                .app_id,
            APP
        );
        for bad in [
            json!({}),
            json!({"appId": ""}),
            json!({"appId": APP, "credential": "other"}),
            json!([APP]),
        ] {
            assert!(Request::parse(bad.to_string().as_bytes()).is_none(), "{bad}");
        }
    }

    #[test]
    fn refuses_binding_mismatch() {
        let types = types();
        let ids = vec![APP.to_owned()];
        let rows = [row("c", true, "io.other.app")];
        assert_eq!(
            choose(&types, &ids, APP, &rows).unwrap_err().reason,
            "no active fcm-service-account credential is bound to the app id"
        );
    }
}
