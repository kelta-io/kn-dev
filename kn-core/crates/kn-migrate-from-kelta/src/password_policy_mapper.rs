//! Exact V227 password-policy projection. An absent row is an authenticated, implicit source
//! default policy, never a fabricated legacy row. The synthetic target revalidates the input.

use jiff::Timestamp;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{artifact::Record, report::Blocker};

const SHAPE: &str = "PASSWORD_POLICY_SHAPE_UNSUPPORTED";
const VALUES: &str = "PASSWORD_POLICY_VALUE_UNSUPPORTED";
const MFA: &str = "PASSWORD_POLICY_MFA_UNSUPPORTED";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Values {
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

    fn validate(&self) -> Result<(), Blocker> {
        if self.mfa_required {
            return Err(Blocker::new(MFA));
        }
        if !(8..=64).contains(&self.min_length)
            || !(64..=128).contains(&self.max_length)
            || self.min_length > self.max_length
            || !(1..=24).contains(&self.history_count)
            || !(3..=10).contains(&self.lockout_threshold)
            || self
                .lockout_duration_minutes
                .checked_mul(60)
                .is_none_or(|n| !(600..=86400).contains(&n))
            || self.max_age_days.is_some_and(|n| !(1..=3650).contains(&n))
        {
            return Err(Blocker::new(VALUES));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceRow {
    id: String,
    tenant_id: String,
    min_length: i64,
    max_length: i64,
    require_uppercase: bool,
    require_lowercase: bool,
    require_digit: bool,
    require_special: bool,
    history_count: i64,
    dictionary_check: bool,
    personal_data_check: bool,
    lockout_threshold: i64,
    lockout_duration_minutes: i64,
    max_age_days: Option<i64>,
    mfa_required: bool,
    created_at: String,
    updated_at: String,
}

#[cfg_attr(not(feature = "synthetic-target"), allow(dead_code))]
struct Provenance {
    identity: Uuid,
    digest: [u8; 32],
    created: Timestamp,
    updated: Timestamp,
}

pub(crate) struct Policy {
    values: Values,
    source: Option<Provenance>,
}

impl Policy {
    pub(crate) fn rows(&self) -> usize {
        usize::from(self.source.is_some())
    }
    pub(crate) fn strengthened(&self) -> bool {
        self.values.min_length < 12
    }

    #[cfg(feature = "synthetic-target")]
    pub(crate) fn target_plan(
        self,
        run: Uuid,
        tenant: Uuid,
    ) -> Result<core_tenancy::migration::password_policy::Plan, Blocker> {
        use core_tenancy::migration::{MappedId, password_policy as target};
        let v = self.values;
        let source = self.source.map(|s| target::Provenance {
            identity: MappedId {
                source_digest: s.digest,
                target: s.identity,
            },
            created_at: s.created.to_string(),
            updated_at: s.updated.to_string(),
        });
        target::Plan::new(
            run,
            tenant,
            source,
            target::Values {
                min_length: v.min_length,
                max_length: v.max_length,
                require_uppercase: v.require_uppercase,
                require_lowercase: v.require_lowercase,
                require_digit: v.require_digit,
                require_special: v.require_special,
                history_count: v.history_count,
                dictionary_check: v.dictionary_check,
                personal_data_check: v.personal_data_check,
                lockout_threshold: v.lockout_threshold,
                lockout_duration_minutes: v.lockout_duration_minutes,
                max_age_days: v.max_age_days,
                mfa_required: v.mfa_required,
            },
        )
        .map_err(|_| Blocker::new(VALUES))
    }
}

#[derive(Default)]
pub(crate) struct Projection {
    tenant: Option<String>,
    policy: Option<Policy>,
}

fn utc(value: &str) -> Result<Timestamp, Blocker> {
    // The synthetic source is UTC, and the tagged columns are timestamptz. Preserve exact
    // microseconds while refusing missing/other offset or an inverted source clock.
    if !value.ends_with('Z') && !value.ends_with("+00:00") && !value.ends_with("+00") {
        return Err(Blocker::new(SHAPE));
    }
    let time = value.parse::<Timestamp>().map_err(|_| Blocker::new(SHAPE))?;
    if time.as_nanosecond() % 1000 != 0 {
        return Err(Blocker::new(SHAPE));
    }
    Ok(time)
}

impl Projection {
    pub(crate) fn accept(&mut self, record: &Record) -> Result<(), Blocker> {
        if record.dataset == "public.tenant" {
            if self.tenant.replace(record.legacy_id.clone()).is_some() {
                return Err(Blocker::new(SHAPE));
            }
            return Ok(());
        }
        if record.dataset != "public.password_policy" {
            return Ok(());
        }
        if self.policy.is_some() {
            return Err(Blocker::new(SHAPE));
        }
        let object: serde_json::Value = serde_json::from_str(&record.row_json).map_err(|_| Blocker::new(SHAPE))?;
        // `max_age_days` is nullable, never optional. Reject missing as well as extra fields.
        if object.as_object().is_none_or(|o| o.len() != 17) {
            return Err(Blocker::new(SHAPE));
        }
        let row: SourceRow = serde_json::from_str(&record.row_json).map_err(|_| Blocker::new(SHAPE))?;
        if row.id.is_empty()
            || row.id.len() > 36
            || row.id != record.legacy_id
            || self.tenant.as_deref() != Some(row.tenant_id.as_str())
            || record.target_id.get_version_num() != 7
        {
            return Err(Blocker::new(SHAPE));
        }
        let created = utc(&row.created_at)?;
        let updated = utc(&row.updated_at)?;
        if created > updated {
            return Err(Blocker::new(SHAPE));
        }
        let mut digest = Sha256::new();
        for part in [record.dataset.as_bytes(), record.legacy_id.as_bytes()] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part);
        }
        let values = Values {
            min_length: row.min_length,
            max_length: row.max_length,
            require_uppercase: row.require_uppercase,
            require_lowercase: row.require_lowercase,
            require_digit: row.require_digit,
            require_special: row.require_special,
            history_count: row.history_count,
            dictionary_check: row.dictionary_check,
            personal_data_check: row.personal_data_check,
            lockout_threshold: row.lockout_threshold,
            lockout_duration_minutes: row.lockout_duration_minutes,
            max_age_days: row.max_age_days,
            mfa_required: row.mfa_required,
        };
        values.validate()?;
        self.policy = Some(Policy {
            values,
            source: Some(Provenance {
                identity: record.target_id,
                digest: digest.finalize().into(),
                created,
                updated,
            }),
        });
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Policy, Blocker> {
        self.tenant.ok_or_else(|| Blocker::new(SHAPE))?;
        Ok(self.policy.unwrap_or_else(|| Policy {
            values: Values::source_defaults(),
            source: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn record(dataset: &str, id: &str, fields: Value) -> Record {
        Record {
            dataset: dataset.to_owned(),
            legacy_id: id.to_owned(),
            target_id: Uuid::now_v7(),
            row_json: fields.to_string(),
        }
    }

    fn policy() -> Value {
        json!({"id":"policy","tenant_id":"tenant","min_length":10,"max_length":100,"require_uppercase":true,
            "require_lowercase":false,"require_digit":true,"require_special":true,"history_count":4,
            "dictionary_check":true,"personal_data_check":true,"lockout_threshold":6,"lockout_duration_minutes":15,
            "max_age_days":90,"mfa_required":false,"created_at":"2026-06-01T00:00:00.123456Z","updated_at":"2026-07-08T00:00:00Z"})
    }

    fn projection() -> Projection {
        let mut p = Projection::default();
        p.accept(&record("public.tenant", "tenant", json!({"id":"tenant"})))
            .unwrap();
        p
    }

    #[test]
    fn defaults_and_explicit_source_have_distinct_provenance() {
        let implicit = projection().finish().unwrap();
        assert_eq!(implicit.rows(), 0);
        assert_eq!(implicit.values, Values::source_defaults());
        assert!(implicit.strengthened());
        let mut p = projection();
        let row = record("public.password_policy", "policy", policy());
        p.accept(&row).unwrap();
        assert!(p.accept(&row).is_err());
        let explicit = p.finish().unwrap();
        assert_eq!(explicit.rows(), 1);
        assert!(explicit.strengthened());
        let provenance = explicit.source.unwrap();
        assert_eq!(provenance.identity, row.target_id);
        assert_eq!(provenance.created.to_string(), "2026-06-01T00:00:00.123456Z");
        assert_eq!(provenance.updated.to_string(), "2026-07-08T00:00:00Z");
        assert_ne!(provenance.digest, [0; 32]);
    }

    #[test]
    fn rejects_invalid_source_values_shapes_and_scope() {
        for (key, value, code) in [
            ("tenant_id", json!("peer"), SHAPE),
            ("id", json!("wrong"), SHAPE),
            ("min_length", json!("10"), SHAPE),
            ("require_digit", json!(1), SHAPE),
            ("min_length", json!(7), VALUES),
            ("max_length", json!(129), VALUES),
            ("history_count", json!(0), VALUES),
            ("lockout_threshold", json!(11), VALUES),
            ("lockout_duration_minutes", json!(i64::MAX), VALUES),
            ("max_age_days", json!(0), VALUES),
            ("mfa_required", json!(true), MFA),
            ("created_at", json!("2026-06-01T00:00:00.1234567Z"), SHAPE),
            ("updated_at", json!("2026-05-01T00:00:00Z"), SHAPE),
            ("created_at", json!("2026-06-01T00:00:00+01:00"), SHAPE),
        ] {
            let mut fields = policy();
            fields[key] = value;
            let error = projection()
                .accept(&record("public.password_policy", "policy", fields))
                .unwrap_err();
            assert_eq!(serde_json::to_value(error).unwrap()["code"], code, "{key}");
        }
        let mut fields = policy();
        fields.as_object_mut().unwrap().remove("max_age_days");
        assert!(
            projection()
                .accept(&record("public.password_policy", "policy", fields))
                .is_err()
        );
    }
}
