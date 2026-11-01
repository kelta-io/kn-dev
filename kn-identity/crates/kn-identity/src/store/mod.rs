//! kn-identity's state: Postgres tables in schema `identity` ([`sql`]) and the NATS KV buckets of
//! the protocol's ephemeral state ([`kv`]).

pub mod kv;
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

fn identity_schema() -> SchemaName {
    // `identity` is a valid schema name; parse cannot fail on it.
    SchemaName::parse(SCHEMA).unwrap_or_else(|_| unreachable_schema())
}

#[allow(clippy::panic, reason = "the constant is a valid schema name; a test proves it")]
fn unreachable_schema() -> SchemaName {
    panic!("`identity` is not a valid schema name")
}

#[cfg(test)]
mod tests {
    #[test]
    fn identity_is_a_valid_schema_name() {
        assert_eq!(super::identity_schema().as_str(), super::SCHEMA);
    }
}
