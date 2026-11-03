# Formula WASM transport

This crate compiles the same `core-formula` engine as native Core. The SDK facade wraps its
JSON transport with opaque, version-bound, disposable handles. No AST, serialized bytecode,
custom function registration or builtin override input is exported.

`FormulaRuntime.selfTest()` is a callable diagnostic export, not a security-private API. It
accepts no input and runs the four fixed, embedded approved vector files in independent engine,
regex and legacy conformance caches. It cannot inspect or mutate caller handle registries.
The report contains only file/case pass counts and at most 32 diagnostics of 512 Unicode
characters each. Frozen contradictory expectations use the explicit approved override map.
Legacy AST/cache/host fixtures are internal fixed data, never caller extension inputs.

The package verification job must initialize a fresh module/runtime, run `selfTest()` and
ordinary public-facade vectors, then measure and browser-test that exact packaged artifact.
Do not strip or rebuild it after testing. Production UI imports/evaluations use only the
ordinary opaque SDK facade. The facade and WASM remain lazy and separate from the shell's
initial end-user JavaScript budget. Native tests do not prove the shipped WASM or browser CSP
boundary; those checks belong to the consumer package CI.

The SDK's ordinary evaluation path uses `evaluateObject` / `evaluateBooleanObject`. These
methods pass one data snapshot through the engine's lazy field reader: they inspect only own
data descriptors for fields the VM requests. They never call getters, inherited properties or
`toJSON`. Opaque JSON conversion uses explicit heap tasks, cycle checks and capacity checks
before string conversion/cloning. Accessors, unsupported JSON values and descriptor-operation
failures produce redacted type diagnostics. Unused invalid, cyclic or large values remain
unobserved. JSON-text methods remain available internally for fixed transport diagnostics.
