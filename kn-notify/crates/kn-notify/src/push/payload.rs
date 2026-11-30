//! The APNs request body (kn-dev spec p8/02 R53; kn-protocol `push-message.v1` `$defs/apnsPayload`).
//! It is built from the stored message only: the rendered title and body, the template key, the
//! route and its params, and the tenant's app URL. No variable, recipient or record data.
use serde_json::{Value, json};
use uuid::Uuid;

/// What one payload is made of.
pub struct Parts<'a> {
    /// The rendered subject.
    pub title: &'a str,
    /// The rendered text part.
    pub body: &'a str,
    /// The template key: the notification's `thread-id`, so one kind groups together.
    pub template_key: &'a str,
    /// The tenant's app URL (`tenant.appUrl`): the app's workspace URL.
    pub workspace: &'a str,
    /// The push message's id.
    pub notification_id: Uuid,
    /// The `ui-routes` key a tap opens.
    pub route: &'a str,
    /// The route's params.
    pub params: &'a Value,
}

/// The payload document.
pub fn build(parts: &Parts<'_>) -> Value {
    json!({
        "aps": {
            "alert": {"title": parts.title, "body": parts.body},
            "thread-id": parts.template_key,
            "mutable-content": 1,
            "sound": "default",
        },
        "kn": {
            "workspace": parts.workspace,
            "notificationId": parts.notification_id.to_string(),
            "route": parts.route,
            "params": parts.params,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_no_record_data_and_the_route() {
        let id = Uuid::now_v7();
        let params = json!({"id": "0192"});
        let payload = build(&Parts {
            title: "Case opened",
            body: "A case needs you",
            template_key: "case.opened",
            workspace: "https://app.example.test/acme",
            notification_id: id,
            route: "records.detail",
            params: &params,
        });
        assert_eq!(
            payload,
            json!({
                "aps": {
                    "alert": {"title": "Case opened", "body": "A case needs you"},
                    "thread-id": "case.opened",
                    "mutable-content": 1,
                    "sound": "default",
                },
                "kn": {
                    "workspace": "https://app.example.test/acme",
                    "notificationId": id.to_string(),
                    "route": "records.detail",
                    "params": {"id": "0192"},
                },
            })
        );
        // Exactly the contract's members: nothing else can carry data.
        let object = payload.as_object().unwrap_or_else(|| unreachable!());
        assert_eq!(object.len(), 2);
        assert_eq!(payload["kn"].as_object().map(serde_json::Map::len), Some(4));
        assert_eq!(
            payload["aps"].as_object().map(serde_json::Map::len),
            Some(4)
        );
    }
}
