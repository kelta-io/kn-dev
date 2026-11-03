# Formula engine foundation

This crate implements the approved P2.16 formula language for native Core and the WASM
consumer. It is a pure engine: collection metadata, formula-check routing and record response
integration are separate increments. Adding this crate does not expose FORMULA fields yet.

The public API exposes `Engine`, opaque `CompiledFormula` handles, `FieldSchema`, `Limits`
and explicit `Environment` values. ASTs, instructions and host function registration are not
public. Missing untyped own fields become null. With a schema, fields are resolved by exact
name and numeric strings use the declared numeric type. All supplied arguments participate
in static validation and dependency extraction, including lazy and ignored arguments.

Numbers use a 96-bit coefficient and at most 28 decimal places. Division and ROUND resolve
midpoint ties away from zero. Results with more than fifteen significant digits cross the
JSON boundary as normalized decimal strings. The engine reads named zones directly from the
pinned `jiff-tzdb` bundle, never from the operating system. One explicit environment is shared
across batch evaluations, with its instant normalized to milliseconds before evaluation.

The parser, compiler and VM use explicit heap frames rather than recursive expression
traversal. Effective tenant limits bound source bytes, nesting, evaluation work and generated
text. Runtime diagnostics never interpolate record values.

The four original spike vector files remain unchanged in `vectors/`. Native conformance
runs every file, plus the existing Rust port of the Java test cases. The runner records the
approved P2.16 override of `ROUND(-2.5, 0)` from -2 to -3 explicitly, asserting the original
vector identity/expression/expectation first. The explicit approved TEXT(null)="null"
rule similarly supersedes the two frozen empty-string expectations. The approved decimal JSON boundary is applied
to numeric result expectations. Test-only legacy operations cover frozen AST/cache/host
vectors without exposing those operations from this crate. Additional tests exercise the
public typed boundary, precision, privacy, actual VM budgets and 512-level parser/compiler
nesting on the normal test thread stack.

WASM package conformance and browser CSP checks must validate the shipped artifact in their
own consumer increment; native results alone do not establish that evidence.

`FieldValues` is an immutable record-snapshot data seam for native computed dependencies and
browser own-property contexts. It performs no DB/RPC lookup and registers no language host
function. The VM calls it only for fields actually read. `ReadBudget` lets adapters reject
conversion/cloning before allocating; common typed conversion charges the same logical work
on both targets. Primitive numeric values consume one read operation regardless of their JSON
lexical spelling. A missing/null nonnullable schema field is a redacted type error, rather than
a successful null contradicting inferred nullability. Opaque JSON traversal uses an explicit
stack and a portable hard depth bound before cloning. Reader failures preserve LIMIT and
DEPENDENCY_ERROR; arbitrary source messages never cross the diagnostic boundary.

Canonical opaque-JSON text normalizes numeric lexical forms losslessly: `1`, `1.0` and `1e0`
all render as `1`. Keys are sorted and numeric coefficients are never routed through f64.
Very large exponents use normalized scientific notation without allocating exponent-sized
zero padding; long lexical inputs and generated text consume the shared budgets. This JSON
number normalization is separate from TEXT's plain normalized decimal scalar convention.
