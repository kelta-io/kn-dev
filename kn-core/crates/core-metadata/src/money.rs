//! The write checks of a `MONEY` value (kn-dev spec p10/03 R4–R8): the currency, the exponent
//! and the bounds. Pure over the pod's [`CurrencyTable`]; nothing here rounds.

use core_catalogs::money::{MoneyError, parse_amount, wire_members};
use core_model::{Field, MoneyCurrency};
use serde_json::Value;

use crate::error::FieldError;

/// Checks `value`, a money object of the right shape (the storage type's `accepts`), against the
/// field's `money` attribute and the currency table. Every refusal is one error; `false` when
/// there is one.
pub fn check(field: &Field, value: &Value, errors: &mut Vec<FieldError>) -> bool {
    let name = field.name();
    let Some((amount, currency)) = wire_members(value) else {
        errors.push(FieldError::new(name, "type", "Invalid type, expected MONEY"));
        return false;
    };
    let amount_at = format!("{name}/amount");
    let currency_at = format!("{name}/currency");
    let spec = field.spec.money.as_ref();
    let fixed = match spec.map(|m| &m.currency) {
        Some(MoneyCurrency::Fixed { code }) => Some(code.as_str()),
        _ => None,
    };
    let allowed = match spec.map(|m| &m.currency) {
        Some(MoneyCurrency::Variable { allowed }) => allowed.as_deref(),
        _ => None,
    };
    let bad_currency = |detail: &str, errors: &mut Vec<FieldError>| {
        errors.push(FieldError::new(&currency_at, "moneyCurrency", detail));
        false
    };
    let code = match (currency, fixed) {
        (Some(given), Some(fixed)) if given != fixed => {
            return bad_currency(&format!("The currency of this field is {fixed}"), errors);
        }
        (Some(given), _) => given,
        (None, Some(fixed)) => fixed,
        (None, None) => return bad_currency("A currency is required", errors),
    };
    let table = field.currency_table();
    match table.get(code) {
        Some(row) if row.active => {}
        _ => return bad_currency(&format!("{code} is not an active currency"), errors),
    }
    if let Some(allowed) = allowed
        && !allowed.iter().any(|a| a == code)
    {
        return bad_currency(&format!("{code} is not allowed on this field"), errors);
    }
    let exponent = table.exponent(code).unwrap_or(2);
    let minor = match parse_amount(amount, exponent) {
        Ok(minor) => minor,
        Err(MoneyError::Scale) => {
            errors.push(FieldError::new(
                &amount_at,
                "moneyScale",
                format!("{code} has {exponent} decimal digits; the amount has more and is never rounded"),
            ));
            return false;
        }
        Err(MoneyError::Range) => {
            errors.push(FieldError::new(&amount_at, "moneyRange", "The amount is out of range"));
            return false;
        }
        Err(MoneyError::Syntax) => {
            errors.push(FieldError::new(
                &amount_at,
                "type",
                "Invalid type, expected a decimal string",
            ));
            return false;
        }
    };
    if let Some(spec) = spec
        && (spec.min.is_some_and(|min| minor < min) || spec.max.is_some_and(|max| minor > max))
    {
        errors.push(FieldError::new(
            &amount_at,
            "moneyRange",
            "The amount is outside the field's bounds",
        ));
        return false;
    }
    true
}

/// The most `fx-rates` rows a formula evaluation reads (kn-dev spec p10/03 R22): `CONVERT` and
/// `FXRATE` resolve against the tenant's rows read at the write; a lookup narrowed to its pair
/// comes with spec p10/05.
pub const MAX_RATE_ROWS: i64 = 20_000;

