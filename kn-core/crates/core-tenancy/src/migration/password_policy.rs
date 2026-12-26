//! Synthetic identity password-policy projection. The source policy is either explicit or the
//! pinned V227 default. Nine tenant settings pass through the ordinary guard pipeline.
use super::{MappedId, MigrationError, record};
use core_metadata::{Pipeline, Request, store::Tx};
use jiff::Timestamp;
use kn_db::{PlatformTx, TenantTx};
use kn_outbox::PendingReceipt;
use kn_settings::{Definition, Registry, Settings};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const PREFIX: &str = "identity.password.";
const REFUSAL: &str = "identity.password.history-refusal-limit";

/// V227 source values, before the approved minimum-length strengthening.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[allow(missing_docs)] // Field names are the exact source columns.
pub struct Values {
    pub min_length: i64,
    pub max_length: i64,
    pub require_uppercase: bool,
    pub require_lowercase: bool,
    pub require_digit: bool,
    pub require_special: bool,
    pub history_count: i64,
    pub dictionary_check: bool,
    pub personal_data_check: bool,
    pub lockout_threshold: i64,
    pub lockout_duration_minutes: i64,
    pub max_age_days: Option<i64>,
    pub mfa_required: bool,
}

impl Values {
    fn source_defaults() -> Self {
        Self {
            min_length: 8,
            max_length: 128,
            require_uppercase: false,
            require_lowercase: false,
            require_digit: false,
            require_special: false,
            history_count: 3,
            dictionary_check: true,
            personal_data_check: true,
            lockout_threshold: 5,
            lockout_duration_minutes: 30,
            max_age_days: None,
            mfa_required: false,
        }
    }

    fn projection(&self) -> Result<Vec<(&'static str, Value)>, MigrationError> {
        let seconds = self
            .lockout_duration_minutes
            .checked_mul(60)
            .ok_or(MigrationError::Commitment)?;
        if self.mfa_required
            || !(8..=64).contains(&self.min_length)
            || !(64..=128).contains(&self.max_length)
            || self.min_length > self.max_length
            || !(1..=24).contains(&self.history_count)
            || !(3..=10).contains(&self.lockout_threshold)
            || !(600..=86400).contains(&seconds)
            || self.max_age_days.is_some_and(|n| !(1..=3650).contains(&n))
        {
            return Err(MigrationError::Commitment);
        }
        let classes = [
            (self.require_uppercase, "uppercase"),
            (self.require_lowercase, "lowercase"),
            (self.require_digit, "digit"),
            (self.require_special, "symbol"),
        ]
        .into_iter()
        .filter_map(|(required, class)| required.then_some(class))
        .collect::<Vec<_>>();
        Ok(vec![
            ("min-length", json!(self.min_length.max(12))),
            ("max-length", json!(self.max_length)),
            ("required-character-classes", json!(classes)),
            ("history-depth", json!(self.history_count)),
            ("dictionary-check", json!(self.dictionary_check)),
            ("personal-data-check", json!(self.personal_data_check)),
            ("lockout-threshold", json!(self.lockout_threshold)),
            ("lockout-duration-seconds", json!(seconds)),
            ("max-age-days", json!(self.max_age_days.unwrap_or(0))),
        ])
    }
}

/// Historical source row identity and clocks; no native audit timestamp is forged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Provenance {
    /// Authenticated source row identity.
    pub identity: MappedId,
    /// Source creation time.
    pub created_at: String,
    /// Source update time.
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Output {
    identity: MappedId,
    key: String,
    value: Value,
}

/// Immutable projection; only constructor-validated source data can create one.
#[derive(Serialize)]
pub struct Plan {
    source: Option<Provenance>,
    values: Values,
    settings: Vec<Output>,
}

impl Plan {
    /// Construct stable output identities from the authenticated run, tenant and policy identity.
    /// When there is no source row, the output domain identifies the pinned default policy.
    pub fn new(run: Uuid, tenant: Uuid, source: Option<Provenance>, values: Values) -> Result<Self, MigrationError> {
        if source.is_none() && values != Values::source_defaults() {
            return Err(MigrationError::Commitment);
        }
        if let Some(p) = &source {
            let clock = |s: &str| -> Result<Timestamp, MigrationError> {
                if !s.ends_with('Z') {
                    return Err(MigrationError::Commitment);
                }
                let t = s.parse::<Timestamp>().map_err(|_| MigrationError::Commitment)?;
                if t.as_nanosecond() % 1000 != 0 {
                    return Err(MigrationError::Commitment);
                }
                Ok(t)
            };
            if p.identity.target.get_version_num() != 7
                || p.identity.source_digest == [0; 32]
                || clock(&p.created_at)? > clock(&p.updated_at)?
            {
                return Err(MigrationError::Commitment);
            }
        }
        let settings = values
            .projection()?
            .into_iter()
            .map(|(suffix, value)| {
                let key = format!("{PREFIX}{suffix}");
                let mut h = Sha256::new();
                h.update(b"p7-password-setting-v1\0");
                h.update(run.as_bytes());
                h.update(tenant.as_bytes());
                if let Some(p) = &source {
                    h.update([1]);
                    h.update(p.identity.source_digest);
                } else {
                    h.update([0]);
                }
                h.update(key.as_bytes());
                let digest: [u8; 32] = h.finalize().into();
                let mut bytes = *run.as_bytes();
                bytes[6..].copy_from_slice(&digest[..10]);
                bytes[6] = (bytes[6] & 0x0f) | 0x70;
                bytes[8] = (bytes[8] & 0x3f) | 0x80;
                Output {
                    identity: MappedId {
                        source_digest: digest,
                        target: Uuid::from_bytes(bytes),
                    },
                    key,
                    value,
                }
            })
            .collect();
        Ok(Self {
            source,
            values,
            settings,
        })
    }

