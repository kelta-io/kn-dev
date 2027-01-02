# P8.42 — A JavaScript step in a flow: `script.run`

> **Status:** 🟡 Built (2027-01-01), PR in review. Q1–Q4 are built as recommended and Craig can still change
> them (§5). §9 says what the build decided where this spec left room.
> **Security slice:** it runs code a tenant's admin typed, in `core-wasm` (a listed path), and adds
> an export to the JavaScript engine (`kn-sdk-rust/crates/kn-js-engine`, `core-wasm/engine/`) and a
> tool to `core-flow-runs`. Every PR of it waits for Craig's review (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-sdk-rust/` (`kn-js-engine`),
> `kn-core/` (`core-wasm`, `core-flows`, `core-flow-runs`, `core-settings`, `extensions/`),
> `kn-shell/` (`mfe/setup`), `kn-mcp/` (docs), `acceptance/` · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` at `00540fe92`. Paths below start at
> `RI` = `kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration`.
> **Source checked:** kn-dev `main` at `5700f045f`, by reading. Nothing was built or run for this spec.

**Depends on:** p4/11 (the sandbox and its JavaScript engine), p3/02, p3/03, p3/13 (flows, runs,
the designer), p8/04 and p9/04 (operation tags). All are built.

**Why Phase 8, and number 42.** p3/README Q2 put scripts "right after Phase 4, on its wasm runtime".
Phase 4's list is closed and its gate has passed, so a slice added there would change a finished
gate. Phase 8 (Enhancements) runs in parallel with Phase 7 and has no order of its own, so this can
be built before the tenants that use script steps move. Phase 10 is record-keeping capabilities; a
general step is not one. 42 is the next free number.

Terms: a **script** is the JavaScript text in one flow step. The **state** is a flow's run state
`$` = `{input, trigger, run}` (p3/03 C2), plus what earlier steps added.

## 1. Scope

Inventory rows: `core.scripts.invoke-script-action`.

**The job.** An admin needs a small computation the flow language cannot say: total a list, reshape
a payload, build a text, pick by a rule with three conditions. They add a step, type JavaScript,
and later steps use what it returns. They write no module and install nothing.

**What people used the step for.** The reference runs the text of the step on the step's data and
keeps the value of the last expression (`RI/handlers/InvokeScriptActionHandler.java`). Its sandbox
has no network, no files, no host access and no way to read a record
(`RI/spi/graalvm/GraalVmScriptExecutor.java`). The other mode, naming a stored script by id, looks in
a table in memory that nothing fills, so it cannot have worked. **Every working script step today is
inline text that computes on its input.** That is this slice.

**The whole feature in one step:**

```json
"Total": {
  "type": "task",
  "tool": "script.run",
  "parameters": {
    "source": "export default function (state) {\n  const lines = state.input.lines;\n  return { total: lines.reduce((sum, line) => sum + line.amount, 0) };\n}\n",
    "input.$": "$"
  },
  "resultPath": "$.total",
  "next": "Decide"
}
```

Later steps read `$.total.total`. `state.input.lines` in the script is `$.input.lines` in a path.

**Gate suites moved:** none. New cases in `acceptance/automation/tests/script-step.spec.ts`
(`forSlice('p8/42')`).

### What is reused, and what is new

| Need | Reused |
|---|---|
| Where the code lives, its history, revert, export, Git, packages, sandboxes, copy between tenants | The flow definition (p3/02 C4). The script is one parameter of a task |
| Passing input, placing the result, retry, catch, timeout | The task state as it is (p3/02 C2, p3/03 C6, C8, C13) |
| Running code safely | `core-wasm`: a fresh instance per call, fuel, memory cap, deadline, compile on the compile pool, the compiled cache (p4/11) |
| A call of JSON text in, JSON text out, with no host reads | `Sandbox::calculate`'s shape (p10/06 R3, R18) |
| Waiting for a free place without spending an attempt | `ToolAnswer::Deferred` (p10/12 R24) |
| Save errors at the right step in the designer | `FLOW_PARAMETERS_INVALID` with a pointer (p3/02 C3, p3/13 C11) |
| A trial that stores nothing | The shape of `POST /api/decision-table-evaluations` (p10/05 R31) |
| A custom form for one tool | `flow-tools.configEditor` (p3/02 C10), which no tool uses yet |
| Writing one from an agent or the CLI | The `flows` config type through config plans (p5/15) |

| New | Why nothing existing does it |
|---|---|
| One engine interface, `script` (R9) | The engine exports only `compile`, `before-save`, `before-delete` and `validate`. Each call takes a record write and turns the answer into a verdict, and `compile` refuses a bundle that exports none of the three |
| `x-kn-literal` on a tool's input property (R3) | Any parameter may be read from the run today. Code must not be |
| The `wasm.script.*` settings and a share of their own (R13, R14) | Scripts must not use up the places and the fuel a user's save needs for its write hooks |

## 2. Rules

There is no reference behavior to keep except the job itself, so each rule is this design's; the
last column names what it follows.

### A. The step

| # | Rule | From |
|---|---|---|
| R1 | `script.run` is a `flow-tools` entry of kind `core`, category `scripts`, usable from every trigger type. Its parameters are `source` and `input`, both required; any other member is refused (`script.run.v1.schema.json`). | p3/02 C10 |
| R2 | `source` is one ECMAScript module, self-contained, with a **default export**: a function, or an async function, of one argument. Functions and constants beside it are allowed. An `import` is refused. | p4/11 (JavaScript) |
| R3 | `source` is always written in the flow. `source.$`, or a path anywhere above it, is refused at save. A tool's input property marked `x-kn-literal: true` has this rule; `source` is the first. | `422 FLOW_PARAMETERS_INVALID`, constraint `literalOnly` |
| R4 | `source` is at most `wasm.script.max-source-bytes` of UTF-8 (default 32 KiB). It also counts toward `flows.definition.max-bytes` (256 KiB). | p3/02 C12 |
| R5 | The function gets `input` as the step resolved it: a JSON value, paths at any depth already replaced. Nothing is added to it, so what a script can see is written in the flow. `"input.$": "$"` passes the whole state. | p3/02 C2 |
| R6 | The step's result is the returned value as `JSON.stringify` writes it. A promise is awaited first. Nothing returned, or `undefined`, is `null`. A value with no JSON form (a function, a symbol, a `BigInt`, a cycle) and a promise that never settles are `Script.InvalidResult`. `NaN` and `Infinity` become `null` and a `Date` its ISO text, as in any JavaScript. | p4/11 N24 |
| R7 | `resultSelector`, `resultPath`, `outputPath`, `retry`, `catch` and `timeoutSeconds` work as on any task. Without a `resultPath` the result replaces the state, as on any task; the designer always writes one (R26). | p3/03 C2 |

### B. What a script may do

| # | Rule | From |
|---|---|---|
| R8 | **It computes, and nothing else.** No record reads or writes, no network, no files, no secrets, no environment, no timers, no other module. `kn` is not defined, `fetch`, `require`, `setTimeout` and `Intl` are not either, and the host gives the call no reads (`NoReads`). It has standard JavaScript, `console`, `Date` (UTC) and `Math.random`. | the reference; p4/11 |
| R9 | The engine gains an interface `script` with `compile` and `run` (§7). `javascript` and the world's imports do not change. `run` removes `kn` from the globals before the module is evaluated. The engine's digest changes, so it is rebuilt and vendored as its `BUILD.md` says. | p4/11 (JavaScript) |
| R10 | Each call gets a fresh instance: nothing a script leaves in a global is there in the next call, of this run or another tenant's. | p4/11 |
| R11 | `script.run` is `idempotent: true`: it has no effects, so a step whose worker died runs again. A second run may give another value only through `Date` or `Math.random`. | p3/03 C4 |

**Why no record reads.** A flow already reads records with `record.query` and `record.aggregate`:
the read shows as its own step, runs as the run's actor and obeys their access. A script that reads
would need the same access rules inside the sandbox, a second place to audit, and a database
connection held while a script runs. It saves the author one step. See Q1.

### C. Running it

| # | Rule | From |
|---|---|---|
| R12 | The call runs outside the step's transaction, under the task's timeout (`timeoutSeconds` 15, at most 30). The bytecode comes from the compiled cache, keyed by the source's digest and the engine's. A miss compiles on the compile pool. Bytecode is never stored: an engine upgrade compiles again. | p3/03 C8; p4/11 (Compilation) |
| R13 | **Limits per call**, each a setting with a hard cap in `core_wasm::caps`: fuel, memory and deadline (§7). Input and output are at most `flows.run.max-state-bytes`. Logs are `wasm.log.*`. Compiling takes `wasm.compile.fuel` and `wasm.compile.max-bytecode-bytes`, but does not count toward `wasm.compile.max-per-hour-per-tenant`: that protects against Cranelift compiles, and here it would stop an admin who saves often. | p4/11 (Limits) |
| R14 | **Scripts have their own share.** The pool gets `KN_SCRIPT_SLOTS` instances beside the write hooks', as renders have theirs (p6/12 C21). A tenant runs at most `wasm.script.max-concurrent-per-tenant` at once, and never more than half the slots, on its own fuel bucket. So a flow full of scripts cannot make a user's save answer `busy`, and one tenant cannot take every place. | p6/12 C21 |
| R15 | **No free place is not an error.** The step is deferred 1 to 3 s (random) and tries again. It holds no worker and spends no attempt. The run's own timeout bounds the wait. | p10/12 R24 |
| R16 | **Errors**, all catchable by name: `Script.Failed` (it threw, the default export is not a function, or the source no longer compiles), `Script.InvalidResult` (R6), `Script.LimitExceeded` (`cause` names which: `fuel`, `memory`, `stack`, `input` or `output`), `Script.Disabled` (R18) and `States.Timeout` (its deadline or the task's). No default retry: the same input fails the same way. | p3/03 C6 |
| R17 | `Script.Failed`'s `cause` is the error's name and message, then where: `TypeError: cannot read property 'amount' of undefined (line 3, column 21)`. At most 1000 characters; the message is cut first, never the place. A name or message that is not a string is read as `Error` and empty. | changes p3/03 C5, see C3 |
| R18 | **A switch.** `wasm.script.enabled` (default `true`; platform, tier and tenant). While `false`, every script step fails `Script.Disabled` and nothing runs. Flows still save, so a config apply does not depend on it. | p10/12 R22 |
| R19 | `console` lines go to the process's log as a module's do, with the tenant, run and step, and count toward `wasm.log.max-lines-per-minute-per-tenant`. They are not in the run. An error's text and place are in the run only, never in the process's log. | p4/11 |

### D. Checking and trying

| # | Rule | From |
|---|---|---|
| R20 | **Every save checks every script**, at any depth (branches, iterators), whoever writes: the designer, the API, a config plan or apply, a package, Git, a revert. `script.compile` runs in the sandbox; the script itself does not. A problem is `422 FLOW_PARAMETERS_INVALID` at `…/states/<name>/parameters/source`, with `meta.constraint` `scriptSyntax` (too complex to compile included), `scriptExport` or `maxBytes`. A save that leaves the definition as it was is not checked, so a flow can be renamed or switched off whatever a new engine thinks of its script. A syntax problem also has `meta.line` and `meta.column`, from 1, and the engine's text is the detail. Each distinct source compiles once per save. | p3/02 C3 |
| R21 | `POST /api/flow-script-evaluations` takes `source` and, optionally, `input`. It stores nothing. Without `input` it checks the source: `VALID`, or `FAILED` with `Script.Invalid`. With `input` it checks and runs it once, under the tenant's limits and share, and answers `SUCCEEDED` with `output`, or `FAILED` with `error`. | p10/05 R31 |
| R22 | A script that fails is a `201` with the error in it: the caller asked what happens. The answer has `line` and `column` when the engine knows them, the `console` lines and what the run used. `Cache-Control: no-store`. | p10/05 R31 |
| R23 | With no free place within `wasm.slot-wait-ms` it answers `503 SCRIPT_BUSY` with `Retry-After: 1`. A `source` over R4's size is `422 maxBytes` at `/data/attributes/source`; an `input` over the state's size is `422 maxBytes` at `/data/attributes/input`. | — |
| R24 | It needs `MANAGE_WORKFLOWS`, is `root-only` (`x-kn-tree`) like the flow it is for, and is an agent's tool of the read tier (`x-kn-agent`, toolset `checks`), since it changes nothing. | p8/04, p9/04 |

### E. In the designer

| # | Rule | From |
|---|---|---|
| R25 | The palette offers **Run JavaScript** under Scripts. The row's `configEditor` is `core.flows.script`. The designer draws the editor a literal table in its own chunk names for that key; an unknown key gets the generated form, as today. | p3/13 C8, see C4 |
| R26 | A new script step starts with a working script, `"input.$": "$"`, and a `resultPath` of `$.` and the step's name with a small first letter. All three are one undo step. | p3/13 C8 |
| R27 | The editor is a text field in the fixed-width font with line numbers. Tab leaves the field, as in every other. It offers no "from the run" switch (R3). `input` keeps its path field and suggestions. | p3/13 C20; Q3 |
| R28 | **Edit and try** opens a wide dialog: the script, a sample input (JSON), Run, and the result. The sample starts as an empty state (`{"input": {}, "trigger": {}, "run": {}}`) when `input.$` is `$`. Run calls R21 on the text as it stands, saved or not. It shows the output, or the error with a control that goes to its line (a limit of R16 in words), then the `console` lines. The browser never evaluates the script. | p3/13 D3 |
| R29 | The script is checked when the field loses focus or the dialog closes, by R21 without `input`. A problem shows at the field. It does not block the draft: Save decides (R20). | p3/13 D3 |
| R30 | On a run's page a script step shows like any step: its input, its output or its error, by the run's `stepLogging`. | p3/13 |

### F. Who, and the record of it

| # | Rule | From |
|---|---|---|
| R31 | **Writing** one needs `MANAGE_WORKFLOWS`, because it is writing a flow. **Running** one needs nothing of its own: whoever or whatever may start the flow starts its scripts. The script has no identity, since it reads nothing. | p3/02 R12; p3/03 C14 |
| R32 | **The audit record is the flow's.** Each save is a version with its author, time and diff, and that holds the script. Each run names the version it ran, and its steps show what went in and came out. A trial (R21) is not recorded: it reads and changes nothing. | p3/02 C4; p3/03 C4 |
| R33 | **Agents and the CLI** write one by writing the flow: `describe_config_type`, `plan_config` and `kelta approve`, or `kelta config plan` and `apply`. A plan runs R20, so a bad script is refused before a person is asked. An agent tries one with R21's generated tool. `kn-mcp/docs/agents/flows.md` gets a section: the function's shape, an example, what is not there, the error names. | p5/15, p8/17 |
| R34 | At a node below the root a script runs like any compute-only tool; it needs no node. | p9/06 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The script is a module with a default export, and returns its result. Today it is loose text whose last expression is the result. | yes | One JavaScript form on the platform (a module's write hooks are exports of a module too), no text glued around the author's code, so line numbers are right and the script can be tested outside Kelta. "The value of the last expression" surprises people: adding a line after it changes the result. |
| C2 | The function gets one argument the flow names, not `record`, `previousRecord`, `input` and `context`. The result is the value itself, not `{status, result, executionTimeMs}`. | yes | One state shape for every step (p3/03 C2); `$.record` and `$.trigger` hold the same facts. Fuel and time are metrics. |
| C3 | `Script.Failed`'s `cause` may hold what the author's error says. p3/03 C5 keeps values out of a `cause`. | yes | Without the message a failed script cannot be fixed. Runs are readable with `MANAGE_WORKFLOWS` only (p3/03 C15), beside the step's full input. The projection other readers get has no error (p3/12 C6). The docs say not to put personal data in an error. |
| C4 | `configEditor` names an entry of a literal table in the designer. p3/13 C8 wanted a catalog component with a placement `flow-parameters`. | no | That placement was never built, and a tenant cannot place such a component in a view, so a catalog entry would add a contract nobody uses. |
| C5 | The reserved `flow-tools` kind `script` is removed. | no | Nothing uses it. The step is a `core` tool, and a script used twice is a flow published as a tool (p3/02 C11), which gives it a name, a typed input and a version. |
| C6 | A limit ends a script by fuel, not only by time. Today: 30 s. | yes | p4/11. The same input gives the same result on a busy machine. |
| C7 | Each failure has a name a flow can catch. Today every one is the same plain failure. | yes | p3/03 C6 |

## 4. Not built

| What | Why | Evidence or next step |
|---|---|---|
| A script named by id | Never worked. A subflow tool does the job. | `GraalVmScriptExecutor`'s in-memory registry |
| Reading records in a script | R8, Q1 | `record.query` before the step |
| TypeScript, npm packages, `import` | The engine resolves no specifier (p4/11), and packages would need storage and review. Logic that big is a module. | p4/11 |
| Keeping `console` lines in the run | The trial shows them, and the step's input can be pasted into a trial. | Add if admins ask |
| A separate `.js` file per script in an exported config tree | The export writes long text as a file of its own only where a field is declared so (`x-kn-sidecar`), and a task's parameters are open JSON. Scripts export and apply correctly, as one JSON string. | A follow-up in `core-config-tree` if Git review needs it |
| Rewriting today's scripts automatically | A program cannot safely rewrite the last-expression rule (C1). The converter never guesses at a script; a person rewrites each one during the tenant's move. | p7/01 R8 |

**Found while reading, since fixed.** The designer wrote a catcher's error names under `errors`, where
the flow language wants `errorEquals`. [kelta-io/kn-dev#1327](https://github.com/kelta-io/kn-dev/pull/1327)
fixed it, so a catcher of a script's error can be added in the designer.

**The other script rows.** Changed as Q2 recommends.

| Row | Falls out for free? | Recommendation |
|---|---|---|
| `core.scripts.scripts` (stored scripts, run and logged on their own) | Yes: a flow with one script step is stored, versioned, run by hand or API and logged | Drop |
| `core.scripts.script-triggers` | Yes: a flow's triggers start its script | Drop |
| `core.scripts.record-scripts` (refuse or change a record before it is saved) | No: a flow runs after the save. Validation rules, `derive` and a module's write hooks cover it | Keep as `later`: the sandbox could run one, but it is a write gate and needs its own security review |

## 5. Open questions

All four are built as recommended (2027-01-01). Craig has not answered them: an answer that differs
changes this slice's PR.

**Q1. Is computing on the step's input enough to start with?** Recommended: **yes**. It covers
every working script step today. Reading records stays a step before the script. If that proves
clumsy, a later slice can add reads as the run's actor; nothing here has to change for it.

**Q2. Drop `core.scripts.scripts` and `core.scripts.script-triggers`, and leave
`core.scripts.record-scripts` for later?** Recommended: **yes**, for the reasons in §4. The inventory has
it so.

**Q3. Is a plain code field (fixed-width, line numbers, no colors) good enough at first?**
Recommended: **yes**. Colors and completion need an editor library, a new dependency in the setup
bundle with its own styles to clear with the page's security policy. The dialog's Run button finds
more mistakes than colors do. If you want colors from the start, I would add CodeMirror 6 in the same
slice, loaded only when a script is opened.

**Q4. May everyone who can edit flows write scripts?** Recommended: **yes**, `MANAGE_WORKFLOWS` and
no new permission. A flow can already delete records and call outside APIs, which is more than a
script can do. A separate permission would only matter if you want flow editors who may not write
code.

## 6. Test map

`script-step` is `acceptance/automation/tests/script-step.spec.ts`, black-box, written with this
spec and skipped until the slice is built. The other tests are the implementer's.

| Rule | Test | Where |
|---|---|---|
| R1, R5, R6, R7 | `script-step › a later step uses what the script returns`, `› the script sees only the input its step names` | black-box |
| R1, C5 | `core_flows::definition::tests::{script_run_row_equals_its_contract, the_script_kind_is_gone}`; `flow-contract.test.mjs › script.run takes a source and any input` | kn-core unit, kn-protocol |
| R2, R6 | `script-step › helpers, async functions and every JSON value work` | black-box |
| R2, R3, R20 | `script-step › a bad script is refused at save, at its place` (syntax, no default export, `import`, `source.$`, missing `input`, inside a parallel branch) | black-box |
| R3 | `core_flows::definition::tests::a_literal_property_refuses_a_path_at_any_depth` | kn-core unit |
| R4 | `core_flows::definition::tests::source_size_is_the_setting` | kn-core unit |
| R6, R16 | `script-step › a value with no JSON form is Script.InvalidResult` | black-box |
| R8 | `script-step › a script finds no network, records, timers or modules` | black-box |
| R8, R9 | `core_wasm::script::tests::{no_kn_global, reads_are_refused, vectors}`; the shared vectors in `kn-protocol/wit/vectors/script.json` | kn-core and kn-sdk-rust unit |
| R10 | `script-step › nothing stays between two calls` | black-box |
| R11 | `records_it::flow_runs::scripts::a_script_step_runs_again_after_a_crash` | kn-core DB |
| R12 | `core_wasm::script::tests::a_new_engine_digest_compiles_again`; `kn_core::script_tool::tests::runs_outside_the_transaction` | kn-core |
| R13, R16 | `script-step › an endless script stops and the flow can catch it` | black-box |
| R13 | `core_wasm::script::tests::{fuel, memory, stack, output, deadline, settings_cannot_pass_the_caps}`; `…::compiles_are_not_counted_per_hour` | kn-core unit |
| R14 | `core_wasm::script::tests::{scripts_never_take_a_write_slot, one_tenant_gets_half}` | kn-core unit |
| R15 | `records_it::flow_runs::scripts::a_busy_script_step_waits_without_an_attempt` | kn-core DB |
| R16, R17, C3, C7 | `script-step › a thrown error names itself and its line, and a catcher takes it` | black-box |
| R17 | `core_wasm::script::tests::{the_cause_keeps_its_place, hostile_error_objects}` | kn-core unit |
| R18 | `records_it::flow_runs::scripts::script_switch_off_fails_the_step_and_saves_the_flow` | kn-core DB |
| R19 | `kn_core::script_tool::tests::{console_lines_are_logged, error_text_is_not}` | kn-core unit |
| R20 | `authz_it::flow_scripts::every_writer_checks_scripts` (DB); `kn_core::scripts::tests::one_compile_per_source` | kn-core |
| R21, R22 | `script-step › a trial answers the output, the lines and what it used`, `› a trial reports an error as its answer`, `› a source is checked without running it`, `› a trial stores nothing to read back` | black-box |
| R23 | `kn_core::script_evaluations::tests::{busy, too_large}` | kn-core unit |
| R24, R31 | `script-step › a member can neither try nor save a script` | black-box |
| R24 | The route snapshot, `reports/tree-parity.md`, `reports/agent-parity.md` | kn-core, kn-protocol |
| R25–R27 | `script-step › an admin types a script, saves it and the flow uses it` | black-box, browser |
| R28, R29 | `script-step › the dialog tries an unsaved script and goes to the error` | black-box, browser |
| R25 | `flows/script.test.tsx › an unknown configEditor gets the generated form` | kn-shell |
| R26–R29 | the rest of `flows/script.test.tsx` | kn-shell |
| R30 | `flow-designer.spec.ts`, as it is (any step) | black-box |
| R32 | `script-step › each save keeps the script, and a revert brings it back` | black-box |
| R33 | `script-step › an agent can try a script` (skips unless kn-mcp is installed) | black-box |
| R33 | `authz_it::flow_scripts::a_bad_script_blocks_the_plan` | kn-core DB |
| R34 | `authz_it::flow_scripts::a_script_runs_at_a_node` | kn-core DB |
| C1, C2 | `script-step › a later step uses what the script returns` | black-box |
| C4 | R25's tests | — |
| C6 | R13's tests | — |

## 7. Contracts touched

**In this PR** (new files that nothing running reads):

- `kn-protocol/schemas/flows/tools/script.run.v1.schema.json`: the tool's input and output.
- `kn-protocol/schemas/core/flow-script-evaluation.v1.schema.json`: R21's request and answer.
- Their cases in `kn-protocol/scripts/flow-contract.test.mjs`.

**In the implementer's PR.** The files below are live: kn-core and kn-mcp build their routes, tools
and seeds from them, and a WIT change makes the committed engine stale. Changing them without the
code would offer a step that cannot run or turn `main` red.

- **`wit/kn-extension/script.wit`** (new; `js-engine.wit` gains `export script;`):

  ```wit
  package kn:extension@1.0.0;

  /// A flow's script step on kn's JavaScript engine (kn-dev spec p8/42), not for modules.
  interface script {
      record place { line: u32, column: u32 }

      record thrown { name: string, message: string, at: option<place> }

      variant script-error {
          /// Not one self-contained ES module, or a syntax error.
          syntax(thrown),
          /// The module has no default export.
          no-default-export,
          /// The script threw, or its default export is not a function.
          exception(thrown),
          /// It returned a value with no JSON form, or a promise that never settles.
          invalid-result(string),
      }

      /// Parses the source; runs none of it.
      compile: func(source: string) -> result<list<u8>, script-error>;
      /// Calls the default export with the JSON text `input`, and answers JSON text.
      run: func(code: list<u8>, input: string) -> result<string, script-error>;
  }
  ```

  The package stays `1.0.0`: `js-engine` is kn's own world, which no module builds on.
- **`kn-core/metadata/system/records/flow-tools.json`**: `key` `script.run`, `displayName`
  "Run JavaScript", `category` `scripts`, `kind` and `owner` `core`, the two schemas, `errors`
  `Script.Failed`, `Script.InvalidResult`, `Script.LimitExceeded`, `Script.Disabled`,
  `timeoutSeconds` 15, `maxTimeoutSeconds` 30, `idempotent` true, `configEditor`
  `core.flows.script`, `since` `p8/42`. In it, `source` also carries `x-kn-literal: true`.
- **`x-kn-literal`**: a new annotation in `scripts/validate.mjs`'s vocabulary, the settings schema
  subset and the tool-schema checks; added to `script.run.v1.schema.json` with them.
- **`schemas/catalogs/flow-tools.v1.schema.json`**: kind `script` removed (C5).
  `core_flows::tests::reserved_tool_kinds_are_not_runnable` goes with it.
- **`openapi/core/flow-scripts.yaml`** (new): `POST /api/flow-script-evaluations`,
  `createFlowScriptEvaluation`, tags as R24; the generated operation, tool and tree files; the
  prefix `fse` for `flow-script-evaluations` in `ids.yaml`.
- **`errors.yaml`**: code `SCRIPT_BUSY` (503, `Retry-After`); constraints `literalOnly`,
  `scriptSyntax`, `scriptExport` (`maxBytes` exists). `flow-run-error.v1`'s text gains
  the four `Script.*` names and C3's exception.
- **Settings** (`setting-definitions.json`, category `wasm`; P platform, T tier, N tenant):

  | Key | Type, range | Default | Scopes |
  |---|---|---|---|
  | `wasm.script.enabled` | boolean | `true` | P T N |
  | `wasm.script.fuel` | integer 1 000 000–10 000 000 000 | 1 000 000 000 | P T |
  | `wasm.script.memory-mib` | integer 1–512 | 64 | P T |
  | `wasm.script.deadline-ms` | integer 10–10 000 | 5000 | P T |
  | `wasm.script.max-source-bytes` | integer 1024–262 144 | 32 768 | P T |
  | `wasm.script.max-concurrent-per-tenant` | integer 1–64 | 4 | P T |
  | `wasm.script.fuel-per-second-per-tenant` | integer 1 000 000–100 000 000 000 | 4 000 000 000 | P T |

  Bootstrap: `KN_SCRIPT_SLOTS`, integer 2–64, default 8, because it sizes the pool at start.

  Measured on the built engine (an Apple M-series laptop, release build): a script that returns 1
  burns 0.4 M fuel; grouping 500 orders 9 M in under 1 ms; an endless loop ends at 1 G in well
  under half a second, and at the cap of 10 G after 1.8 s; a 250 KB source compiles in 29 ms. So 1 G and 5000 ms
  stay. The rate per tenant is 4 G, not the first guess of 2 G: a call reserves its whole fuel and a
  compile reserves 2 G, so 2 G would have let one check hold up every step behind it.

## 8. Docs to update

- `kn-core/.claude/docs/wasm.md` (the third JavaScript call, its share), `kn-core/docs/flows.md`
  (the step, for authors), the runbook `kn-core/docs/runbooks/wasm.md` (the switch, the slots).
- `kn-sdk-rust/crates/kn-js-engine/BUILD.md`, `kn-protocol/wit/README.md`.
- `kn-shell/.claude/docs/bundles.md` or `kn-shell/CLAUDE.md` (the editor table).
- `kn-mcp/docs/agents/flows.md` (R33).
- `.github/security-paths.yaml`: the new files of the tool and the evaluation route in
  `kn-core/crates/kn-core/src/`, then `scripts/codeowners.py`.
- p3/README's scripts row and p4/11 §1 point here. `inventory/rows/core.scripts.invoke-script-action.yaml`,
  `acceptance/automation/README.md`, this status line.

## 9. Build notes

What the build decided where this spec left room.

- **Memory is not counted in `KN_WASM_MEMORY_MIB`.** Scripts hold at most `KN_SCRIPT_SLOTS` times
  `wasm.script.memory-mib` (512 MiB at the defaults), on their own threads, as renders do. Counting it in
  the hooks' budget would have let scripts make a save answer `busy` (R14).
- **A source that compiled at save and not at run** (a new engine, a lowered limit) is `Script.Failed`
  with the engine's text. A fifth error name for it would say nothing an author can act on.
- **Settings that cannot be read defer the step** (R15), since running without the tenant's limits or
  its switch would be wrong both ways.
- **Writers outside `serve`.** `migrate` and the operator commands write flows too (a seed, a reset), so
  they check scripts on a small sandbox of their own, started at the first script and never before.
- **Just after a start** the engine is still compiling, about a second. Serving does not wait for it: a
  save with a script that waits longer than `wasm.compile-wait-ms` answers `503 SCRIPT_BUSY`, and a step
  is deferred. A process with no warm-up waits for the engine instead.
- **The plan's check is a trait** (`core_metadata::plan_checks::RowCheck`): core-authz runs the plan and
  cannot depend on kn-core, which holds the sandbox's wiring.
- **A problem at the field** is shown for the text it was found in, and goes when the text changes (R29).
