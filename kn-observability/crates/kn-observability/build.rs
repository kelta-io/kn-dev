//! Embeds the module version's UI bundle (kn-dev spec p5/17 C22, C26): `ui/ui-manifest.json` and
//! every asset it pins, read in place from kn-protocol `modules/kn-observability/ui/` through the
//! link `module` (spec ops/monorepo D6). The bundle's file names carry a content hash, so the
//! build writes one `include_bytes!` per file the manifest lists: a rebuilt bundle is a data
//! change, as `kn-core/crates/core-modules/build.rs` does for the module seed.

use std::error::Error;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::{env, fs};

/// A bundle path: segments of `[A-Za-z0-9._-]`, none `.` or `..` (kn-module's `pack` rule).
fn safe(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

fn main() -> Result<(), Box<dyn Error>> {
    let ui = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?)
        .join("module/ui")
        .canonicalize()?;
    let manifest_path = ui.join("ui-manifest.json");
    println!("cargo:rerun-if-changed={}", manifest_path.display());
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    let files = manifest
        .get("files")
        .and_then(serde_json::Value::as_object)
        .ok_or("ui/ui-manifest.json has no files")?;
    let mut out = String::new();
    writeln!(
        out,
        "/// The version's `ui/` files: the bundle manifest, then each asset it pins, by path."
    )?;
    writeln!(out, "pub const UI_FILES: &[(&str, &[u8])] = &[")?;
    writeln!(
        out,
        "    (\"ui/ui-manifest.json\", include_bytes!({:?})),",
        manifest_path.display().to_string()
    )?;
    for path in files.keys() {
        if !safe(path) {
            return Err(format!("ui/ui-manifest.json lists the unsafe path {path:?}").into());
        }
        let file = ui.join(path).canonicalize()?;
        if !file.starts_with(&ui) {
            return Err(format!("ui/{path} is outside ui/").into());
        }
        println!("cargo:rerun-if-changed={}", file.display());
        writeln!(
            out,
            "    (\"ui/{path}\", include_bytes!({:?})),",
            file.display().to_string()
        )?;
    }
    writeln!(out, "];")?;
    fs::write(PathBuf::from(env::var("OUT_DIR")?).join("ui_files.rs"), out)?;
    Ok(())
}
