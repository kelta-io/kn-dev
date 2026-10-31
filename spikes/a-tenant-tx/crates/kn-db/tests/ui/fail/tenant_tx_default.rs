// No Default either (and no `new`): begin_tenant is the only way in.
use kn_db::{PlatformTx, TenantTx};

fn defaulted() -> (TenantTx, PlatformTx) {
    (TenantTx::default(), PlatformTx::new())
}

fn main() {}
