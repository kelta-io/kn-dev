//! kn-notify's `credential-types` entry `smtp-login` (kn-dev spec p3/05 C1, C23), vendored from
//! kn-protocol. Core installs the catalog row; this crate checks opened credentials against the
//! same bounds before using them.
use crate::smtp::Login;

/// The package's catalog records (kn-protocol `modules/kn-notify/`, [`crate::package`]).
pub fn credential_types_json() -> &'static str {
    crate::package::file("records/credential-types.json")
}
/// The relay login's type key.
pub const SMTP_LOGIN: &str = "smtp-login";
/// The APNs key's type key (kn-dev spec p8/02 R52).
pub const APNS: &str = "apns";
/// The Android push credential type (kn-dev spec p10/13 R40).
pub const FCM_SERVICE_ACCOUNT: &str = "fcm-service-account";
/// `propertiesSchema.host.maxLength`.
pub const HOST_MAX: usize = 253;
/// `propertiesSchema.username.maxLength`.
pub const USERNAME_MAX: usize = 320;
/// `secretSchema.password.maxLength`.
pub const PASSWORD_MAX: usize = 1024;

/// An RFC 1123 hostname (`format: hostname`): dot-separated labels of letters, digits and inner
/// hyphens, each 1–63 bytes, at most [`HOST_MAX`] in all.
pub fn hostname(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= HOST_MAX
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Whether an opened `smtp-login` credential is within the type's schemas. A username or
/// password with a line break is refused, so neither can inject an SMTP command.
pub fn valid(login: &Login) -> bool {
    let password = login.password.expose();
    hostname(&login.host)
        && (1..=USERNAME_MAX).contains(&login.username.chars().count())
        && (1..=PASSWORD_MAX).contains(&password.chars().count())
        && !login.username.contains(['\r', '\n'])
        && !password.contains(['\r', '\n'])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kn_config::Secret;
    use serde_json::Value;

    fn entry() -> Value {
        let file: Value = serde_json::from_str(credential_types_json()).unwrap();
        assert_eq!(file["collection"], "credential-types");
        let records = file["records"].as_array().unwrap();
        // `smtp-login` and, kn-dev spec p8/02 R52, `apns`.
        assert_eq!(records.len(), 4);
        records
            .iter()
            .find(|record| record["key"] == "smtp-login")
            .unwrap()
            .clone()
    }

    #[test]
    fn smtp_login_username_is_a_property() {
        let entry = entry();
        assert_eq!(entry["key"], SMTP_LOGIN);
        assert_eq!(entry["owner"], "module:kn-notify");
        // kn-dev spec p5/12 C2: a tenant stores its own relay login.
        assert_eq!(entry["scopes"], serde_json::json!(["tenant", "platform"]));
        assert_eq!(entry["testable"], true);
        let properties = &entry["propertiesSchema"]["properties"];
        let secret = &entry["secretSchema"]["properties"];
        assert_eq!(
            entry["propertiesSchema"]["required"],
            serde_json::json!(["host", "username"])
        );
        assert_eq!(
            entry["secretSchema"]["required"],
            serde_json::json!(["password"])
        );
        assert!(secret.get("username").is_none(), "username is not a secret");
        assert!(
            properties.get("password").is_none(),
            "password is not a property"
        );
        assert_eq!(properties["host"]["x-kn-secret-binding"], true);
        assert!(properties["username"].get("x-kn-secret-binding").is_none());
        assert_eq!(properties["host"]["maxLength"], HOST_MAX);
        assert_eq!(properties["username"]["maxLength"], USERNAME_MAX);
        assert_eq!(secret["password"]["maxLength"], PASSWORD_MAX);
        assert_eq!(secret["password"]["writeOnly"], true);
    }

    #[test]
    fn an_opened_login_outside_the_schema_is_refused() {
        let login = |host: &str, username: &str, password: &str| Login {
            host: host.to_owned(),
            username: username.to_owned(),
            password: Secret::new(password.to_owned()),
        };
        assert!(valid(&login("smtp.example.com", "kelta", "pw")));
        assert!(valid(&login("localhost", "kelta@example.com", "pw")));
        for bad in [
            login("", "kelta", "pw"),
            login("smtp..example.com", "kelta", "pw"),
            login("-smtp.example.com", "kelta", "pw"),
            login("smtp.example.com:25", "kelta", "pw"),
            login("smtp.example.com", "", "pw"),
            login("smtp.example.com", "kelta", ""),
            login("smtp.example.com", "kel\r\nta", "pw"),
            login("smtp.example.com", "kelta", "p\nw"),
            login("smtp.example.com", "kelta", &"x".repeat(PASSWORD_MAX + 1)),
        ] {
            assert!(!valid(&bad));
        }
    }
}