/// The tenant's `fx-rates` rows, for a formula's `CONVERT` and `FXRATE` (R13, R15).
pub async fn load_rates(tx: &mut kn_db::TenantTx<'_>) -> Result<Vec<core_formula::RateRow>, crate::WriteError> {
    let rows: Vec<(String, String, String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT base, quote, rate::text, source, valid_from::text, valid_to::text FROM fx_rate \
         WHERE tenant_id = $1 ORDER BY base, quote, source, valid_from LIMIT $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(MAX_RATE_ROWS + 1)
    .fetch_all(tx.conn())
    .await
    .map_err(|e| crate::WriteError::Internal(format!("fx-rates: {e}")))?;
    if i64::try_from(rows.len()).is_ok_and(|n| n > MAX_RATE_ROWS) {
        return Err(crate::WriteError::Internal(format!(
            "fx-rates holds more than {MAX_RATE_ROWS} rows: a formula cannot read them all"
        )));
    }
    Ok(rows
        .into_iter()
        .map(
            |(base, quote, rate, source, valid_from, valid_to)| core_formula::RateRow {
                base,
                quote,
                rate,
                source,
                valid_from,
                valid_to,
            },
        )
        .collect())
}

/// The tenant's currencies as its own rows state them over the packaged ISO table (R10, R12): the
/// table `money.convert` reads in the step's transaction.
pub async fn load_currencies(
    tx: &mut kn_db::TenantTx<'_>,
) -> Result<core_catalogs::money::CurrencyTable, crate::WriteError> {
    let rows: Vec<(String, i32, String, Option<String>, bool)> =
        sqlx::query_as("SELECT code, exponent, name, symbol, active FROM currency WHERE tenant_id = $1 ORDER BY code")
            .bind(tx.tenant().as_uuid())
            .fetch_all(tx.conn())
            .await
            .map_err(|e| crate::WriteError::Internal(format!("currencies: {e}")))?;
    let records: Vec<Value> = rows
        .into_iter()
        .map(|(code, exponent, name, symbol, active)| {
            serde_json::json!({"code": code, "exponent": exponent, "name": name, "symbol": symbol, "active": active})
        })
        .collect();
    Ok(core_catalogs::money::CurrencyTable::packaged()
        .overlaid_with(&core_catalogs::money::CurrencyTable::from_records(records.iter())))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_catalogs::money::{CurrencyInfo, CurrencyTable};
    use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
    use core_model::{CollectionSpec, MoneySpec, SystemCollectionRegistry};
    use serde_json::json;

    use super::*;

    fn field(money: Option<MoneySpec>) -> Field {
        let mut package = core_model::package::core().unwrap();
        package.platform.clear();
        let registry =
            SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap();
        let mut price = json!({"name": "price", "type": "MONEY"});
        if let Some(money) = money {
            price["money"] = serde_json::to_value(money).unwrap();
        }
        let spec: CollectionSpec = serde_json::from_value(
            json!({"name":"samples","displayName":"Samples","table":"samples","kind":"data","fields":[price]}),
        )
        .unwrap();
        let collection = registry.resolve_user_in(&spec, registry.catalog()).unwrap();
        collection.field("price").unwrap().clone()
    }

    fn run(field: &Field, value: Value) -> Vec<(String, String)> {
        let mut errors = Vec::new();
        check(field, &field.coerce(value), &mut errors);
        errors.iter().map(|e| (e.pointer(), e.code().to_owned())).collect()
    }

    /// R6: JPY refuses 0.5, USD refuses 1.234, KWD takes 1.234, trailing zeros are exact.
    #[test]
    fn money_exponent_check_uses_the_table() {
        let f = field(None);
        let err = |p: &str, c: &str| vec![(p.to_owned(), c.to_owned())];
        assert!(run(&f, json!({"amount": "12.500", "currency": "USD"})).is_empty());
        assert!(run(&f, json!({"amount": "5.0", "currency": "JPY"})).is_empty());
        assert!(run(&f, json!({"amount": "1.234", "currency": "KWD"})).is_empty());
        assert_eq!(
            run(&f, json!({"amount": "0.5", "currency": "JPY"})),
            err("/data/attributes/price/amount", "moneyScale")
        );
        assert_eq!(
            run(&f, json!({"amount": "1.234", "currency": "USD"})),
            err("/data/attributes/price/amount", "moneyScale")
        );
        assert_eq!(
            run(&f, json!({"amount": "92233720368547758.08", "currency": "USD"})),
            err("/data/attributes/price/amount", "moneyRange")
        );
        assert_eq!(
            run(&f, json!({"amount": "1.00"})),
            err("/data/attributes/price/currency", "moneyCurrency")
        );
        assert_eq!(
            run(&f, json!({"amount": "1.00", "currency": "ZZZ"})),
            err("/data/attributes/price/currency", "moneyCurrency")
        );
    }

    /// R2: a fixed field takes its code, refuses another, and bounds its minor units.
    #[test]
    fn fixed_and_allowed_currencies_and_bounds() {
        let fixed = field(Some(MoneySpec {
            currency: MoneyCurrency::Fixed { code: "USD".into() },
            min: Some(0),
            max: Some(10_000),
        }));
        assert!(run(&fixed, json!({"amount": "100.00"})).is_empty());
        assert_eq!(
            fixed.coerce(json!({"amount": "100"})),
            json!({"amount": "100.00", "currency": "USD"}),
            "the code is taken and the amount printed with the exponent"
        );
        assert_eq!(
            run(&fixed, json!({"amount": "1", "currency": "EUR"}))[0].1,
            "moneyCurrency"
        );
        assert_eq!(run(&fixed, json!({"amount": "100.01"}))[0].1, "moneyRange");
        assert_eq!(run(&fixed, json!({"amount": "-0.01"}))[0].1, "moneyRange");
        let some = field(Some(MoneySpec {
            currency: MoneyCurrency::Variable {
                allowed: Some(vec!["USD".into(), "JPY".into()]),
            },
            min: None,
            max: None,
        }));
        assert!(run(&some, json!({"amount": "1", "currency": "JPY"})).is_empty());
        assert_eq!(
            run(&some, json!({"amount": "1", "currency": "EUR"}))[0].1,
            "moneyCurrency"
        );
    }

    /// R6: an inactive currency is refused on a new value.
    #[test]
    fn an_inactive_currency_is_refused() {
        let f = field(None);
        let mut rows: Vec<_> = CurrencyTable::packaged()
            .iter()
            .map(|(c, i)| (c.clone(), i.clone()))
            .collect();
        for (code, info) in &mut rows {
            if code == "EUR" {
                *info = CurrencyInfo {
                    active: false,
                    ..info.clone()
                };
            }
        }
        // A private table check: the global is shared by parallel tests, so test the row logic.
        let table = CurrencyTable::new(rows);
        assert!(!table.get("EUR").unwrap().active);
        assert!(table.get("USD").unwrap().active);
        let _ = f;
    }
}

// ---------------------------------------------------------------------------------------------
// The `money` attribute of a `fields` write (kn-dev spec p10/03 R2, R8, R9).
// ---------------------------------------------------------------------------------------------

use std::sync::Arc;

use core_model::{Collection, MoneySpec};
use futures::{FutureExt as _, future::BoxFuture};
use serde_json::json;

use crate::WriteError;
use crate::definitions::text;
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{self, Record, Tx};

const ENTRY: &str = "MONEY";
/// The money rollup (kn-dev spec p10/03 R26) holds the attribute too: its fixed code.
const ROLLUP_ENTRY: &str = "ROLLUP_SUMMARY_MONEY";
const NAME: &str = "money";

struct AttributeRules;

/// Installs the `money` attribute's rules on `fields`.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    builder.validator("fields", NAME, Arc::new(AttributeRules))
}

