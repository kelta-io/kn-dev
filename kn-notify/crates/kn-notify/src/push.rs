//! Push notifications to native Apple apps (kn-dev spec p8/02 R52, R53; kn-protocol
//! `openapi/notify/push.yaml`, `schemas/notify/push-device.v1`, `push-message.v1`).
//!
//! - **Devices** ([`api`]): `/{slug}/api/notify/push-devices`, a signed-in user's own devices.
//!   A registration names the platform (`apple`), the APNs token, the environment, the app id
//!   (`<TEAMID>.<bundle id>`, one of the platform setting `native.apple.app-ids`) and the locale.
//!   The token is unique per app in a tenant: registering it again moves it to the caller.
//! - **Sends** ([`api`], [`store`]): `POST /{slug}/api/notify/push-messages` (`SEND_PUSH`) renders a
//!   stored template (title: the subject, body: the text part) and queues the message and its
//!   ID-only work in one transaction through the outbox (rule 8). With the tenant setting
//!   `notify.push.enabled` off it is `409 PUSH_DISABLED` and nothing is stored.
//! - **Delivery** ([`worker`]): the durable consumer `kn-notify-push` claims a message under a
//!   lease, reads the app's key from core's vault (`notify.apns`), and sends one APNs request per
//!   device of the recipient ([`apns`]); a device APNs calls gone is deleted.
//! - **The payload** ([`payload`]) carries the title, the body, the template key as `thread-id`
//!   and `kn: {workspace, notificationId, route, params}`: never a variable or record data.
pub mod api;
pub mod apns;
pub mod fcm;
pub mod payload;
pub mod store;
pub mod web_push;
pub mod worker;

/// The setting that turns push on for a tenant (default true).
pub const ENABLED: &str = "notify.push.enabled";
/// The platform's Apple apps (a kn-edge setting definition, read through the `native.` prefix).
pub const APPLE_APP_IDS: &str = "native.apple.app-ids";
/// The workspace's own app ids a device may register for (kn-dev spec p10/15 R30 b): a key of its
/// own, because the platform lists are also the platform client's redirect schemes.
pub const OWN_APP_IDS: &str = "notify.push.app-ids";
/// The permission a send needs.
pub const SEND_PUSH: &str = "SEND_PUSH";
/// The most devices one user may register in a tenant.
pub const MAX_DEVICES_PER_USER: i64 = 20;

/// `true` when `value` is an app id (`^[A-Z0-9]{10}\.[A-Za-z0-9.-]+$`, at most 255 bytes).
pub fn is_app_id(value: &str) -> bool {
    let Some((team, bundle)) = value.split_once('.') else {
        return false;
    };
    value.len() <= 255
        && team.len() == 10
        && team
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && !bundle.is_empty()
        && bundle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// The platform's Android apps (a kn-edge setting definition, read through the `native.` prefix).
pub const ANDROID_APP_IDS: &str = "native.android.app-ids";

/// `true` when `value` is an Android application id (`^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$`, at
/// most 255 bytes, spec p10/13 R39).
pub fn is_android_app_id(value: &str) -> bool {
    let mut segments = 0;
    value.len() <= 255
        && value.split('.').all(|segment| {
            segments += 1;
            let mut bytes = segment.bytes();
            bytes.next().is_some_and(|b| b.is_ascii_lowercase())
                && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        && segments >= 2
}

/// `true` when `value` is an FCM registration token (`^[A-Za-z0-9_:-]{20,4096}$`, R39).
pub fn is_fcm_token(value: &str) -> bool {
    (20..=4096).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-'))
}

/// `true` when `value` is an APNs device token as the app sends it (lower-case hex, 64–200).
pub fn is_device_token(value: &str) -> bool {
    (64..=200).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `true` when `value` is a `ui-routes` key.
pub fn is_route(value: &str) -> bool {
    if value.is_empty() || value.len() > 200 {
        return false;
    }
    value.split('.').enumerate().all(|(index, part)| {
        let mut bytes = part.bytes();
        let first_ok = match bytes.next() {
            Some(b) if index == 0 => b.is_ascii_lowercase(),
            Some(b) => b.is_ascii_lowercase() || b.is_ascii_digit(),
            None => false,
        };
        first_ok && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

/// `true` when `value` is a route's params: at most 20 string members of at most 200
/// characters, each name `^[A-Za-z][A-Za-z0-9_]{0,63}$`.
pub fn is_params(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.len() <= 20
        && object.iter().all(|(name, value)| {
            let mut bytes = name.bytes();
            name.len() <= 64
                && bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
                && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && value
                    .as_str()
                    .is_some_and(|text| text.chars().count() <= 200)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_shapes_follow_the_contract() {
        assert!(is_app_id("ABCDE12345.io.example.app"));
        for bad in [
            "abcde12345.io.example",
            "ABCDE1234.io.x",
            "ABCDE12345.",
            "ABCDE12345",
        ] {
            assert!(!is_app_id(bad), "{bad}");
        }
        // R39: the Android grammar.
        assert!(is_android_app_id("io.example.app_1"));
        for bad in ["app", "Io.example", "io..x", "io.1x", "io.example."] {
            assert!(!is_android_app_id(bad), "{bad}");
        }
        assert!(is_fcm_token(&format!(
            "{}:{}",
            "a".repeat(11),
            "B-_".repeat(10)
        )));
        assert!(!is_fcm_token("short"));
        assert!(!is_fcm_token(&"a b".repeat(10)));
        assert!(is_device_token(&"a0".repeat(32)));
        assert!(!is_device_token(&"A0".repeat(32)));
        assert!(!is_device_token("abc"));
        assert!(is_route("records.detail"));
        assert!(is_route("kn-notify.email-relay"));
        for bad in ["", "Records", ".x", "a..b", "a.B"] {
            assert!(!is_route(bad), "{bad}");
        }
        assert!(is_params(&json!({"id": "x", "tab_2": "y"})));
        assert!(!is_params(&json!({"id": 1})));
        assert!(!is_params(&json!({"1d": "x"})));
        assert!(!is_params(&json!([])));
    }
}
