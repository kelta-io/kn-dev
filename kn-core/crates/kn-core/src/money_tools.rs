//! The flow tool `money.convert` (kn-dev spec p10/03 R22): a conversion that must be kept on a
//! record. A formula's `CONVERT` returns one value, so the tool returns the whole evidence
//! `{amount, base, quote, rate, inverse, rateSource, rateDate}` for the flow to write to the
//! record's own fields. It is the formula's function (`core_formula::convert_amount`: the same rate
//! resolution of R15, the same exact arithmetic rounded once), read in the step's own transaction
//! from the tenant's `fx-rates` and `currencies` rows. Nothing is written.

use std::sync::Arc;

use core_catalogs::money::{format_amount, parse_amount};
use core_flow_runs::errors::{self, FlowError};
use core_flow_runs::{Prepared, StepAnswer, StepTool, ToolCall};
use core_formula::{ConvertError, RateError};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_settings::Settings;
use serde_json::{Map, Value, json};

/// The tool's key.
pub const KEY: &str = "money.convert";

/// `Money.RateNotFound`: no rate of the pair is valid on the day (R15).
pub const RATE_NOT_FOUND: &str = "Money.RateNotFound";
/// `Money.SourceRequired`: neither the call nor `money.fx.default-source` names a source.
pub const SOURCE_REQUIRED: &str = "Money.SourceRequired";
/// `Money.Invalid`: an argument that is no money, currency, day or rounding mode.
pub const INVALID: &str = "Money.Invalid";

/// The names the tool raises besides the engine's.
pub const NAMES: [&str; 3] = [RATE_NOT_FOUND, SOURCE_REQUIRED, INVALID];

const DEFAULT_SOURCE: &str = "money.fx.default-source";

/// The tool, over the tenants' settings.
pub fn tool(settings: Settings) -> Arc<dyn StepTool> {
    Arc::new(Convert { settings })
}

struct Convert {
    settings: Settings,
}

struct Call {
    settings: Settings,
    parameters: Map<String, Value>,
}

impl StepTool for Convert {
    fn prepare<'a>(&'a self, call: ToolCall<'a>) -> BoxFuture<'a, Result<Box<dyn Prepared + 'a>, FlowError>> {
        async move {
            let parameters = call
                .parameters
                .as_object()
                .cloned()
                .ok_or_else(|| FlowError::new(errors::PARAMETERS_INVALID, "the parameters are an object"))?;
            let prepared: Box<dyn Prepared + 'a> = Box::new(Call {
                settings: self.settings.clone(),
                parameters,
            });
            Ok(prepared)
        }
        .boxed()
    }
}

fn invalid(detail: &str) -> FlowError {
    FlowError::new(INVALID, detail.to_owned())
}

fn text<'p>(parameters: &'p Map<String, Value>, name: &str) -> Result<&'p str, FlowError> {
    parameters
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(&format!("{name} is text")))
}

/// A day as `YYYY-MM-DD`.
fn is_day(text: &str) -> bool {
    text.len() == 10 && text.parse::<jiff::civil::Date>().is_ok()
}

impl Prepared for Call {
    fn call<'t, 'db>(self: Box<Self>, tx: &'t mut TenantTx<'db>) -> BoxFuture<'t, Result<StepAnswer, FlowError>>
    where
        Self: 't,
    {
        async move {
            let p = &self.parameters;
            if let Some(unknown) = p
                .keys()
                .find(|k| !["amount", "to", "asOf", "mode", "source"].contains(&k.as_str()))
            {
                return Err(invalid(&format!("'{unknown}' is not a parameter")));
            }
            let money = p
                .get("amount")
                .and_then(Value::as_object)
                .ok_or_else(|| invalid("amount is a money object {amount, currency}"))?;
            let (amount, from) = (text(money, "amount")?, text(money, "currency")?);
            let (to, as_of, mode) = (text(p, "to")?, text(p, "asOf")?, text(p, "mode")?);
            let source = match p.get("source") {
                None | Some(Value::Null) => None,
                Some(Value::String(source)) => Some(source.as_str()),
                Some(_) => return Err(invalid("source is text")),
            };
            if !is_day(as_of) {
                return Err(invalid("asOf is a date, YYYY-MM-DD"));
            }
            let table = core_metadata::money::load_currencies(tx)
                .await
                .map_err(|_| FlowError::new(errors::TASK_FAILED, "the currencies could not be read"))?;
            let exponent = |code: &str| {
                table
                    .exponent(code)
                    .ok_or_else(|| invalid(&format!("'{code}' is not a currency")))
            };
            let (from_exp, to_exp) = (exponent(from)?, exponent(to)?);
            let minor =
                parse_amount(amount, from_exp).map_err(|_| invalid("amount is an exact amount of the currency"))?;
            let rows = core_metadata::money::load_rates(tx)
                .await
                .map_err(|_| FlowError::new(errors::TASK_FAILED, "the rates could not be read"))?;
            let view = self
                .settings
                .tenant(tx.tenant())
                .await
                .map_err(|_| FlowError::new(errors::TASK_FAILED, "the settings could not be read"))?;
            let default: Option<String> = view.get::<Option<String>>(DEFAULT_SOURCE).ok().flatten();
            let done = core_formula::convert_amount(
                minor,
                (from, from_exp),
                (to, to_exp),
                &rows,
                as_of,
                source,
                default.as_deref(),
                mode,
            )
            .map_err(|error| match error {
                ConvertError::Rate(RateError::NotFound) => {
                    FlowError::new(RATE_NOT_FOUND, "no exchange rate is valid for that day")
                }
                ConvertError::Rate(RateError::SourceRequired) => {
                    FlowError::new(SOURCE_REQUIRED, "no exchange-rate source was named")
                }
                ConvertError::Mode => invalid("mode is one of HALF_EVEN, HALF_UP, HALF_DOWN, UP, DOWN, CEILING, FLOOR"),
                ConvertError::Overflow => invalid("the converted amount is out of range"),
            })?;
            Ok(StepAnswer {
                output: json!({
                    "amount": {"amount": format_amount(done.minor, done.exponent), "currency": to},
                    "base": from,
                    "quote": to,
                    "rate": done.rate,
                    "inverse": done.inverse,
                    "rateSource": done.source,
                    "rateDate": done.rate_date,
                }),
                pending: Vec::new(),
            })
        }
        .boxed()
    }
}