    pub(super) fn validate(&self, run: Uuid, tenant: Uuid) -> Result<(), MigrationError> {
        let expected = Self::new(run, tenant, self.source.clone(), self.values.clone())?;
        if self.settings != expected.settings {
            return Err(MigrationError::Commitment);
        }
        Ok(())
    }

    pub(super) fn receipts(&self) -> Vec<Value> {
        let mut rows = Vec::new();
        if let Some(source) = &self.source {
            rows.push(json!({"resource":"password-policy","identity":source.identity,"disposition":"projected"}));
        }
        rows.extend(self.settings.iter().map(|s| json!({"resource":"password-policy-setting","identity":s.identity,"disposition":"mapped","key":s.key,"value":s.value})));
        rows
    }

    fn keys(&self) -> Vec<String> {
        self.settings
            .iter()
            .map(|s| s.key.clone())
            .chain([REFUSAL.to_owned()])
            .collect()
    }

    pub(super) async fn check_definitions(
        &self,
        tx: &mut PlatformTx<'_>,
        settings: &Settings,
    ) -> Result<(), MigrationError> {
        let actual = Registry::from_layers(
            core_settings::layers::read_platform(tx)
                .await
                .map_err(|_| MigrationError::Commitment)?,
        );
        let pinned: Value = serde_json::from_str(include_str!(
            "../../../../../kn-protocol/modules/kn-identity/package/platform/setting-definitions.json"
        ))
        .map_err(|_| MigrationError::Commitment)?;
        for key in self.keys() {
            let mut expected = pinned["records"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["key"] == key))
                .cloned()
                .ok_or(MigrationError::Commitment)?;
            expected["owner"] = json!("module:kn-identity");
            let expected: Definition = serde_json::from_value(expected).map_err(|_| MigrationError::Commitment)?;
            if !expected.guard || actual.definition(&key) != Some(&expected) {
                return Err(MigrationError::Commitment);
            }
        }
        let prefixes = [PREFIX.to_owned(), "tenancy.default-tier".to_owned()];
        if actual.to_layers(&prefixes) != settings.registry().to_layers(&prefixes) {
            return Err(MigrationError::Commitment);
        }
        Ok(())
    }

    pub(super) async fn map(
        &self,
        tx: &mut TenantTx<'_>,
        tenant: Uuid,
        pipeline: &Pipeline,
        request: &Request<'_>,
        pending: &mut Vec<PendingReceipt>,
    ) -> Result<(), MigrationError> {
        if !self.rows(tx, tenant).await?.is_empty() {
            return Err(MigrationError::Conflict);
        }
        let kind = pipeline.registry().get("setting-values").ok_or(MigrationError::Stage)?;
        for s in &self.settings {
            let saved = pipeline
                .create_identified(
                    &mut Tx::Tenant(tx),
                    request,
                    kind,
                    record(json!({"scope":"tenant","key":s.key,"value":s.value})),
                    Default::default(),
                    s.identity.target,
                )
                .await
                .map_err(|_| MigrationError::Stage)?;
            pending.extend(saved.pending);
        }
        Ok(())
    }

    async fn rows(
        &self,
        tx: &mut TenantTx<'_>,
        tenant: Uuid,
    ) -> Result<Vec<(Uuid, String, String, Value, Option<Uuid>, Option<Uuid>, Option<Uuid>)>, MigrationError> {
        sqlx::query_as("SELECT id,scope,key,value,profile_id,org_node_id,user_id FROM setting_value WHERE tenant_id=$1 AND key=ANY($2) ORDER BY key,id")
            .bind(tenant).bind(self.keys()).fetch_all(tx.conn()).await.map_err(|_|MigrationError::Readback)
    }

    pub(super) async fn readback(
        &self,
        tx: &mut TenantTx<'_>,
        tenant: Uuid,
        settings: &Settings,
    ) -> Result<Value, MigrationError> {
        let rows = self.rows(tx, tenant).await?;
        if rows.len() != self.settings.len()
            || self.settings.iter().any(|s| {
                !rows.contains(&(
                    s.identity.target,
                    "tenant".to_owned(),
                    s.key.clone(),
                    s.value.clone(),
                    None,
                    None,
                    None,
                ))
            })
        {
            return Err(MigrationError::Readback);
        }
        let view = core_settings::hooks::view_for_tx(settings, &mut Tx::Tenant(tx))
            .await
            .map_err(|_| MigrationError::Readback)?;
        let mut effective = serde_json::Map::new();
        for s in &self.settings {
            let resolved = view.effective(&s.key).map_err(|_| MigrationError::Readback)?;
            if resolved.value != &s.value
                || !matches!(resolved.source, kn_settings::Source::Tenant(id) if id.as_uuid() == tenant)
            {
                return Err(MigrationError::Readback);
            }
            effective.insert(s.key.clone(), resolved.value.clone());
        }
        let inherited = view.effective(REFUSAL).map_err(|_| MigrationError::Readback)?;
        let value = inherited.value.as_i64().ok_or(MigrationError::Readback)?;
        if !(3..=20).contains(&value)
            || !matches!(
                inherited.source,
                kn_settings::Source::Platform | kn_settings::Source::Tier(_) | kn_settings::Source::Default
            )
        {
            return Err(MigrationError::Readback);
        }
        Ok(
            json!({"resource":"password-policy-projection","source":self.source,"sourceValues":self.values,
            "effective":effective,"targetOnlyHistoryRefusalLimit":value,"targetOnlyHistoryRefusalSource":kn_settings::SourceDoc::from(inherited.source),"mfaRequiredDisposition":"not-required",
            "minimumStrengthened":self.values.min_length<12}),
        )
    }
}
