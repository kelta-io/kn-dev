//! `documents-render-host <core module> <component>`: makes the renderer's core module a
//! component and refuses one that lists any import.

use anyhow::Context as _;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        anyhow::bail!("usage: documents-render-host <core module> <component>");
    };
    let module = std::fs::read(&input).with_context(|| format!("reading {input}"))?;
    let component = documents_render_host::componentize(&module)?;
    std::fs::write(&output, component).with_context(|| format!("writing {output}"))?;
    Ok(())
}
