//! The write limits of the inbox (kn-dev spec p8/27 R28, p10/13 R31): through the record
//! pipeline `notifications` takes no create (`403`, every actor) and an update changes only
//! `readAt` and `archivedAt` (`403` naming the attribute); a `readAt` in the future is `400`. A
//! user may delete their own row (the personal reach, spec p8/27 R27, hides every other).
//! kn-notify and retention write by SQL and never come here.

use std::sync::Arc;

use core_model::Collection;
use futures::future::BoxFuture;
use serde_json::Value;

use crate::error::{FieldError, WriteError};
use crate::hooks::{Access, AccessHook, HookContext, HooksBuilder, StoredRead, Trigger};
use crate::store::{Record, Tx};

/// The collection.
pub const NOTIFICATIONS: &str = "notifications";
/// The hook name in the binding snapshot.
pub const NAME: &str = "inbox-writes";
/// The attributes a user may change.
pub const WRITABLE: [&str; 2] = ["readAt", "archivedAt"];
/// The clock skew a `readAt` is allowed ahead of the server, in seconds.
pub const SKEW_SECONDS: i64 = 300;

/// The access rule of `notifications`.
pub struct Rules;

impl Rules {
    /// Binds the rule on `notifications`.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder.access(NOTIFICATIONS, NAME, Arc::new(Self))
    }
}

/// What the write may do, as a refusal or nothing.
///
/// # Errors
/// `403` for a create or a change of another attribute; `400` at `/data/attributes/readAt` for a
/// time after `now` (plus the skew).
pub fn judge(
    access: Access,
    stored: Option<&Record>,
    body: Option<&Record>,
    now: jiff::Timestamp,
) -> Result<(), WriteError> {
    match access {
        Access::Create => Err(WriteError::Forbidden(
            "A notification is written by the platform; a user cannot create one".to_owned(),
        )),
        Access::Delete => Ok(()),
        Access::Update => {
            let Some(body) = body else { return Ok(()) };
            for (name, value) in body {
                if WRITABLE.contains(&name.as_str()) || matches!(name.as_str(), "id" | "type") {
                    continue;
                }
                if stored.and_then(|row| row.get(name)) == Some(value) {
                    continue;
                }
                return Err(WriteError::Forbidden(format!(
                    "The attribute '{name}' of a notification cannot be changed; only readAt and archivedAt can"
                )));
            }
            if let Some(Value::String(at)) = body.get("readAt") {
                let ahead = at
                    .parse::<jiff::Timestamp>()
                    .ok()
                    .is_some_and(|at| at.as_second() > now.as_second() + SKEW_SECONDS);
                if ahead {
                    return Err(WriteError::Validation(vec![FieldError::new(
                        "readAt",
                        "future",
                        "readAt cannot be in the future",
                    )]));
                }
            }
            Ok(())
        }
    }
}

impl AccessHook for Rules {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move { judge(access, stored, body, jiff::Timestamp::now()) })
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // An update compares each other attribute it sends with the stored one.
        collection
            .spec
            .fields
            .iter()
            .map(|field| StoredRead::new(Trigger::AnyUpdate, collection.name(), &field.name))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn row(value: Value) -> Record {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn create_refused_and_only_read_and_archive_change() {
        let now = jiff::Timestamp::now();
        assert!(matches!(
            judge(Access::Create, None, Some(&row(json!({}))), now),
            Err(WriteError::Forbidden(_))
        ));
        let stored = row(json!({"title": "T", "readAt": null}));
        let ok = row(json!({"readAt": "2020-01-01T00:00:00Z", "archivedAt": null}));
        assert!(judge(Access::Update, Some(&stored), Some(&ok), now).is_ok());
        let title = row(json!({"title": "other"}));
        match judge(Access::Update, Some(&stored), Some(&title), now) {
            Err(WriteError::Forbidden(detail)) => assert!(detail.contains("'title'")),
            other => panic!("{other:?}"),
        }
        // The same value sent back is not a change.
        assert!(judge(Access::Update, Some(&stored), Some(&row(json!({"title": "T"}))), now).is_ok());
        let future = row(json!({"readAt": (now + jiff::SignedDuration::from_hours(24)).to_string()}));
        assert!(matches!(
            judge(Access::Update, Some(&stored), Some(&future), now),
            Err(WriteError::Validation(_))
        ));
        assert!(judge(Access::Delete, Some(&stored), None, now).is_ok());
    }
}
