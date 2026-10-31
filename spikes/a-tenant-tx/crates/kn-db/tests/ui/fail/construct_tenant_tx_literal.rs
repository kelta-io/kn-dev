// No public constructor yields a TenantTx without binding: the fields are private, so a struct
// literal cannot wrap an unbound sqlx transaction.
use kn_db::{TenantId, TenantTx};

fn forge(tx: sqlx::Transaction<'static, sqlx::Postgres>, tenant: TenantId) -> TenantTx {
    TenantTx { tx, tenant }
}

fn main() {}
