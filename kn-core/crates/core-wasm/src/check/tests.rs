#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::Value;

use super::*;

const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/wit/vectors");

fn vector(file: &str) -> Vec<u8> {
    std::fs::read(format!("{VECTORS}/{file}")).unwrap()
}

fn code_of(result: &Result<Checked, Refusal>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(refusal) => refusal.code.as_str(),
    }
}

/// Spec p4/11 §6 (Install checks): every kn-protocol `wit/vectors/` case gives its expected code.
#[test]
fn vectors() {
    let index: Value = serde_json::from_slice(&vector("vectors.json")).unwrap();
    let vectors = index["vectors"].as_array().unwrap();
    assert!(vectors.len() >= 12);
    for v in vectors {
        let name = v["name"].as_str().unwrap();
        // A bundle's last check is the engine's compile; no bundle here reaches it.
        let kind = if v["declared"]["type"] == "javascript" {
            Kind::Javascript
        } else {
            Kind::Component
        };
        let declared = Declared {
            world: v["declared"]["world"].as_str().unwrap(),
            kind,
            caps: StaticCaps::default(),
        };
        let result = check(&vector(v["file"].as_str().unwrap()), &declared);
        assert_eq!(code_of(&result), v["expect"].as_str().unwrap(), "{name}: {result:?}");
        if let Some(detail) = v["detail"].as_str() {
            assert!(result.unwrap_err().detail.contains(detail), "{name}");
        }
    }
    for expect in [
        "ok",
        "WASM_COMPONENT_INVALID",
        "WASM_WORLD_UNSUPPORTED",
        "WASM_WORLD_MISMATCH",
        "WASM_IMPORT_NOT_ALLOWED",
    ] {
        assert!(
            vectors.iter().any(|v| v["expect"] == expect),
            "a vector expects {expect}"
        );
    }
}

#[test]
fn refuses_sockets_and_http() {
    for (file, import) in [
        ("wasi-sockets.wasm", "wasi:sockets/tcp-create-socket@0.2.0"),
        ("wasi-http.wasm", "wasi:http/outgoing-handler@0.2.0"),
    ] {
        let refusal = check(&vector(file), &Declared::component(WORLDS[0])).unwrap_err();
        assert_eq!(refusal.code, Code::ImportNotAllowed);
        assert_eq!(refusal.detail, format!("imports '{import}'"));
    }
    for name in [
        "wasi:sockets/tcp@0.2.0",
        "wasi:sockets/ip-name-lookup@0.2.3",
        "wasi:http/types@0.2.0",
        "wasi:cli/run@0.2.0",
        "acme:host/thing@1.0.0",
    ] {
        assert!(!import_allowed(name), "{name}");
    }
}

#[test]
fn allowed_imports_follow_their_versions() {
    for name in [
        "kn:extension/log@1.0.0",
        "wasi:io/streams@0.2.0",
        "wasi:clocks/wall-clock@0.2.12",
        "wasi:filesystem/preopens@0.2.6",
    ] {
        assert!(import_allowed(name), "{name}");
    }
    // A patch past the host's, another minor, a later kn minor, a missing or odd version.
    for name in [
        "wasi:io/streams@0.2.13",
        "wasi:io/streams@0.3.0",
        "kn:extension/log@1.1.0",
        "kn:extension/log@2.0.0",
        "kn:extension/log",
        "wasi:io/streams@0.2",
        "wasi:io/streams@0.2.0-rc1",
    ] {
        assert!(!import_allowed(name), "{name}");
    }
}

#[test]
fn refuses_a_core_module() {
    let refusal = check(&vector("core-module.wasm"), &Declared::component(WORLDS[0])).unwrap_err();
    assert_eq!(refusal.code, Code::ComponentInvalid);
    assert_eq!(refusal.detail, "a core WebAssembly module, not a component");
    assert_eq!(
        check(b"", &Declared::component(WORLDS[0])).unwrap_err().code,
        Code::ComponentInvalid
    );
}

#[test]
fn refuses_an_unsupported_world() {
    let declared = Declared::component("kn:extension/write@1.1.0");
    assert_eq!(
        check(&vector("write.wasm"), &declared).unwrap_err().code,
        Code::WorldUnsupported
    );
    let declared = Declared {
        world: "kn:extension/write@2.0.0",
        kind: Kind::Javascript,
        caps: StaticCaps::default(),
    };
    assert_eq!(
        check(b"export function validate() { return [] }\n", &declared)
            .unwrap_err()
            .code,
        Code::WorldUnsupported
    );
}

fn component_of(wat: &str) -> Vec<u8> {
    wat::parse_str(wat).unwrap()
}

