//! The renderer's build tool (kn-dev spec p6/12 C17, C18): the component encoder and the
//! zero-import check.

use anyhow::{Context as _, bail};

/// The component of the renderer's core module. It refuses a module or a component that lists
/// any import: the world `kn:render/renderer` has none, and kn-core instantiates the renderer
/// through an empty linker.
pub fn componentize(module: &[u8]) -> anyhow::Result<Vec<u8>> {
    let module_imports = core_imports(module)?;
    if !module_imports.is_empty() {
        bail!("the renderer's core module imports {module_imports:?}; it must import nothing");
    }
    let component = wit_component::ComponentEncoder::default()
        .validate(true)
        .module(module)
        .context("reading the module's component type")?
        .encode()
        .context("encoding the component")?;
    let imports = component_imports(&component)?;
    if !imports.is_empty() {
        bail!("the renderer's component imports {imports:?}; it must import nothing");
    }
    Ok(component)
}

/// The imports of a core module.
pub fn core_imports(module: &[u8]) -> anyhow::Result<Vec<String>> {
    let mut imports = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(module) {
        if let wasmparser::Payload::ImportSection(section) = payload? {
            for import in section.into_imports() {
                let import = import?;
                imports.push(format!("{}::{}", import.module, import.name));
            }
        }
    }
    Ok(imports)
}

/// The top-level imports of a component that a host must define: every import but a type
/// equal to one the component itself defines (`(import "request" (type (eq …)))`, how the
/// component model names the world's own records and variants). Such an import carries nothing
/// from the host; a function, an instance, a module, a component, a value or a resource type does.
pub fn component_imports(component: &[u8]) -> anyhow::Result<Vec<String>> {
    let mut imports = Vec::new();
    let mut depth = 0usize;
    for payload in wasmparser::Parser::new(0).parse_all(component) {
        match payload? {
            wasmparser::Payload::ModuleSection { .. } | wasmparser::Payload::ComponentSection { .. } => depth += 1,
            wasmparser::Payload::End(_) => depth = depth.saturating_sub(1),
            wasmparser::Payload::ComponentImportSection(section) if depth == 0 => {
                for import in section {
                    let import = import?;
                    if !matches!(
                        import.ty,
                        wasmparser::ComponentTypeRef::Type(wasmparser::TypeBounds::Eq(_))
                    ) {
                        imports.push(import.name.name.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(imports)
}
