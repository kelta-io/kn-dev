//! Kn-dev spec ops/ui-portability R7, R8: the renderers a write's runtime components must have.
//! Read on the write's own transaction, under the fences it already holds, as the view ceilings
//! are: a platform value change moves the global head G, which every view input reads.

use core_metadata::WriteError;
use core_metadata::store::Tx;
use core_views::portability::{REQUIRED_RENDERERS, required_renderers};
use serde_json::Value;

/// The platform value of [`REQUIRED_RENDERERS`], else its default. The setting is platform scope
/// only (R7), so no tenant or tier value applies.
const REQUIRED: &str = "SELECT COALESCE(p.value, d.default_value) FROM setting_definition d \
     LEFT JOIN setting_platform_value p ON p.key = d.key AND p.scope = 'platform' \
     WHERE d.key = $1";

/// The required renderers on `tx`. A missing definition reads as web only, which every placed
/// component has; a value off the setting's schema fails closed.
pub(crate) async fn required(tx: &mut Tx<'_, '_>) -> Result<Vec<String>, WriteError> {
    let query = sqlx::query_scalar::<_, Value>(REQUIRED).bind(REQUIRED_RENDERERS);
    let value = match tx {
        Tx::Tenant(tx) => query.fetch_optional(tx.conn()).await,
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.fetch_optional(tx.conn()).await,
    }
    .map_err(WriteError::Database)?;
    match value {
        None => Ok(vec!["web".to_owned()]),
        Some(value) => required_renderers(&value).map_err(WriteError::Internal),
    }
}
