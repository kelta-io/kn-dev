//! The write checks of `currencies` and `fx-rates` (kn-dev spec p10/03 R10–R13): a currency is
//! deactivated, never deleted, and a rate names two currencies of the tenant, two different ones,
//! and a positive rate. The rest (the natural key, the immutable `code` and `exponent`, the
//! overlap of a pair's periods) is the collections' own definition and the database's.

use std::sync::Arc;

use core_model::Collection;
use futures::{FutureExt as _, future::BoxFuture};
use serde_json::{Map, Value, json};

use crate::definitions::text;
use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{self, Record, Tx};

/// The `currencies` collection.
pub const CURRENCIES: &str = "currencies";
/// The `fx-rates` collection.
pub const FX_RATES: &str = "fx-rates";
/// `409 CURRENCY_RETAINED`: a currency is deactivated, never deleted (R11).
pub const CURRENCY_RETAINED: &str = "CURRENCY_RETAINED";

const NAME: &str = "money";

/// The hooks of both collections.
struct Money;

/// Binds the delete guard of `currencies` and the validator of `fx-rates`.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let hooks = Arc::new(Money);
    builder
        .delete_guard(CURRENCIES, NAME, hooks.clone())
        .validator(FX_RATES, NAME, hooks)
}

/// The problems of an `fx-rates` record that need no database (R13): the pair and the rate.
pub fn rate_problems(record: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if let (Some(base), Some(quote)) = (text(record, "base"), text(record, "quote"))
        && base == quote
    {
        errors.push(FieldError::new(
            "quote",
            "fxPair",
            "A rate needs two different currencies",
        ));
    }
    let positive = match record.get("rate") {
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f > 0.0),
        Some(Value::String(s)) => s.parse::<f64>().is_ok_and(|f| f > 0.0),
        _ => true,
    };
    if !positive {
        errors.push(FieldError::new("rate", "fxRate", "A rate is greater than zero"));
    }
    errors
}

impl ValidatorHook for Money {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let mut errors = rate_problems(after);
            let Some(currencies) = context.registry.get(CURRENCIES) else {
                return Ok(errors);
            };
            for side in ["base", "quote"] {
                let Some(code) = text(after, side) else { continue };
                let known = store::find_by(tx, currencies, "code", &json!(code)).await?;
                if known.is_empty() {
                    errors.push(FieldError::new(
                        side,
                        "moneyCurrency",
                        format!("{code} is not a currency of this tenant"),
                    ));
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| StoredRead::each(trigger, CURRENCIES, &["code"]))
            .collect()
    }
}

impl DeleteGuard for Money {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async {
            Err(WriteError::Conflict {
                code: CURRENCY_RETAINED,
                detail: "A currency is never deleted: a stored amount cannot be read without its exponent. \
                         Deactivate it instead."
                    .to_owned(),
                meta: Map::new(),
            })
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Record {
        value.as_object().unwrap().clone()
    }

    /// R13: a pair is two currencies, a rate is positive.
    #[test]
    fn rates_refuse_a_same_currency_pair_and_a_non_positive_rate() {
        let codes = |r: Value| {
            rate_problems(&record(r))
                .iter()
                .map(|e| e.code().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(codes(json!({"base": "USD", "quote": "USD", "rate": 1})), ["fxPair"]);
        assert_eq!(codes(json!({"base": "USD", "quote": "EUR", "rate": 0})), ["fxRate"]);
        assert_eq!(
            codes(json!({"base": "USD", "quote": "EUR", "rate": "-1.5"})),
            ["fxRate"]
        );
        assert!(codes(json!({"base": "USD", "quote": "EUR", "rate": "0.000000000001"})).is_empty());
    }
}
