//! `notify.web-push-delivery` (kn-dev spec p6/14 R13): the one place a browser's subscription is
//! opened for a send. kn-notify names a device by tenant, member, device id and enrollment
//! revision; core answers its subscription and the VAPID key it enrolled with, current or
//! retiring, and nothing else of the row. Every refusal is the same `404`: the caller learns only
//! that this device can take no message now.
use core_vault::web_push::{self, Enrollment, Subscription};
use kn_db::TenantId;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{VaultState, capability::Refusal, module_platform::NOT_FOUND, web_push as keys, web_push_store};

/// The capability's key.
pub const NOTIFY_WEB_PUSH_DELIVERY: &str = "notify.web-push-delivery";

/// The device, by the identity it was enrolled under.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    tenant_id: Uuid,
    member_id: Uuid,
    device_id: Uuid,
    revision: Uuid,
}

impl Request {
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        serde_json::from_slice(body).ok()
    }
}

const fn refused(reason: &'static str) -> Refusal {
    Refusal {
        code: NOT_FOUND,
        reason,
    }
}

/// Opens the device named by `request`, or refuses. The key is checked as on every read
/// (`checked_key`: the app is an active public web app that registers the key's origin, the key is
/// active and its pair matches), and the envelope opens only under the row's own binding.
pub(crate) async fn read(
    state: &VaultState,
    request: &Request,
) -> Result<Result<Value, Refusal>, kn_service::BoxError> {
    let Some(tenant) = TenantId::from_uuid(request.tenant_id)
        .ok()
        .and_then(|id| state.tenants.get(id))
        .filter(|tenant| tenant.is_routable())
    else {
        return Ok(Err(refused("the tenant is unknown or not active")));
    };
    kn_telemetry::tenant::record(&tracing::Span::current(), tenant.id.as_uuid());
    let view = state.settings.tenant(tenant.id).await?;
    if view.get::<bool>("notify.push.enabled").ok() != Some(true) {
        return Ok(Err(refused("push is disabled for the tenant")));
    }
    let scope = tenant.scope();
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:vault/web-push"))
        .await?;
    let Some(device) =
        web_push_store::enrolled(&mut tx, request.member_id, request.device_id, request.revision).await?
    else {
        return Ok(Err(refused(
            "the device, its revision or its member is no longer valid",
        )));
    };
    let app_id = device.binding.app_id.clone();
    let version = device.binding.key_version.clone();
    let (row, properties, key) = match keys::checked_key(&mut tx, &state.keys, &app_id, Some(&version), false).await? {
        Ok(found) => found,
        Err(refusal) => return Ok(Err(refused(refusal.reason))),
    };
    let opened = match Enrollment::restore(device.binding) {
        Ok(enrollment) => {
            enrollment
                .open(
                    &state.keys,
                    &device.envelope,
                    &properties,
                    state.enrollment.providers.origins(),
                )
                .await
        }
        Err(error) => Err(error),
    };
    let Ok(subscription) = opened else {
        return Ok(Err(refused(
            "the enrollment does not open under its key and push service",
        )));
    };
    let answer = answer(&row, &key, &subscription);
    keys::record_use(state, tx, &row, NOTIFY_WEB_PUSH_DELIVERY).await?;
    Ok(Ok(answer))
}

fn answer(row: &keys::Row, key: &core_vault::SecretValue, subscription: &Subscription) -> Value {
    json!({
        "credential": row.name,
        "credentialType": web_push::TYPE,
        "properties": row.properties,
        "secret": {
            "privateKey": key.expose()["privateKey"],
            "subscription": {
                "endpoint": subscription.endpoint().expose(),
                "p256dh": subscription.p256dh().expose(),
                "auth": subscription.auth().expose(),
            },
        },
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_request_names_exactly_one_revision() {
        let id = |n: u128| Uuid::from_u128(n).to_string();
        let valid = json!({"tenantId": id(1), "memberId": id(2), "deviceId": id(3), "revision": id(4)});
        assert!(Request::parse(valid.to_string().as_bytes()).is_some());
        for name in ["tenantId", "memberId", "deviceId", "revision"] {
            let mut missing = valid.clone();
            missing.as_object_mut().unwrap().remove(name);
            assert!(Request::parse(missing.to_string().as_bytes()).is_none(), "{name}");
        }
        let mut extra = valid;
        extra["endpoint"] = json!("https://push.example.test/one");
        assert!(Request::parse(extra.to_string().as_bytes()).is_none());
    }
}