#[test]
fn refuses_past_the_pool_maxima() {
    // Two memories; a table that starts past the table cap; a memory that starts past a slot.
    let two = component_of("(component (core module (memory 1) (memory 1)))");
    let refusal = check(&two, &Declared::component(WORLDS[0])).unwrap_err();
    assert_eq!(refusal.code, Code::ComponentInvalid);
    assert!(refusal.detail.contains("2 memories"), "{}", refusal.detail);

    let table = component_of("(component (core module (table 100001 funcref)))");
    assert!(
        check(&table, &Declared::component(WORLDS[0]))
            .unwrap_err()
            .detail
            .contains("table starts over 100000")
    );

    let memory = component_of("(component (core module (memory 8193)))");
    assert!(
        check(&memory, &Declared::component(WORLDS[0]))
            .unwrap_err()
            .detail
            .contains("memory starts over 512 MiB")
    );

    let instances: String = (0..33).map(|_| "(core instance (instantiate $m))").collect();
    let many = component_of(&format!("(component (core module $m) {instances})"));
    assert!(
        check(&many, &Declared::component(WORLDS[0]))
            .unwrap_err()
            .detail
            .contains("33 core instances")
    );
}

#[test]
fn static_caps_refuse_before_compile() {
    let code = component_of(
        "(component (core module
            (func (local i32 i32 i32) (drop (i32.const 1)))
            (func (drop (i32.const 1)) (drop (i32.const 2)) (drop (i32.const 3)) (drop (i32.const 4)))))",
    );
    let with = |caps: StaticCaps| {
        check(
            &code,
            &Declared {
                world: WORLDS[0],
                kind: Kind::Component,
                caps,
            },
        )
        .unwrap_err()
    };
    let roomy = StaticCaps::default();
    assert!(
        with(StaticCaps { functions: 1, ..roomy })
            .detail
            .contains("over 1 functions")
    );
    assert!(with(StaticCaps { locals: 2, ..roomy }).detail.contains("over 2 locals"));
    assert!(
        with(StaticCaps {
            function_bytes: 8,
            ..roomy
        })
        .detail
        .contains("a function is over 8 bytes")
    );
    assert!(
        with(StaticCaps {
            code_bytes: 10,
            ..roomy
        })
        .detail
        .contains("code is over 10 bytes")
    );
    for refusal in [
        with(StaticCaps { functions: 1, ..roomy }),
        with(StaticCaps {
            code_bytes: 10,
            ..roomy
        }),
    ] {
        assert_eq!(refusal.code, Code::ComponentInvalid);
    }
    // A setting past its hard cap is clamped to it.
    let clamped = StaticCaps {
        code_bytes: u64::MAX,
        functions: u64::MAX,
        function_bytes: u64::MAX,
        locals: u64::MAX,
    }
    .clamped();
    assert_eq!(
        (clamped.code_bytes, clamped.functions),
        (caps::CODE_BYTES, caps::FUNCTIONS)
    );
    assert_eq!(
        (clamped.function_bytes, clamped.locals),
        (caps::FUNCTION_BYTES, caps::LOCALS)
    );
}

/// A check costs a parse: this file never names the compiler. `Component::new` is the only way
/// into Cranelift, and only `compile.rs` calls it.
#[test]
fn a_component_check_never_compiles() {
    let source = include_str!("../check.rs");
    for word in ["wasmtime::", "Component::new", "Linker"] {
        assert!(!source.contains(word), "check.rs names {word}");
    }
    for (file, source) in [
        ("engine.rs", include_str!("../engine.rs")),
        ("call.rs", include_str!("../call.rs")),
        ("cache.rs", include_str!("../cache.rs")),
    ] {
        assert!(!source.contains("Component::new"), "{file} compiles");
    }
    assert_eq!(include_str!("../compile.rs").matches("Component::new(").count(), 1);
}

#[test]
fn the_vendored_wit_is_the_world() {
    let reference = reference();
    assert_eq!(
        reference.resolve.interfaces[reference.interface("hooks")]
            .functions
            .len(),
        2
    );
    assert_eq!(
        reference.resolve.interfaces[reference.interface("validators")]
            .functions
            .len(),
        1
    );
    assert_eq!(
        WIT.len(),
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/wit/kn-extension"))
            .unwrap()
            .count()
    );
}

#[test]
fn a_bundle_is_utf8_without_an_import_declaration() {
    assert_eq!(import_declaration("import x from './x.js'\n"), Some(1));
    assert_eq!(
        import_declaration("// import x\n/* import y */\nconst s = 'import z'\nimport { a } from 'a'\n"),
        Some(4)
    );
    assert_eq!(
        import_declaration(
            "export async function beforeSave(w) {\n  const m = await import('./x.js')\n  return import.meta\n}\n"
        ),
        None
    );
    assert_eq!(
        import_declaration("const t = `import ${1}`\nconst o = { import: 1 }\no.import\n"),
        None
    );
    let declared = Declared {
        world: WORLDS[0],
        kind: Kind::Javascript,
        caps: StaticCaps::default(),
    };
    assert_eq!(
        check(&[0xff, 0xfe], &declared).unwrap_err().detail,
        "a JavaScript bundle is UTF-8"
    );
}

#[test]
fn a_detail_is_capped_and_holds_no_control_character() {
    let refusal = refuse::<()>(Code::ComponentInvalid, "x".repeat(5000)).unwrap_err();
    assert_eq!(refusal.detail.chars().count(), caps::MESSAGE_CHARS);
    assert_eq!(printable("a\nb\u{1b}[31m"), "a?b?[31m");
}
