//! The one sandbox in core (kn-dev spec p4/11, README design call 10): wasmtime with fuel, a
//! memory cap, an epoch deadline and a fresh instance from a pool for every call. **A security
//! path**: this crate runs untrusted code.
//!
//! It knows nothing of records, tenants' data or HTTP. It checks code ([`check`]), compiles it
//! once per process and digest ([`Sandbox::compile`], [`Cache`]), and runs one call under limits
//! ([`Sandbox::run`]). kn-core's `extensions` module supplies the write, the record reads
//! ([`Host`]) and the settings.
//!
//! What a guest gets:
//!
//! - **No ambient anything.** The linker links the allowed interfaces one by one
//!   ([`check::ALLOWED_IMPORTS`]): `kn:extension/log` and `records`, and the WASI interfaces a
//!   standard library needs, with no directory, no environment, no socket and no HTTP.
//! - **Frozen time.** The wall clock reads the write's instant; the monotonic clock reads 0 and a
//!   sleep returns at once. Randomness is the operating system's.
//! - **Limits it cannot move.** Fuel ends a runaway guest, the same way every time. The memory
//!   cap is the store's limiter. The deadline is the backstop, checked at every epoch tick and
//!   when a host read returns. Every host call burns fuel and counts.
//! - **Nothing of the last call.** A new `Store`, a new instance, and a pool slot whose memory is
//!   reset to the code's image.
//!
//! The per-component maxima of a pool slot are engine constants ([`caps`]): one linear memory of
//! at most 512 MiB, 8 tables of at most 100 000 elements, 32 core instances. `check` refuses a
//! component past them.
//!
//! Only wasmtime's safe API is used (`Component::new`, `Linker`, `InstancePre`, `Store`). Compiled
//! code is never serialized or deserialized.

pub mod cache;
mod calculate;
mod call;
pub mod caps;
pub mod check;
mod compile;
mod engine;
pub mod js;
mod limits;
mod linker;
pub mod render;
pub mod script;
mod shares;
mod state;
mod types;

pub use cache::{Cache, CacheLimits, Key, Miss};
pub use calculate::{CalculationVerdict, CalculatorCall, CalculatorReport};
pub use call::{Call, Entry};
pub use check::{Checked, Declared, Kind, Refusal, check};
pub use compile::{Calculator, CompileError, Compiled, Digest, sha256};
pub use engine::{Bootstrap, Epoch, Sandbox, StartError, settings};
pub use limits::{Limits, Requested, Settings, Share, StaticCaps};
pub use render::{
    RenderCall, RenderFailure, RenderKind, RenderLimits, RenderReport, RenderSettings, RenderShare, Renderer,
};
pub use script::{ScriptCall, ScriptFailure, ScriptRefusal, ScriptReport, ScriptSettings, Scripts, Thrown};
pub use shares::{Clock, SystemClock};
pub use state::{Host, NoReads};
pub use types::{Caller, CallerKind, Failure, Level, LogLine, Operation, Problem, ReadError, Report, Verdict, Write};

#[cfg(test)]
mod tests;
