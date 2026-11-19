//! kn-identity's state: Postgres tables in schema `identity` ([`sql`]) and the NATS KV buckets of
//! the protocol's ephemeral state ([`kv`]).

pub mod kv;
pub mod revoke;
pub mod sql;

use kn_db::{SchemaName, TenantId, TenantScope};

/// The schema of kn-identity's tables.
pub const SCHEMA: &str = "identity";

/// The scope of kn-identity's tenant transactions for `tenant`. Its data schema is `identity`,
/// where kn-identity's tenant tables live: kn-identity reads and writes no table of a tenant's
/// data schema, so it does not need core's (design call, spec p1/09a as built).
pub fn scope(tenant: TenantId) -> TenantScope {
    TenantScope::new(tenant, identity_schema())
}

/// The schema of kn-identity's own outbox (spec p1/09b → kn-identity's outbox).
pub fn outbox_schema() -> kn_outbox::QueueSchema {
    kn_outbox::QueueSchema::named(&identity_schema())
}

/// kn-identity's outbox, its partitions not loaded yet.
pub fn outbox() -> kn_outbox::Outbox {
    kn_outbox::Outbox::in_schema(outbox_schema())
}

/// The schema of kn-identity's audit queue (spec p2/11 → Durable transfer): never `identity`, so
/// a full `KN_AUDIT` stalls audit alone.
pub const AUDIT_QUEUE_SCHEMA: &str = "identity_audit_queue";

/// The queue tables of kn-identity's audit queue.
pub fn audit_queue_schema() -> kn_outbox::QueueSchema {
    kn_outbox::QueueSchema::named(&SchemaName::parse(AUDIT_QUEUE_SCHEMA).unwrap_or_else(|_| unreachable_schema()))
}

/// kn-identity's audit queue over `capacity`, its partitions not loaded yet.
pub fn audit_queue(capacity: std::sync::Arc<kn_audit::CapacityView>) -> kn_audit::AuditQueue {
    kn_audit::AuditQueue::new(
        kn_outbox::Outbox::in_schema(audit_queue_schema()),
        kn_audit::PendingStore::named(&identity_schema()),
        crate::audit::PRODUCER,
        capacity,
    )
}

fn identity_schema() -> SchemaName {
    // `identity` is a valid schema name; parse cannot fail on it.
    SchemaName::parse(SCHEMA).unwrap_or_else(|_| unreachable_schema())
}

