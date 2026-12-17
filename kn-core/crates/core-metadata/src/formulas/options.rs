//! Effective tenant formula settings, with portable mechanism bounds.
use crate::WriteError;
use core_formula::Limits;
use kn_settings::{Settings, View};

/// One tenant's effective formula options; no ambient clock or system timezone.
#[derive(Clone, Debug)]
pub struct FormulaOptions {
    /// Portable execution/compilation budgets.
    pub limits: Limits,
    /// UTC, fixed offset, or name from the formula engine's pinned database.
    pub time_zone: String,
    /// The setting `money.fx.default-source` (kn-dev spec p10/03 R15): the rate source a
    /// `CONVERT` or `FXRATE` that names none uses.
    pub fx_default_source: Option<String>,
}

impl FormulaOptions {
    /// Resolve the explicitly bound tenant's effective values.
    pub async fn resolve(settings: &Settings, tenant: Option<kn_db::TenantId>) -> Result<Self, WriteError> {
        let view = match tenant {
            Some(tenant) => settings
                .tenant(tenant)
                .await
                .map_err(|_| WriteError::Internal("formula settings unavailable".to_owned()))?,
            None => settings.platform(),
        };
        Self::from_view(&view)
    }

    /// Validate a resolved view against the engine's hard maxima rather than silently clamp.
    pub fn from_view(view: &View) -> Result<Self, WriteError> {
        let bounded = |key, default, maximum| {
            let value = view.u64_or(key, default);
            if !(1..=maximum).contains(&value) {
                return Err(WriteError::Internal("invalid effective formula budget".to_owned()));
            }
            u32::try_from(value).map_err(|_| WriteError::Internal("invalid effective formula budget".to_owned()))
        };
        let limits = Limits {
            max_expression_bytes: bounded("formula.max-expression-bytes", 65536, 1048576)?,
            max_nesting: bounded("formula.max-nesting", 512, 512)?,
            max_evaluation_steps: bounded("formula.max-evaluation-steps", 1000000, 10000000)?,
            max_output_bytes: bounded("formula.max-output-bytes", 1048576, 16777216)?,
        };
        let time_zone = match view.get::<serde_json::Value>("formula.time-zone") {
            Ok(serde_json::Value::String(zone)) => zone,
            Ok(_) => return Err(WriteError::Internal("invalid effective formula time zone".to_owned())),
            Err(_) => "UTC".to_owned(),
        };
        core_formula::Environment::new("2000-01-01T00:00:00.000Z", &time_zone)
            .map_err(|_| WriteError::Internal("invalid effective formula time zone".to_owned()))?;
        let fx_default_source = view.get::<Option<String>>("money.fx.default-source").ok().flatten();
        Ok(Self {
            limits,
            time_zone,
            fx_default_source,
        })
    }
}
