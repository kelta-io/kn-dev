//! R5 (Q28): the tier of a tenant is its edition's `tier` row; a blank or unknown edition, and a
//! tenant with no row, use `tenancy.default-tier`.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use kn_db::TenantId;
use kn_settings::testing::StaticLayers;
use kn_settings::{Layers, PlatformValue, Scope, Settings, TenantLayer, Tier};
use serde_json::json;
use uuid::Uuid;

fn tiers() -> Vec<Tier> {
    ["FREE", "PROFESSIONAL", "ENTERPRISE", "UNLIMITED"]
        .into_iter()
        .map(|code| Tier {
            id: Uuid::now_v7(),
            code: code.into(),
            label: code.into(),
        })
        .collect()
}

async fn settings(default_tier: Option<&str>, tenant: TenantId, edition: Option<&str>, has_row: bool) -> Settings {
    let layers = StaticLayers::new(Layers {
        definitions: crate::definitions::embedded(),
        tiers: tiers(),
        values: default_tier
            .map(|t| PlatformValue {
                scope: Scope::Platform,
                tier_id: None,
                key: kn_settings::DEFAULT_TIER_KEY.into(),
                value: json!(t),
            })
            .into_iter()
            .collect(),
        tenant: None,
    });
    if has_row {
        layers.set_tenant(
            tenant,
            TenantLayer {
                tenant_id: tenant.as_uuid(),
                edition: edition.map(str::to_owned),
                values: Vec::new(),
            },
        );
    }
    let settings = Settings::new(Arc::new(layers), crate::definitions::fallback_registry());
    settings.load().await.unwrap();
    settings
}

async fn tier_of(default_tier: Option<&str>, edition: Option<&str>, has_row: bool) -> Option<String> {
    let tenant = TenantId::generate();
    let settings = settings(default_tier, tenant, edition, has_row).await;
    let view = settings.tenant(tenant).await.unwrap();
    view.tier().map(|t| t.code.clone())
}

#[tokio::test]
async fn blank_or_unknown_edition_uses_default_tier() {
    assert_eq!(
        tier_of(None, Some(" enterprise "), true).await.as_deref(),
        Some("ENTERPRISE")
    );
    assert_eq!(tier_of(None, Some(""), true).await.as_deref(), Some("PROFESSIONAL"));
    assert_eq!(tier_of(None, Some("GOLD"), true).await.as_deref(), Some("PROFESSIONAL"));
    assert_eq!(tier_of(None, None, true).await.as_deref(), Some("PROFESSIONAL"));
}

#[tokio::test]
async fn missing_tenant_uses_default_tier() {
    assert_eq!(tier_of(None, None, false).await.as_deref(), Some("PROFESSIONAL"));
}

#[tokio::test]
async fn default_tier_follows_setting() {
    assert_eq!(tier_of(Some("FREE"), Some("GOLD"), true).await.as_deref(), Some("FREE"));
    assert_eq!(tier_of(Some("FREE"), None, false).await.as_deref(), Some("FREE"));
}
