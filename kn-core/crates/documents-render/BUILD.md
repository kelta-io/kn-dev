# Building `kn-render.wasm`

kn-core vendors the built renderer and runs every tenant's document templates on it (kn-dev spec
p6/12 C17). So the binary must be provably this source: **one commit gives one `sha256`, on any
Linux x86-64 machine, in any directory.** Another build machine gives other bytes (a Mac's compiler
lays the same code out differently), so vendor from Linux, or take the `renderer` artifact that CI's
`Wasm renderer` job keeps even when its digest step fails. This file pins every input of that build. Change an input here, in
`kn-core/scripts/build-renderer.sh` and in the lock file together, and commit the new digest.

```bash
kn-core/scripts/build-renderer.sh build    # target/wasm-guests/kn-render.wasm and .wasm.sha256
kn-core/scripts/build-renderer.sh vendor   # and copies both into core-documents/engine/
```

The digest of the renderer this commit builds is [`kn-render.wasm.sha256`](kn-render.wasm.sha256).
CI's `Wasm renderer` job builds it twice, in two directories, and fails unless both builds give that
digest; its `Guards` job fails unless the vendored `kn-core/crates/core-documents/engine/kn-render.wasm`
is that build.

## Inputs

| Input | Pin | Where |
|---|---|---|
| Rust toolchain | 1.99.1, target `wasm32-unknown-unknown` (the renderer) and the build machine's (the build tool) | `rust-toolchain.toml` at the repo root |
| Crates | every version and checksum | [`Cargo.lock`](Cargo.lock), built `--locked` |
| Typst | `typst`, `typst-layout`, `typst-pdf`, `typst-render` 0.15.1, default features | `Cargo.toml`, exact |
| The PDF reader | `hayro-syntax` 0.7.2, the version Typst draws a PDF page with (spec p6/17) | `Cargo.toml`, exact |
| The formatter | [`crates/kn-value-format`](../kn-value-format), feature `icu`, at the same commit: the one server formatter (kn-dev spec p8/45 R19) | `Cargo.toml`, by path |
| ICU4X | `icu` 2.4.0 and `icu_experimental` 0.7.0 (currency and percent), `compiled_data` only; `fixed_decimal` 0.7.3 | `Cargo.toml`, exact |
| wit-bindgen | 0.57.1, `macros` and `realloc` only | `Cargo.toml`, exact |
| The WIT | kn-protocol's `wit/kn-render/` at the same commit | read through the link `wit` |
| Component encoder | `wit-component` 0.261.0, a library of the build tool `host/` | `Cargo.lock` |
| Release profile | `opt-level = 3`, `lto = true`, `codegen-units = 1`, `strip = "debuginfo"`, `panic = "abort"` | `Cargo.toml` |

No tool is installed with `cargo install`: the encoder is a crate of the build tool, pinned by the
same lock file as the renderer.

## Steps

`kn-core/scripts/build-renderer.sh build` runs exactly these:

1. **Compile** the crate for `wasm32-unknown-unknown`, a core module, with every machine path
   remapped (`--remap-path-prefix` for the checkout, cargo's home, rustup's home and the build
   directory):

   ```bash
   cargo +1.99.1 build --release --locked -p documents-render --target wasm32-unknown-unknown
   ```

   `wasm32-unknown-unknown` has no WASI: the standard library's file system, clock, randomness
   and environment are stubs that fail, so no crate of the graph can reach the host even by
   accident.

2. **Make it a component** (`host/`, `documents_render_host::componentize`): `wit-component`'s
   encoder, with no adapter. It refuses a core module with any import, and a component with any
   import.

## What the component imports

Nothing. The world `kn:render/renderer@1.4.0` exports `render`, `render-form`, `render-report` and `inspect`, and imports no
interface: no WASI, no host function (C18). kn-core instantiates it through an empty linker, so an
import would fail the instantiation, and asserts at startup that the component's type lists none.

The crates that could want a clock, randomness or a file:

| Want | How the build keeps it out |
|---|---|
| A clock | No `std::time` use: Typst's `today` is the `World`'s, from the request's `now`; the PDF's creation date is the request's `now` (`typst_pdf::PdfOptions::timestamp`). `typst-timing` on `wasm32` without its `wasm` feature has no timer. |
| Randomness | No `getrandom` in the graph (`cargo tree --target wasm32-unknown-unknown -i getrandom` prints nothing). `rand` 0.8 is there for Typst's `lorem` (`lipsum`), seeded and without an OS source. |
| A file, a package | The `World` serves the generated main file, `/assets/<key>` of the request (PNG or JPEG bytes only), a form request's source PDF and the request's fonts; every other file and every package is an error. Typst's `typst-kit` (the downloader and the system fonts) is not a dependency. |
| Embedded fonts | `typst-assets`' `fonts` feature is off: the only fonts are the request's (C20). |
| Plugins | `typst-library` 0.15.1 depends on `wasmi` unconditionally, so it is in the build. It is unreachable: a plugin needs a `.wasm` file, the `World` serves no file but sniffed PNG and JPEG assets and a form's source PDF, and the compiler writes no `plugin` call (`world::tests::only_png_and_jpeg_are_images`, `compile::tests::no_input_text_reaches_source`). Removing it would need a Typst fork. |

## The component's shape

Measured at the spike (kn-core `docs/documents.md` → Spike): one memory (170 pages to start),
one table (11 082 elements), one core instance; within kn-core's per-instance maxima
(`core_wasm::caps`). The build tool's test `the_renderer_fits_the_pool_maxima_and_renders` holds it
in a pool configured with those maxima.

## Checking a build by hand

```bash
kn-core/scripts/build-renderer.sh build --out /tmp/a
KN_RENDER_WORK=/tmp/b-work kn-core/scripts/build-renderer.sh build --out /tmp/b
cmp /tmp/a/kn-render.wasm /tmp/b/kn-render.wasm
diff /tmp/a/kn-render.wasm.sha256 kn-core/crates/documents-render/kn-render.wasm.sha256
kn-core/scripts/build-renderer.sh test --out /tmp/a
```

## Upgrading an input

A new Typst, ICU4X, wit-bindgen, encoder or toolchain changes the digest. In one PR: change the
pin (the table above, `Cargo.toml` or `cargo update -p <crate> --precise <version>`), run
`kn-core/scripts/build-renderer.sh vendor`, run the tests, and commit the new digest and the
vendored copy. Raise the crate's version (stored on every document with the digest, C7), and say in
the release note that fuel use and layout may have moved: a document already issued keeps its PDF.
