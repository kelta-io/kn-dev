//! The `script` interface (kn-dev spec p8/42): a flow's script step. Its module has a default
//! export, a function of one JSON value that returns one.
//!
//! - [`run`] takes `kn` out of the globals before the module is evaluated: a script computes on
//!   its argument and nothing else. `console` stays.
//! - The result is `JSON.stringify` of what the function returns, a promise awaited first;
//!   nothing returned is `null`.
//! - A thrown value is its name, its message and its place in the source. All three may be the
//!   script's own lies (a getter, a proxy, a written `stack`): they are text for the script's
//!   author, and reading them never fails the call another way.

use rquickjs::convert::Coerced;
use rquickjs::{Context, Ctx, Module, Value};

use crate::bindings::exports::kn::extension::script::{Place, ScriptError, Thrown};
use crate::{binding, compile};

/// The name a script is compiled under: what its stack traces show.
const SCRIPT: &str = "script.js";
/// The characters kept of an error's name and of its message.
const TEXT_CHARS: usize = 1000;

pub(crate) fn compile(context: &Context, source: &str) -> Result<Vec<u8>, ScriptError> {
    context.with(|ctx| {
        let bytecode =
            compile::bytecode(&ctx, SCRIPT, source).map_err(|error| ScriptError::Syntax(thrown(&ctx, error)))?;
        match compile::exported_of(&ctx, &bytecode, "default") {
            Ok(true) => Ok(bytecode),
            Ok(false) => Err(ScriptError::NoDefaultExport),
            Err(why) => Err(ScriptError::Syntax(plain_error(&why))),
        }
    })
}

pub(crate) fn run(context: &Context, code: Vec<u8>, input: &str) -> Result<String, ScriptError> {
    // QuickJS reads the bytecode in place, and the context is never freed: neither is the code.
    let code: &'static [u8] = Box::leak(code.into_boxed_slice());
    context.with(|ctx| {
        let exception = |error| ScriptError::Exception(thrown(&ctx, error));
        ctx.globals().remove("kn").map_err(exception)?;
        let input: Value<'_> = ctx.json_parse(input).map_err(exception)?;
        let (module, loaded) = compile::load(&ctx, code).and_then(Module::eval).map_err(exception)?;
        match loaded.finish::<Value<'_>>() {
            Ok(_) => {}
            Err(rquickjs::Error::WouldBlock) => {
                return Err(ScriptError::InvalidResult(
                    "the script does not finish loading: its top-level await never settles".to_owned(),
                ));
            }
            Err(error) => return Err(exception(error)),
        }
        let default: Value<'_> = module
            .namespace()
            .and_then(|exports| exports.get("default"))
            .map_err(exception)?;
        let Some(function) = default.as_function() else {
            return Err(ScriptError::Exception(Thrown {
                name: "TypeError".to_owned(),
                message: "the default export is not a function".to_owned(),
                at: None,
            }));
        };
        let returned: Value<'_> = function.call((input,)).map_err(exception)?;
        let returned = match binding::settled(returned) {
            Ok(returned) => returned,
            Err(rquickjs::Error::WouldBlock) => {
                return Err(ScriptError::InvalidResult(
                    "the function returned a promise that never settles".to_owned(),
                ));
            }
            Err(error) => return Err(exception(error)),
        };
        if returned.is_undefined() {
            return Ok("null".to_owned());
        }
        let what = binding::kind(&returned);
        match ctx.json_stringify(returned) {
            Ok(Some(json)) => json.to_string().map_err(exception),
            Ok(None) => Err(ScriptError::InvalidResult(format!(
                "the function returned {what}, which has no JSON form"
            ))),
            Err(error) => {
                let Thrown { name, message, .. } = thrown(&ctx, error);
                Err(ScriptError::InvalidResult(format!(
                    "the function returned {what} with no JSON form: {name}: {message}"
                )))
            }
        }
    })
}

fn cut(text: String) -> String {
    match text.char_indices().nth(TEXT_CHARS) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

fn plain_error(message: &str) -> Thrown {
    Thrown {
        name: "Error".to_owned(),
        message: cut(message.to_owned()),
        at: None,
    }
}

/// What was thrown. Nothing here fails: a part that cannot be read is its default.
fn thrown(ctx: &Ctx<'_>, error: rquickjs::Error) -> Thrown {
    if !error.is_exception() {
        return plain_error(&error.to_string());
    }
    let value = ctx.catch();
    let text = |value: Option<Value<'_>>| {
        value
            .as_ref()
            .and_then(Value::as_string)
            .and_then(|s| s.to_string().ok())
    };
    let Some(object) = value.as_object() else {
        // A thrown string, number, `null`: its text is the message.
        let message = value.get::<Coerced<String>>().map(|text| text.0);
        return plain_error(&message.unwrap_or_else(|_| caught(ctx)));
    };
    let member = |key: &str| text(object.get::<_, Value<'_>>(key).map_err(|_| caught(ctx)).ok());
    Thrown {
        name: member("name")
            .filter(|name| !name.is_empty())
            .map_or_else(|| "Error".to_owned(), cut),
        message: member("message").map_or_else(String::new, cut),
        at: if value.is_error() {
            member("stack").as_deref().and_then(place)
        } else {
            None
        },
    }
}

/// Drops the exception that reading a thrown value raised.
fn caught(ctx: &Ctx<'_>) -> String {
    drop(ctx.catch());
    String::new()
}

/// The first frame of `stack` that is in the script: `    at name (script.js:3:21)`, or
/// `    at script.js:3:21` for a syntax error.
fn place(stack: &str) -> Option<Place> {
    stack.lines().find_map(|frame| {
        let frame = frame.trim();
        let frame = frame.strip_suffix(')').unwrap_or(frame);
        let (rest, column) = frame.rsplit_once(':')?;
        let (file, line) = rest.rsplit_once(':')?;
        let at = Place {
            line: line.parse().ok()?,
            column: column.parse().ok()?,
        };
        (file.ends_with(SCRIPT) && at.line > 0 && at.column > 0).then_some(at)
    })
}
