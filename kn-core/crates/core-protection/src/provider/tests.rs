#![allow(clippy::unwrap_used)]

use std::time::Duration;

use super::*;
use crate::dek::{DekId, Owner};

const D: Duration = Duration::from_secs(1);

fn ring(current: u8, previous: &[u8]) -> Arc<Ring> {
    Arc::new(Ring::new([current; 32], previous.iter().map(|b| [*b; 32]).collect()).unwrap())
}

fn context(tenant: u128, purpose: &str) -> WrapContext {
    WrapContext {
        owner: Owner::Tenant(uuid::Uuid::from_u128(tenant)),
        purpose: purpose.to_owned(),
        dek: DekId(uuid::Uuid::from_u128(99)),
    }
}

/// R1, R4: a wrapped key copied to another owner, purpose or id does not unwrap.
#[test]
fn a_wrapped_key_copied_to_another_owner_or_purpose_does_not_unwrap() {
    let local = LocalProvider::new(ring(1, &[]));
    let ours = context(1, "field");
    let generated = local.generate_now("default", &ours).unwrap();
    assert_eq!(
        *local.unwrap_now("default", &generated.wrapped, &ours).unwrap().expose(),
        *generated.plaintext.expose()
    );
    for other in [
        context(2, "field"),
        context(1, "vault"),
        WrapContext {
            dek: DekId(uuid::Uuid::from_u128(100)),
            ..ours.clone()
        },
        WrapContext {
            owner: Owner::Platform,
            ..ours.clone()
        },
    ] {
        assert_eq!(
            local.unwrap_now("default", &generated.wrapped, &other).err(),
            Some(ProviderError::Invalid)
        );
    }
}

/// R12: the wrap round-trips, binds its context, and a fresh nonce makes two wraps differ.
#[test]
fn wrap_roundtrip_binds_context() {
    let local = LocalProvider::new(ring(3, &[]));
    let ctx = context(1, "vault");
    let a = local.wrap("default", &ctx, &[7; 32]).unwrap();
    let b = local.wrap("default", &ctx, &[7; 32]).unwrap();
    assert_ne!(a, b);
    assert_eq!(*local.unwrap_now("default", &a, &ctx).unwrap().expose(), [7; 32]);
    let mut altered = a.clone();
    *altered.last_mut().unwrap() ^= 1;
    assert_eq!(
        local.unwrap_now("default", &altered, &ctx).err(),
        Some(ProviderError::Invalid)
    );
    assert_eq!(
        local.unwrap_now("default", &a[..40], &ctx).err(),
        Some(ProviderError::Invalid)
    );
}

/// R12, R25: a previous master still unwraps, picked by key id; rewrap moves it to the current one.
#[test]
fn previous_master_still_unwraps() {
    let ctx = context(1, "field");
    let old = LocalProvider::new(ring(1, &[]));
    let wrapped = old.wrap("default", &ctx, &[5; 32]).unwrap();
    let rotated = LocalProvider::new(ring(2, &[1]));
    assert_eq!(
        *rotated.unwrap_now("default", &wrapped, &ctx).unwrap().expose(),
        [5; 32]
    );
    assert_eq!(LocalProvider::master_of(&wrapped), Some(KeyId::of(&[1; 32])));
    let moved = futures::executor::block_on(rotated.rewrap("default", "default", &wrapped, &ctx, D)).unwrap();
    assert_eq!(LocalProvider::master_of(&moved), Some(KeyId::of(&[2; 32])));
    // Dropping the previous master leaves the old wrap with no key (NotFound), the new one fine.
    let dropped = LocalProvider::new(ring(2, &[]));
    assert_eq!(
        dropped.unwrap_now("default", &wrapped, &ctx).err(),
        Some(ProviderError::NotFound)
    );
    assert_eq!(*dropped.unwrap_now("default", &moved, &ctx).unwrap().expose(), [5; 32]);
}

/// R12: one master, many refs: a ref other than `default` is a different KEK.
#[test]
fn distinct_refs_give_distinct_keks() {
    let local = LocalProvider::new(ring(1, &[]));
    let ctx = context(1, "field");
    let wrapped = local.wrap("tenant-a", &ctx, &[9; 32]).unwrap();
    assert_eq!(
        local.unwrap_now("default", &wrapped, &ctx).err(),
        Some(ProviderError::Invalid)
    );
    assert_eq!(*local.unwrap_now("tenant-a", &wrapped, &ctx).unwrap().expose(), [9; 32]);
    let moved = futures::executor::block_on(local.rewrap("tenant-a", "default", &wrapped, &ctx, D)).unwrap();
    assert_eq!(*local.unwrap_now("default", &moved, &ctx).unwrap().expose(), [9; 32]);
}

/// R4: the context is a flat map of owner, purpose and DEK id.
#[test]
fn the_context_names_owner_purpose_and_dek() {
    let ctx = context(1, "vault");
    let map = ctx.map();
    assert_eq!(map[0].0, "owner");
    assert_eq!(map[1], ("purpose", "vault".to_owned()));
    assert_eq!(map[2].0, "dek");
    assert_eq!(
        WrapContext {
            owner: Owner::Platform,
            ..ctx
        }
        .map()[0]
            .1,
        "platform"
    );
}
