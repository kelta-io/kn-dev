//! Writes kn-protocol `ui/icons/icon-names.json` (kn-dev spec p8/14 R3) as one name per line, so
//! the icon check embeds the names alone: the JSON's indentation and quotes would add half again
//! to every binary that links the check (kn-ui-core's WASM among them). It writes kn-protocol
//! `ui/units.json` (p8/14 R14, the `unit` kind's simple units) the same way.

use std::error::Error;
use std::path::PathBuf;
use std::{env, fs};

fn main() -> Result<(), Box<dyn Error>> {
    let source = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?)
        .join("../../../kn-protocol/ui/icons/icon-names.json")
        .canonicalize()?;
    println!("cargo:rerun-if-changed={}", source.display());
    let file: serde_json::Value = serde_json::from_slice(&fs::read(&source)?)?;
    let mut names: Vec<&str> = file
        .get("names")
        .and_then(serde_json::Value::as_array)
        .ok_or("icon-names.json has no names list")?
        .iter()
        .map(|name| name.as_str().ok_or("icon-names.json holds a name that is not a string"))
        .collect::<Result<_, _>>()?;
    names.sort_unstable();
    names.dedup();
    let out = PathBuf::from(env::var("OUT_DIR")?);
    fs::write(out.join("icon-names.txt"), names.join("\n"))?;
    let units = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?)
        .join("../../../kn-protocol/ui/units.json")
        .canonicalize()?;
    println!("cargo:rerun-if-changed={}", units.display());
    let file: serde_json::Value = serde_json::from_slice(&fs::read(&units)?)?;
    let mut units: Vec<&str> = file
        .get("units")
        .and_then(serde_json::Value::as_array)
        .ok_or("units.json has no units list")?
        .iter()
        .map(|unit| unit.as_str().ok_or("units.json holds a unit that is not a string"))
        .collect::<Result<_, _>>()?;
    units.sort_unstable();
    units.dedup();
    fs::write(out.join("units.txt"), units.join("\n"))?;
    Ok(())
}