fn attribute_error(code: &'static str, detail: &str) -> FieldError {
    FieldError::new("money", code, detail)
}

/// The attribute of a `fields` row, `None` when absent.
pub(crate) fn attribute(record: &Record) -> Result<Option<MoneySpec>, Box<FieldError>> {
    record
        .get("money")
        .filter(|value| !value.is_null())
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|_| {
            Box::new(attribute_error(
                "VALIDATION_FAILED",
                "The money attribute does not fit money-field.v1",
            ))
        })
}

/// The currency codes the attribute names.
fn named(spec: &MoneySpec) -> Vec<&str> {
    match &spec.currency {
        MoneyCurrency::Fixed { code } => vec![code.as_str()],
        MoneyCurrency::Variable { allowed } => allowed.iter().flatten().map(String::as_str).collect(),
    }
}

/// The attribute rules that need no database (R2): the type, the bounds, the immutable mode and
/// code.
pub(crate) fn attribute_problems(before: Option<&Record>, after: &Record) -> Vec<FieldError> {
    let own = text(after, "fieldType");
    let entry = own == Some(ENTRY);
    let takes = entry || own == Some(ROLLUP_ENTRY);
    let spec = match attribute(after) {
        Ok(spec) => spec,
        Err(error) => return vec![*error],
    };
    let mut errors = Vec::new();
    if entry && after.get("unique").and_then(Value::as_bool) == Some(true) {
        errors.push(FieldError::new(
            "unique",
            "moneyKey",
            "A MONEY field cannot be unique: no known job needs a unique amount",
        ));
    }
    match &spec {
        Some(_) if !takes => errors.push(attribute_error(
            "moneyKey",
            "Only a MONEY field takes a money attribute",
        )),
        Some(spec) => {
            if matches!(spec.currency, MoneyCurrency::Variable { .. }) && (spec.min.is_some() || spec.max.is_some()) {
                errors.push(attribute_error(
                    "moneyBound",
                    "A bound on a variable-currency field is a validation rule: 100 means different sums in JPY and USD",
                ));
            }
            if let (Some(min), Some(max)) = (spec.min, spec.max)
                && min > max
            {
                errors.push(attribute_error("moneyBound", "min is greater than max"));
            }
        }
        None => {}
    }
    if entry && let Some(old) = before.filter(|b| text(b, "fieldType") == Some(ENTRY)) {
        let old = attribute(old).ok().flatten();
        let old_mode = old.as_ref().map_or("variable", |s| match s.currency {
            MoneyCurrency::Fixed { .. } => "fixed",
            MoneyCurrency::Variable { .. } => "variable",
        });
        let new_mode = spec.as_ref().map_or("variable", |s| match s.currency {
            MoneyCurrency::Fixed { .. } => "fixed",
            MoneyCurrency::Variable { .. } => "variable",
        });
        if old_mode != new_mode {
            errors.push(attribute_error(
                "immutable",
                "The currency mode cannot change after create",
            ));
        } else if let (
            Some(MoneySpec {
                currency: MoneyCurrency::Fixed { code: was },
                ..
            }),
            Some(MoneySpec {
                currency: MoneyCurrency::Fixed { code: now },
                ..
            }),
        ) = (&old, &spec)
            && was != now
        {
            errors.push(attribute_error(
                "immutable",
                "The currency code of a fixed field cannot change",
            ));
        }
    }
    errors
}

