//! The `wasm.render.*` settings (kn-dev spec p6/12 C21, C39): core's package defines them with
//! their defaults, ranges and scopes. Each reader falls back to the seeded default when a value
//! cannot be read, so a missing row never lifts a bound, and `core-wasm` clamps every value to its
//! hard cap (`caps::RENDER_*`) whatever a row says.
//!
//! [`DEFINITIONS`] is the table the definitions are checked against
//! (`kn_core::tests::render_settings_match_their_caps`): key, minimum, hard cap, default.

use core_wasm::{RenderSettings, caps};
use kn_settings::View;

/// `wasm.render.fuel`.
pub const FUEL: &str = "wasm.render.fuel";
/// `wasm.render.memory-mib`.
pub const MEMORY_MIB: &str = "wasm.render.memory-mib";
/// `wasm.render.deadline-ms`.
pub const DEADLINE_MS: &str = "wasm.render.deadline-ms";
/// `wasm.render.max-input-bytes`.
pub const MAX_INPUT_BYTES: &str = "wasm.render.max-input-bytes";
/// `wasm.render.max-output-bytes`.
pub const MAX_OUTPUT_BYTES: &str = "wasm.render.max-output-bytes";

/// One definition: key, schema minimum, schema maximum (the hard cap), seeded default. Every one
/// is platform and tier scope, `admin` exposure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Definition {
    /// The key.
    pub key: &'static str,
    /// The schema minimum: the cap's floor.
    pub minimum: u64,
    /// The schema maximum: the hard cap.
    pub maximum: u64,
    /// The seeded default, from the spike (C39).
    pub default: u64,
}

const fn definition(key: &'static str, (minimum, maximum): (u64, u64), default: u64) -> Definition {
    Definition {
        key,
        minimum,
        maximum,
        default,
    }
}

/// The five `wasm.render.*` definitions.
pub const DEFINITIONS: [Definition; 5] = [
    definition(FUEL, caps::RENDER_FUEL, 80_000_000_000),
    definition(MEMORY_MIB, caps::RENDER_MEMORY_MIB, 384),
    definition(DEADLINE_MS, caps::RENDER_DEADLINE_MS, 10_000),
    definition(MAX_INPUT_BYTES, caps::RENDER_INPUT_BYTES, 16_777_216),
    definition(MAX_OUTPUT_BYTES, caps::RENDER_OUTPUT_BYTES, 33_554_432),
];

fn value(view: &View, key: &str) -> u64 {
    let Some(definition) = DEFINITIONS.iter().find(|d| d.key == key) else {
        return 0;
    };
    view.u64_or(key, definition.default)
        .clamp(definition.minimum, definition.maximum)
}

/// A tenant's render settings.
#[must_use]
pub fn render(view: &View) -> RenderSettings {
    RenderSettings {
        fuel: value(view, FUEL),
        memory_mib: value(view, MEMORY_MIB),
        deadline_ms: value(view, DEADLINE_MS),
        max_input_bytes: value(view, MAX_INPUT_BYTES),
        max_output_bytes: value(view, MAX_OUTPUT_BYTES),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The seeded defaults are core-wasm's.
    #[test]
    fn the_defaults_are_the_sandboxs() {
        let defaults = RenderSettings::default();
        let table: Vec<u64> = DEFINITIONS.iter().map(|d| d.default).collect();
        assert_eq!(
            table,
            [
                defaults.fuel,
                defaults.memory_mib,
                defaults.deadline_ms,
                defaults.max_input_bytes,
                defaults.max_output_bytes
            ]
        );
    }
}