#[allow(clippy::panic, reason = "the constants are valid schema names; a test proves it")]
fn unreachable_schema() -> SchemaName {
    panic!("a schema constant is not a valid schema name")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    /// Fails to compile when `$t` implements `serde::Serialize` (the ambiguity technique of
    /// `static_assertions::assert_not_impl_any!`): with an impl, `some_item` has two candidates
    /// and the type parameter cannot be inferred.
    macro_rules! assert_not_serialize {
        ($t:ty) => {
            const _: fn() = || {
                trait AmbiguousIfSerialize<A> {
                    fn some_item() {}
                }
                impl<T: ?Sized> AmbiguousIfSerialize<()> for T {}
                #[allow(dead_code)]
                struct Invalid;
                impl<T: ?Sized + serde::Serialize> AmbiguousIfSerialize<Invalid> for T {}
                let _ = <$t as AmbiguousIfSerialize<_>>::some_item;
            };
        };
    }

    #[test]
    fn identity_is_a_valid_schema_name() {
        assert_eq!(super::identity_schema().as_str(), super::SCHEMA);
        assert_eq!(super::audit_queue_schema().name(), super::AUDIT_QUEUE_SCHEMA);
    }

    /// Spec p1/09b Secrets (finding 6): the passwords of both change routes and the ticket are
    /// `Secret<String>`, which has no `Serialize`, and so are the parsed bodies that hold them.
    /// The stored ticket value holds only the ticket's hash, as its key.
    #[test]
    fn passwords_and_ticket_have_no_serialize() {
        assert_not_serialize!(kn_config::Secret<String>);
        assert_not_serialize!(crate::password::change::ChangeBody);
        assert_not_serialize!(crate::password::forced::ForcedForm);
        assert_not_serialize!(crate::store::sql::Credential);

        let form = crate::password::forced::ForcedForm::parse(
            "change_request=t1cket-value&currentPassword=old%20one&newPassword=new%20one\
             &confirmPassword=new%20one&authorize_url=%2Facme%2Foauth2%2Fauthorize%3Fx%3D1",
        );
        assert_eq!(form.ticket.expose(), "t1cket-value");
        assert_eq!(form.current.expose(), "old one");
        assert_eq!(form.authorize_url, "/acme/oauth2/authorize?x=1");
        let debug = format!("{form:?}");
        assert!(!debug.contains("t1cket-value") && !debug.contains("old one"), "{debug}");
        let repeated = crate::password::forced::ForcedForm::parse("change_request=a&change_request=b");
        assert_eq!(repeated.ticket.expose(), "", "a repeated field reads as empty");

        let key = crate::password::forced::ticket_key("t1cket-value");
        assert_eq!(key, format!("t.{}", crate::util::sha256_hex(b"t1cket-value")));

        // Kn-dev spec p5/05 C16: a factor row and a ticket's sealed seed have no `Serialize` and
        // print no bytes; the MFA ticket is keyed by its hash.
        assert_not_serialize!(crate::mfa::store::Factor);
        assert_not_serialize!(crate::mfa::ticket::SealedSeed);
        assert_not_serialize!(crate::mfa::seal::Opened);
        let sealed = crate::mfa::ticket::SealedSeed {
            bytes: kn_config::Secret::new(b"sealed-seed-bytes".to_vec()),
            key_id: "0011aabb".to_owned(),
        };
        let debug = format!("{sealed:?}");
        assert!(
            !debug.contains("sealed-seed-bytes") && !debug.contains("115"),
            "{debug}"
        );
        assert_eq!(
            crate::mfa::ticket::key("t1cket-value"),
            format!("m.{}", crate::util::sha256_hex(b"t1cket-value"))
        );
    }

    /// Spec p1/09b C2: a refresh token's hash is a `Secret<[u8; 32]>` from issue to storage, and
    /// so is every value that carries it; the token itself is a `Secret<String>`. None has
    /// `Serialize`, and none prints its value.
    /// kn-dev spec p5/08 C5: a stored client-secret verifier reads as a `Secret`: no type that
    /// carries it serializes, and a row's `Debug` never shows it.
    #[test]
    fn verifier_reads_as_secret() {
        use crate::store::sql::apps::{NewSecret, SecretRow};
        assert_not_serialize!(SecretRow);
        assert_not_serialize!(NewSecret<'static>);
        assert_not_serialize!(kn_config::Secret<Vec<u8>>);
        let row = SecretRow {
            id: uuid::Uuid::nil(),
            app_id: uuid::Uuid::nil(),
            client_id: "kca_x".to_owned(),
            slot: 1,
            scheme: crate::store::sql::apps::SCHEME_HMAC.to_owned(),
            verifier: kn_config::Secret::new(b"verifier-bytes-here".to_vec()),
            hint: Some("abcd".to_owned()),
            created_at: jiff::Timestamp::UNIX_EPOCH,
            created_by: None,
            expires_at: None,
            last_used_at: None,
        };
        let shown = format!("{row:?}");
        assert!(!shown.contains("verifier-bytes-here"), "{shown}");
        assert!(!shown.contains("118, 101, 114"), "{shown}");
    }

    #[test]
    fn refresh_hash_has_no_serialize() {
        assert_not_serialize!(kn_config::Secret<[u8; 32]>);
        assert_not_serialize!(crate::oidc::refresh::NewToken);
        assert_not_serialize!(crate::store::sql::NewRefresh);
        assert_not_serialize!(crate::store::sql::NextGeneration);

        let token = crate::oidc::refresh::new_token();
        assert_eq!(token.value.expose().len(), 43, "32 bytes, base64url");
        assert_eq!(
            token.hash.expose(),
            &crate::util::sha256(token.value.expose().as_bytes())
        );
        assert_eq!(
            crate::oidc::refresh::hash_of(&token.value).expose(),
            token.hash.expose()
        );
        assert_eq!(format!("{token:?}"), "NewToken(..)");
        let stored = crate::store::sql::NewRefresh {
            hash: kn_config::Secret::new(*token.hash.expose()),
            expires_at: jiff::Timestamp::now(),
            family_expires_at: jiff::Timestamp::now(),
        };
        let debug = format!("{stored:?}");
        let hex = crate::util::sha256_hex(token.value.expose().as_bytes());
        assert!(!debug.contains(token.value.expose().as_str()), "{debug}");
        assert!(!debug.contains(&hex), "{debug}");
        assert!(!debug.contains(&format!("{:?}", token.hash.expose())), "{debug}");
    }

    /// Spec p1/09b C2, finding 10: a redeemed code's hash (`identity.grant.code_hash`) is a
    /// `Secret<[u8; 32]>`, and the grant row that carries it has no `Serialize`.
    #[test]
    fn code_hash_has_no_serialize() {
        assert_not_serialize!(kn_config::Secret<[u8; 32]>);
        assert_not_serialize!(crate::store::sql::NewGrant<'static>);
        assert_not_serialize!(crate::store::revoke::Selector<'static>);

        let hash = kn_config::Secret::new(crate::util::sha256(b"the-code"));
        let selector = crate::store::revoke::Selector::Code(&hash);
        let debug = format!("{selector:?}");
        assert!(!debug.contains(&format!("{:?}", hash.expose())), "{debug}");
    }
}
