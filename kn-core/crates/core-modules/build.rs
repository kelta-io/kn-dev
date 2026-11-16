//! Embeds the distribution's module seed (spec p4/01 C21): `metadata/modules/index.json` lists the
//! module ids in apply order, and each module's `kn-module.json` and `kn-package.json` are read in
//! place from kn-protocol's `modules/<id>/`, through the link `kn-core/modules` (kn-dev spec
//! ops/monorepo D6). The build writes one `include_bytes!` per file, so adding a distribution module
//! is a data change.

use std::error::Error;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::{env, fs};

fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && id.len() <= 63
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn main() -> Result<(), Box<dyn Error>> {
    let area = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../..");
    let index_path = area.join("metadata/modules/index.json").canonicalize()?;
    let modules = area.join("modules").canonicalize()?;
    println!("cargo:rerun-if-changed={}", index_path.display());
    let index: serde_json::Value = serde_json::from_slice(&fs::read(&index_path)?)?;
    let ids = index
        .get("modules")
        .and_then(serde_json::Value::as_array)
        .ok_or("metadata/modules/index.json has no modules list")?;
    let mut out = String::new();
    writeln!(out, "/// `metadata/modules/index.json`.")?;
    writeln!(
        out,
        "pub(crate) const INDEX: &[u8] = include_bytes!({:?});",
        index_path.display().to_string()
    )?;
    writeln!(
        out,
        "/// Each seeded module: (id, `kn-module.json`, `kn-package.json`), in index order."
    )?;
    writeln!(out, "pub(crate) const FILES: &[(&str, &[u8], &[u8])] = &[")?;
    for id in ids {
        let id = id.as_str().ok_or("a module id in index.json is not a string")?;
        if !valid_id(id) {
            return Err(format!("metadata/modules/index.json: {id:?} is not a module id").into());
        }
        let manifest = modules.join(id).join("kn-module.json");
        let package = modules.join(id).join("kn-package.json");
        for file in [&manifest, &package] {
            if !file.is_file() {
                return Err(format!("kn-protocol/modules/{id}: {} is missing", file.display()).into());
            }
            println!("cargo:rerun-if-changed={}", file.display());
        }
        writeln!(
            out,
            "    ({id:?}, include_bytes!({:?}), include_bytes!({:?})),",
            manifest.display().to_string(),
            package.display().to_string()
        )?;
    }
    writeln!(out, "];")?;
    fs::write(PathBuf::from(env::var("OUT_DIR")?).join("seed.rs"), out)?;
    Ok(())
}
