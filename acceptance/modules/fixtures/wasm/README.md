# acceptance/modules/fixtures/wasm/ — the wasm stub builds

The code that `tests/wasm-runtime.spec.ts` serves through the module fixture, fetches by URL and installs
(spec [p4/11](../../../../specs/p4/11-wasm-runtime.md) → The conformance stub). Slice p4/11's
implementer vendors these builds here, each beside a `<file>.sha256` holding its lower-case hex
SHA-256 and a line naming the repo tag that built it:

| File | Built from | What it does |
|---|---|---|
| `kn-extension-stub.wasm` | kn-sdk-rust `crates/kn-extension/stub` (`wasm32-wasip2`, reproducible) | a component implementing `kn:extension/write@1.0.0`; its hook and validator act on the written record's `name` |
| `stub.js` | kn-sdk-web `packages/extension/stub` (`kn-extension bundle`) | the same behaviors as a JavaScript bundle, plus `net` |
| `kn-extension-net.wasm` | kn-sdk-rust `crates/kn-extension/stub-net` | a component that imports `wasi:sockets`, so the install refuses it |

Vendored on 2026-11-13: the two components from kelta-io/kn-sdk-rust `v0.34.0` (its release
assets; `scripts/build-wasm-guests.sh` rebuilds them to the same bytes) and `stub.js` from
kelta-io/kn-sdk-web `7b72fbf` (`packages/extension/stub/stub.js`, committed there with its digest).
kn-protocol's `wit/vectors/` holds the same three files with their expected `check` result. To move
to a newer build, replace the file and both lines of its `.sha256`.