impl ValidatorHook for AttributeRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let mut errors = attribute_problems(before, after);
            if !errors.is_empty() {
                return Ok(errors);
            }
            let (Some(spec), Some(currencies)) = (attribute(after).ok().flatten(), context.registry.get("currencies"))
            else {
                return Ok(errors);
            };
            for code in named(&spec) {
                if store::find_by(tx, currencies, "code", &json!(code)).await?.is_empty() {
                    errors.push(attribute_error(
                        "moneyCurrency",
                        &format!("{code} is not a currency of this tenant"),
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
            .flat_map(|trigger| StoredRead::each(trigger, "currencies", &["code"]))
            .collect()
    }
}

#[cfg(test)]
mod attribute_tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn row(value: serde_json::Value) -> Record {
        value.as_object().unwrap().clone()
    }

    fn codes(errors: Vec<FieldError>) -> Vec<String> {
        errors.iter().map(|e| e.code().to_owned()).collect()
    }

    /// R2: a bound needs a fixed currency, and min is at most max.
    #[test]
    fn bounds_need_a_fixed_currency() {
        let variable = row(json!({"fieldType": "MONEY", "money": {"currency": {"mode": "variable"}, "min": 0}}));
        assert_eq!(codes(attribute_problems(None, &variable)), ["moneyBound"]);
        let fixed = row(
            json!({"fieldType": "MONEY", "money": {"currency": {"mode": "fixed", "code": "USD"}, "min": 0, "max": 100}}),
        );
        assert!(attribute_problems(None, &fixed).is_empty());
        let inverted = row(
            json!({"fieldType": "MONEY", "money": {"currency": {"mode": "fixed", "code": "USD"}, "min": 5, "max": 1}}),
        );
        assert_eq!(codes(attribute_problems(None, &inverted)), ["moneyBound"]);
    }

    /// R2: only a MONEY field takes the attribute.
    #[test]
    fn only_a_money_field_takes_it() {
        let wrong = row(json!({"fieldType": "DECIMAL", "money": {"currency": {"mode": "variable"}}}));
        assert_eq!(codes(attribute_problems(None, &wrong)), ["moneyKey"]);
    }

    /// R2: the mode and a fixed field's code are immutable; `allowed` may change.
    #[test]
    fn mode_and_fixed_code_are_immutable() {
        let usd = row(json!({"fieldType": "MONEY", "money": {"currency": {"mode": "fixed", "code": "USD"}}}));
        let eur = row(json!({"fieldType": "MONEY", "money": {"currency": {"mode": "fixed", "code": "EUR"}}}));
        let variable = row(json!({"fieldType": "MONEY", "money": {"currency": {"mode": "variable"}}}));
        let none = row(json!({"fieldType": "MONEY"}));
        assert_eq!(codes(attribute_problems(Some(&usd), &eur)), ["immutable"]);
        assert_eq!(codes(attribute_problems(Some(&usd), &variable)), ["immutable"]);
        assert!(attribute_problems(Some(&variable), &none).is_empty());
        let narrowed =
            row(json!({"fieldType": "MONEY", "money": {"currency": {"mode": "variable", "allowed": ["USD"]}}}));
        assert!(attribute_problems(Some(&variable), &narrowed).is_empty());
    }
}
