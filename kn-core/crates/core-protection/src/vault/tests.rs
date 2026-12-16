#![allow(clippy::unwrap_used)]

use super::*;
use crate::dek::{DekState, Owner, PURPOSE_VAULT};

fn aad(dek: DekId) -> Vec<u8> {
    let mut aad = b"aad".to_vec();
    aad.extend_from_slice(&dek.bytes());
    aad
}

/// R37: a tenant's vault value seals under the tenant's vault DEK and opens by its id; the platform
/// scope has its own DEK.
#[test]
fn the_vault_seals_under_the_scopes_vault_dek() {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let tenant = VaultScope::Tenant(Uuid::from_u128(1));
    let sealed = keys.vault_seal(tenant, aad, b"secret").unwrap();
    let opened = keys
        .vault_open(tenant, sealed.dek, &sealed.nonce, &aad(sealed.dek), &sealed.sealed)
        .unwrap();
    assert_eq!(opened.expose(), b"secret");
    // Another tenant, and the platform, hold other DEKs: the id names a key of another owner.
    for other in [VaultScope::Tenant(Uuid::from_u128(2)), VaultScope::Platform] {
        let err = keys.vault_open(other, sealed.dek, &sealed.nonce, &aad(sealed.dek), &sealed.sealed);
        assert!(err.is_err());
    }
    let platform = keys.vault_seal(VaultScope::Platform, aad, b"p").unwrap();
    assert_ne!(platform.dek, sealed.dek);
    assert_eq!(
        keys.memory()
            .unwrap()
            .snapshot()
            .iter()
            .filter(|row| row.purpose == PURPOSE_VAULT && row.state == DekState::Active)
            .count(),
        2
    );
    assert_eq!(VaultScope::Platform.owner(), Owner::Platform);
}

/// R3 of p3/05 on the new envelope: a wrong AAD, nonce or byte is `tag`; a short buffer is
/// `malformed`; a revoked DEK says so.
#[test]
fn each_failure_has_its_reason() {
    let keys = FieldKeys::ephemeral([1; 32], Vec::new()).unwrap();
    let scope = VaultScope::Tenant(Uuid::from_u128(1));
    let sealed = keys.vault_seal(scope, aad, b"secret").unwrap();
    let open = |nonce: &[u8], aad: &[u8], bytes: &[u8]| keys.vault_open(scope, sealed.dek, nonce, aad, bytes);
    assert_eq!(
        open(&sealed.nonce, b"other", &sealed.sealed).err(),
        Some(OpenFailure::Tag)
    );
    assert_eq!(
        open(&[0; 12], &aad(sealed.dek), &sealed.sealed).err(),
        Some(OpenFailure::Tag)
    );
    assert_eq!(
        open(&sealed.nonce, &aad(sealed.dek), &sealed.sealed[..5]).err(),
        Some(OpenFailure::Malformed)
    );
    keys.memory().unwrap().set_state(sealed.dek, DekState::Revoked);
    keys.cache().clear();
    assert_eq!(
        open(&sealed.nonce, &aad(sealed.dek), &sealed.sealed).err(),
        Some(OpenFailure::KeyRevoked)
    );
}
