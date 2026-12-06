//! Writes kn-protocol `ui/icons/icon-names.json` (kn-dev spec p8/14 R3) as one name per line, so
//! the icon check embeds the names alone: the JSON's indentation and quotes would add half again
//! to every binary that links the check (kn-ui-core's WASM among them).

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
    let out = PathBuf::from(env::var("OUT_DIR")?).join("icon-names.txt");
    fs::write(out, names.join("\n"))?;
    Ok(())
}
