#!/usr/bin/env python3
"""Builds corpus/corpus.json: every tenant-script body found in the reference repo, plus a
synthetic conformance set covering the JS surface tenant scripts plausibly use.

Each case carries the bindings its consumer builds (same keys and shapes as the Java code):

  flow       InvokeScriptActionHandler.buildBindings   record, previousRecord, input,
                                                       context{tenantId,collectionName,recordId,userId}
  hook       RecordScriptHook.safeExecute               record, previousRecord,
                                                       context{tenantId,collectionName,recordId,event}
  http       ScriptExecutionController.execute          input,
                                                       context{tenantId,userId,scriptId,collectionName,recordId}
  scheduled  ScheduledJobExecutorService.executeScriptJob context{tenantId,jobId,scriptId,triggerType}
  executor   GraalVmScriptExecutorTest                   whatever the test passes

`assert` holds the expectation a Java test states for that script (when one exists); the
oracle run must satisfy it, which checks the oracle harness itself. All ids, names and values
are synthetic placeholders.

Run: python3 -I corpus/build_corpus.py
"""
import json
import os

REFERENCE = "ef88109646df22b979fea913a0791732a4f6e0df"
DEFAULT_TIMEOUT = 30  # kelta.script.timeout-seconds default (FlowConfig)

T = "00000000-0000-4000-8000-000000000001"
U = "00000000-0000-4000-8000-000000000002"
R = "00000000-0000-4000-8000-000000000003"

cases = []


def case(id, source, bindings=None, consumer="executor", origin="synthetic", timeout=0,
         tags=(), assertion=None, note=None):
    c = {"id": id, "origin": origin, "consumer": consumer, "source": source,
         "bindings": bindings, "timeoutSeconds": timeout, "tags": list(tags)}
    if assertion is not None:
        c["assert"] = assertion
    if note:
        c["note"] = note
    cases.append(c)


def flow(record=None, previous=None, input=None, collection="orders", record_id=R, user=U):
    return {
        "record": record if record is not None else {},
        "previousRecord": previous if previous is not None else {},
        "input": input if input is not None else {},
        "context": {"tenantId": T, "collectionName": collection, "recordId": record_id,
                    "userId": user},
    }


def hook(event, record, previous=None, collection="orders"):
    return {
        "record": record if record is not None else {},
        "previousRecord": previous if previous is not None else {},
        "context": {"tenantId": T, "collectionName": collection,
                    "recordId": record.get("id", "") if record else "", "event": event},
    }


def http(input=None, collection="", record_id="", user=U, script_id="s1"):
    return {
        "input": input if input is not None else {},
        "context": {"tenantId": T, "userId": user, "scriptId": script_id,
                    "collectionName": collection, "recordId": record_id},
    }


def sched(job="job-1", script="s1"):
    return {"context": {"tenantId": T, "jobId": job, "scriptId": script,
                        "triggerType": "SCHEDULED"}}


def jv(kind, v):
    """A JDBC-typed Java value (what a record read back from Postgres holds)."""
    return {"$java": kind, "v": v}


ok = lambda result: {"success": True, "result": result}
err = lambda contains=None: {"success": False, "errorContains": contains}

# ------------------------------------------------------------------------------------------
# 1. Every script body in the reference repo
# ------------------------------------------------------------------------------------------
G = "kelta-platform/runtime/runtime-module-integration/src/test/java/io/kelta/runtime/module/integration/spi/graalvm/GraalVmScriptExecutorTest.java"
case("repo/executor-test/arithmetic", "2 + 3", {}, origin=G + ":36", assertion=ok(5))
case("repo/executor-test/string", "'hello' + ' ' + 'world'", {}, origin=G + ":47", assertion=ok("hello world"))
case("repo/executor-test/boolean", "true", {}, origin=G + ":57", assertion=ok(True))
case("repo/executor-test/bindings", "record.status",
     {"record": {"status": "Active", "amount": 100}}, origin=G + ":71", assertion=ok("Active"))
case("repo/executor-test/date-builtin",
     "var d = new Date(1752285000000); d.toISOString().slice(0, 10)", {}, origin=G + ":87",
     assertion=ok("2025-07-12"), tags=["date"])
case("repo/executor-test/object", "({ name: 'test', value: 42 })", {}, origin=G + ":96",
     assertion=ok({"name": "test", "value": 42}))
case("repo/executor-test/array", "[1, 2, 3]", {}, origin=G + ":111", assertion=ok([1, 2, 3]))
case("repo/executor-test/null", "null", {}, origin=G + ":126", assertion=ok(None))
case("repo/executor-test/multiline-loop",
     "var total = 0;\nfor (var i = 0; i < input.items.length; i++) {\n    total += input.items[i];\n}\ntotal;\n",
     {"input": {"items": [10, 20, 30]}}, origin=G + ":135", assertion=ok(60))
case("repo/executor-test/syntax-error", "var x = {", {}, origin=G + ":157",
     assertion=err("Script error"), tags=["error"])
case("repo/executor-test/runtime-error", "undefinedVariable.property", {}, origin=G + ":168",
     assertion=err(), tags=["error"])
case("repo/executor-test/empty-source", "", {}, origin=G + ":178",
     assertion=err("Script source is required"))
case("repo/executor-test/null-source", None, {}, origin=G + ":188",
     assertion=err("Script source is required"))
case("repo/executor-test/infinite-loop", "while(true) {}", {}, origin=G + ":200", timeout=1,
     assertion=err("timed out"), tags=["limit"])
case("repo/executor-test/conditional",
     "var status = record.status;\nvar amount = record.amount;\nvar approved = status === 'Active' && amount > 50;\n({ approved: approved, message: approved ? 'Approved' : 'Rejected' });\n",
     {"record": {"status": "Active", "amount": 100}}, origin=G + ":212",
     assertion=ok({"approved": True, "message": "Approved"}))
case("repo/executor-test/registered", "1 + 1", {}, origin=G + ":235", assertion=ok(2))
case("repo/executor-test/null-bindings", "42", None, origin=G + ":255", assertion=ok(42))
case("repo/executor-test/custom-timeout", "'done'", {}, origin=G + ":265", timeout=2,
     assertion=ok("done"))

H = "kelta-platform/runtime/runtime-module-integration/src/test/java/io/kelta/runtime/module/integration/handlers/InvokeScriptActionHandlerTest.java"
case("repo/handler-test/inline", "2 + 2", flow(input={"key": "val"}), "flow", H + ":44")
case("repo/handler-test/inline-error", "x.foo", flow(), "flow", H + ":69", tags=["error"])
case("repo/handler-test/timeout-config", "'ok'", flow(), "flow", H + ":84", timeout=10)
case("repo/handler-test/record-binding", "record.status",
     flow(record={"status": "Active"}, collection="orders"), "flow", H + ":101")
case("repo/handler-test/by-id", "1+1", flow(), "flow", H + ":139")
case("repo/handler-test/by-id-error", "bad()", flow(), "flow", H + ":207", tags=["error"])
case("repo/handler-javadoc/ternary",
     "var result = record.status === 'Active' ? 'yes' : 'no'; result;",
     flow(record={"status": "Active"}), "flow",
     "kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration/handlers/InvokeScriptActionHandler.java:33")

C = "kelta-worker/src/test/java/io/kelta/worker/controller/ScriptExecutionControllerTest.java"
case("repo/controller-test/return-empty", "return {}", http(), "http", C + ":45",
     note="test mocks the executor; real engines reject top-level return")
case("repo/controller-test/return-true", "return true", http(), "http", C + ":132")
case("repo/controller-test/return-ok", "return {ok:true}",
     http(input={"x": 1}, collection="orders", record_id="r1"), "http", C + ":155")

S = "kelta-worker/src/test/java/io/kelta/worker/service/ScheduledJobExecutorServiceTest.java"
case("repo/scheduled-test/var-expr", "var x = 1 + 2; x;", sched(), "scheduled", S + ":269")
case("repo/scheduled-test/one-plus-one", "1+1;", sched(), "scheduled", S + ":305")
case("repo/scheduled-test/empty", "", sched(), "scheduled", S + ":322",
     assertion=err("Script source is required"))
case("repo/scheduled-test/throw", "throw new Error('oops');", sched(), "scheduled", S + ":340",
     tags=["error"])

case("repo/record-hook-test/comment-only", "// script",
     hook("BEFORE_CREATE", {"name": "x"}), "hook",
     "kelta-worker/src/test/java/io/kelta/worker/listener/RecordScriptHookTest.java:42")
case("repo/marketing-doc/threshold", "record.total > input.threshold",
     flow(record={"total": 25}, input={"threshold": 10}), "flow",
     "kelta-marketing/src/content/docs/automation/action-handlers.md:184")
case("repo/marketing-doc/threshold-below", "record.total > input.threshold",
     flow(record={"total": 5}, input={"threshold": 10}), "flow",
     "kelta-marketing/src/content/docs/automation/action-handlers.md:184")
SPEC7 = ".claude/docs/specs/_archive/unified-record/7-server-event-scripts.md:16"
SPEC7_SRC = ("if (record.discount > 0.5 && !record.approved)\n"
             "  throw kelta.validationError('discount',\n"
             "    'Discount over 50% requires approval');")
case("repo/spec7/validation-error-helper-fires", SPEC7_SRC,
     hook("BEFORE_UPDATE", {"id": "r1", "discount": 0.6, "approved": False}), "hook", SPEC7,
     tags=["error"], note="spec sample; the kelta.validationError helper was never built")
case("repo/spec7/validation-error-helper-quiet", SPEC7_SRC,
     hook("BEFORE_UPDATE", {"id": "r1", "discount": 0.2, "approved": False}), "hook", SPEC7)
case("repo/scripts-page-test/esm-export", "export default () => {}", http(), "http",
     "kelta-ui/app/src/pages/ScriptsPage/ScriptsPage.test.tsx:40", tags=["error"])

# ------------------------------------------------------------------------------------------
# 2. Consumer contracts (shapes the Java consumers interpret)
# ------------------------------------------------------------------------------------------
RH = "contract:RecordScriptHook (BEFORE_* returns {error, field} to block or a map to merge)"
case("contract/hook/block-with-field",
     "record.discount > 0.5 ? ({ error: 'Discount too high', field: 'discount' }) : null",
     hook("BEFORE_UPDATE", {"id": "r1", "discount": 0.7}), "hook", RH)
case("contract/hook/allow",
     "record.discount > 0.5 ? ({ error: 'Discount too high', field: 'discount' }) : null",
     hook("BEFORE_UPDATE", {"id": "r1", "discount": 0.1}), "hook", RH)
case("contract/hook/transform",
     "({ status: 'NEW', code: 'X' + (record.seq || 1) })",
     hook("BEFORE_CREATE", {"seq": 1}), "hook", RH)
case("contract/hook/full-name",
     "var first = (record.firstName || '').trim();\nvar last = (record.lastName || '').trim();\n({ fullName: [first, last].filter(Boolean).join(' '), email: (record.email || '').toLowerCase() })",
     hook("BEFORE_CREATE", {"firstName": " Ada ", "lastName": "Lovelace", "email": "ADA@Example.ORG"}),
     "hook", RH)
case("contract/hook/status-transition",
     "var allowed = { Draft: ['Submitted'], Submitted: ['Approved', 'Rejected'], Approved: [] };\n"
     "var from = previousRecord.status, to = record.status;\n"
     "if (from && to && from !== to && (allowed[from] || []).indexOf(to) < 0) {\n"
     "  ({ error: 'Cannot move from ' + from + ' to ' + to, field: 'status' });\n"
     "} else { null; }",
     hook("BEFORE_UPDATE", {"id": "r1", "status": "Approved"}, {"id": "r1", "status": "Draft"}),
     "hook", RH)
case("contract/hook/after-delete-sees-id", "context.event + ':' + record.id + ':' + context.recordId",
     hook("AFTER_DELETE", {"id": "r9"}), "hook", RH)
case("contract/hook/bare-object-literal-is-a-block", "{ error: 'Discount too high' }",
     hook("BEFORE_UPDATE", {"id": "r1"}), "hook", RH,
     note="without parentheses the literal parses as a block with a label")
case("contract/hook/throw-blocks", "if (!record.email) throw new Error('Email is required'); null",
     hook("BEFORE_CREATE", {"name": "x"}), "hook", RH, tags=["error"])
case("contract/hook/changed-fields",
     "var changed = [];\nfor (var k in record) { if (record[k] !== previousRecord[k]) changed.push(k); }\nchanged.sort().join(',')",
     hook("BEFORE_UPDATE", {"id": "r1", "a": 1, "b": 2, "c": 3}, {"id": "r1", "a": 1, "b": 5, "c": 4}),
     "hook", RH)
case("contract/flow/score",
     "var score = 0;\nif (record.revenue > 1000000) score += 40;\nif (record.employees > 100) score += 30;\nif ((record.industry || '') === 'Tech') score += 30;\n({ score: score, tier: score >= 70 ? 'A' : score >= 40 ? 'B' : 'C' })",
     flow(record={"revenue": 2500000, "employees": 50, "industry": "Tech"}), "flow",
     "contract:InvokeScriptActionHandler")
case("contract/flow/input-threshold-object",
     "({ over: record.total > input.threshold, delta: record.total - input.threshold })",
     flow(record={"total": 12.5}, input={"threshold": 10}), "flow", "contract:InvokeScriptActionHandler")
case("contract/flow/line-items",
     "var items = record.lineItems || [];\nvar subtotal = items.reduce(function (s, li) { return s + li.qty * li.price; }, 0);\nvar tax = Math.round(subtotal * input.taxRate * 100) / 100;\n({ subtotal: subtotal, tax: tax, total: subtotal + tax, count: items.length })",
     flow(record={"lineItems": [{"qty": 2, "price": 9.99}, {"qty": 1, "price": 100}, {"qty": 3, "price": 0.5}]},
          input={"taxRate": 0.21}), "flow", "contract:InvokeScriptActionHandler")
case("contract/flow/context",
     "[context.tenantId === '" + T + "', context.collectionName, context.recordId.length, typeof context.userId].join('|')",
     flow(), "flow", "contract:InvokeScriptActionHandler")
case("contract/http/echo-input",
     "({ greeting: 'Hello, ' + (input.name || 'anonymous'), by: context.userId === '" + U + "', script: context.scriptId })",
     http(input={"name": "Ada"}), "http", "contract:ScriptExecutionController")
case("contract/http/missing-input", "input.name === undefined ? 'none' : input.name", http(), "http",
     "contract:ScriptExecutionController")
case("contract/scheduled/summary",
     "({ ran: context.triggerType, job: context.jobId, at: typeof Date.now() })", sched(), "scheduled",
     "contract:ScheduledJobExecutorService")
case("contract/scheduled/undefined-result", "var x = 5;", sched(), "scheduled",
     "contract:ScheduledJobExecutorService", note="a var statement completes with undefined")

# ------------------------------------------------------------------------------------------
# 3. Bindings interop: today every Map binding is a GraalVM ProxyObject over a HashMap copy and
#    every List a ProxyArray, not a JS object/array.
# ------------------------------------------------------------------------------------------
REC = {"status": "Active", "amount": 100, "name": "Widget", "tags": ["a", "b"],
       "owner": {"id": "o1", "name": "Ada"}}
ib = lambda: flow(record=json.loads(json.dumps(REC)), input={"items": [3, 1, 2], "flag": True})
for name, src in [
    ("typeof-record", "typeof record"),
    ("typeof-items", "typeof input.items"),
    ("array-isarray", "Array.isArray(input.items)"),
    ("items-map", "input.items.map(function (x) { return x * 2; })"),
    ("items-arrow-filter", "input.items.filter(x => x > 1).length"),
    ("items-join", "input.items.join('-')"),
    ("items-slice-sort", "input.items.slice().sort()"),
    ("items-sort-in-place", "input.items.sort(); input.items"),
    ("items-push", "input.items.push(9); input.items.length"),
    ("items-spread", "[...input.items, 4]"),
    ("items-for-of", "var s = 0; for (var x of input.items) s += x; s"),
    ("items-index", "input.items[0] + input.items[2]"),
    ("items-out-of-range", "input.items[10]"),
    ("items-concat", "input.items.concat([7])"),
    ("items-reduce", "input.items.reduce((a, b) => a + b, 0)"),
    ("items-includes", "input.items.includes(2)"),
    ("items-json", "JSON.stringify(input.items)"),
    ("object-keys-sorted", "Object.keys(record).sort().join(',')"),
    ("object-keys-raw-order", "Object.keys(record).join(',')"),
    ("object-entries-count", "Object.entries(record).length"),
    ("json-stringify-record-sorted", "var o = JSON.parse(JSON.stringify(record)); Object.keys(o).sort().map(k => k + '=' + JSON.stringify(o[k])).join(';')"),
    ("json-stringify-record-raw", "JSON.stringify(record)"),
    ("for-in-sorted", "var ks = []; for (var k in record) ks.push(k); ks.sort().join(',')"),
    ("in-operator", "('status' in record) + ',' + ('missing' in record)"),
    ("has-own-property", "record.hasOwnProperty('status')"),
    ("object-prototype-has-own", "Object.prototype.hasOwnProperty.call(record, 'status')"),
    ("object-hasown", "Object.hasOwn(record, 'status')"),
    ("spread-copy", "var c = { ...record }; c.status + ':' + Object.keys(c).length"),
    ("object-assign", "var c = Object.assign({}, record, { status: 'X' }); c.status + ':' + c.amount"),
    ("mutate-and-return", "record.status = 'Closed'; record.extra = 1; record"),
    ("delete-member", "delete record.amount; Object.keys(record).length"),
    ("nested-member", "record.owner.name"),
    ("nested-array-in-record", "record.tags.length + record.tags[1]"),
    ("missing-member", "record.nope === undefined"),
    ("missing-member-typeof", "typeof record.nope"),
    ("record-tostring", "String(record)"),
    ("record-concat", "'' + record.owner"),
    ("record-equality", "record === record"),
    ("record-instanceof-object", "record instanceof Object"),
    ("record-proto", "Object.getPrototypeOf(record) === Object.prototype"),
    ("record-freeze", "Object.freeze(record); record.status = 'Z'; record.status"),
    ("define-property", "Object.defineProperty(record, 'x', { value: 1, enumerable: true }); record.x"),
    ("return-record-binding", "record"),
    ("return-items-binding", "input.items"),
    ("return-context-binding", "context"),
    ("number-binding-type", "typeof record.amount + ':' + Number.isInteger(record.amount)"),
    ("boolean-binding", "input.flag === true"),
    ("structured-clone", "typeof structuredClone === 'function' ? structuredClone(record).name : 'n/a'"),
    ("items-to-sorted", "input.items.toSorted ? input.items.toSorted() : 'n/a'"),
    ("items-at", "input.items.at(-1)"),
    ("items-find-last", "input.items.findLast(x => x < 3)"),
    ("items-flat-map", "input.items.flatMap(x => [x, x])"),
    ("items-entries", "Array.from(input.items.entries())"),
    ("items-keys-of-record-items", "Object.keys(input.items).join(',')"),
]:
    case("interop/" + name, src, ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/empty-previous-record", "Object.keys(previousRecord).length", flow(), "flow",
     "synthetic:bindings-interop", tags=["interop"])
case("interop/null-value-in-record", "record.a === null ? 'null' : typeof record.a",
     flow(record={"a": None}), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/big-long-binding", "input.big + 1",
     flow(input={"big": 9007199254740993}), "flow", "synthetic:bindings-interop", tags=["interop", "number"])
case("interop/double-binding", "input.d * 2", flow(input={"d": 0.1}), "flow",
     "synthetic:bindings-interop", tags=["interop", "number"])
case("interop/unicode-key", "record['naïve key'] + record['ключ']",
     flow(record={"naïve key": "a", "ключ": "b"}), "flow", "synthetic:bindings-interop", tags=["interop"])

# ------------------------------------------------------------------------------------------
# 4. JDBC-typed bindings: a record read back from Postgres (previousRecord on update, the
#    after-hooks) holds BigDecimal / Instant / java.sql.Date / UUID, not JSON scalars.
# ------------------------------------------------------------------------------------------
TYPED = {"id": jv("UUID", R), "amount": jv("BigDecimal", "1234.50"), "qty": jv("Long", "7"),
         "ratio": jv("Double", "5.0"), "createdAt": jv("Instant", "2025-07-12T01:50:00Z"),
         "dueDate": jv("SqlDate", "2025-07-31"), "status": "Open"}
tb = lambda: hook("BEFORE_UPDATE", {"id": R, "status": "Closed", "amount": 10},
                  json.loads(json.dumps(TYPED)))
for name, src in [
    ("bigdecimal-typeof", "typeof previousRecord.amount"),
    ("bigdecimal-compare", "previousRecord.amount > 1000"),
    ("bigdecimal-arith", "previousRecord.amount * 2"),
    ("bigdecimal-string", "String(previousRecord.amount)"),
    ("bigdecimal-number", "Number(previousRecord.amount)"),
    ("bigdecimal-tofixed", "Number(previousRecord.amount).toFixed(1)"),
    ("long-arith", "previousRecord.qty + 1"),
    ("double-integral", "previousRecord.ratio"),
    ("instant-typeof", "typeof previousRecord.createdAt"),
    ("instant-string", "String(previousRecord.createdAt)"),
    ("instant-new-date", "new Date(previousRecord.createdAt).toISOString()"),
    ("instant-date-parse", "Date.parse(previousRecord.createdAt)"),
    ("sqldate-string", "String(previousRecord.dueDate)"),
    ("uuid-string", "String(previousRecord.id)"),
    ("uuid-equals-string", "previousRecord.id == '" + R + "'"),
    ("json-stringify-typed", "var o = JSON.parse(JSON.stringify(previousRecord)); Object.keys(o).sort().map(k => k + '=' + JSON.stringify(o[k])).join(';')"),
    ("return-typed-record", "previousRecord"),
    ("days-until-due", "Math.round((new Date(String(previousRecord.dueDate)) - new Date('2025-07-01')) / 86400000)"),
]:
    case("typed/" + name, src, tb(), "hook", "synthetic:jdbc-typed-bindings", tags=["typed"])

# ------------------------------------------------------------------------------------------
# 5. Result conversion (GraalVmScriptExecutor.convertValue)
# ------------------------------------------------------------------------------------------
for name, src in [
    ("undefined", "undefined"),
    ("void", "void 0"),
    ("empty-statement", ";"),
    ("var-statement", "var a = 1"),
    ("function-decl", "function f() { return 1; }"),
    ("function-value", "(function f() { return 1; })"),
    ("arrow-value", "() => 1"),
    ("symbol", "Symbol('s')"),
    ("date-object", "new Date(0)"),
    ("map-object", "new Map([['a', 1]])"),
    ("set-object", "new Set([1, 2])"),
    ("regexp-object", "/ab+c/gi"),
    ("error-object", "new Error('boom')"),
    ("promise", "Promise.resolve(1)"),
    ("async-fn-call", "(async () => 7)()"),
    ("class-instance", "class P { constructor() { this.x = 1; this.y = [2]; } get z() { return 3; } } new P()"),
    ("getter-object", "({ get a() { return 5; }, b: 2 })"),
    ("non-enumerable", "var o = {}; Object.defineProperty(o, 'hidden', { value: 1 }); o.v = 2; o"),
    ("symbol-key", "var o = { a: 1 }; o[Symbol('s')] = 2; o"),
    ("nested", "({ a: { b: { c: [1, { d: null }] } }, e: [] })"),
    ("sparse-array", "[1, , 3]"),
    ("array-with-undefined", "[1, undefined, 3]"),
    ("array-props", "var a = [1, 2]; a.extra = 'x'; a"),
    ("typed-array", "new Uint8Array([1, 2, 3])"),
    ("array-buffer", "new ArrayBuffer(4)"),
    ("arguments-object", "(function () { return arguments; })(1, 2)"),
    ("boxed-string", "new String('abc')"),
    ("boxed-number", "new Number(5)"),
    ("boxed-boolean", "new Boolean(false)"),
    ("integer-key-order", "({ b: 1, a: 2, 10: 'x', 2: 'y' })"),
    ("object-null-proto", "var o = Object.create(null); o.k = 1; o"),
    ("proxy-object", "new Proxy({ a: 1 }, {})"),
    ("cyclic", "var a = { n: 1 }; a.self = a; a"),
    ("deep-nesting-200", "var o = {}; var c = o; for (var i = 0; i < 200; i++) { c.n = {}; c = c.n; } o"),
    ("int-max", "2147483647"),
    ("int-overflow", "2147483648"),
    ("long-min", "-2147483649"),
    ("safe-int-max", "Number.MAX_SAFE_INTEGER"),
    ("beyond-long", "1e20"),
    ("huge", "1e300"),
    ("double", "2.5"),
    ("integral-double-expr", "10 / 2"),
    ("negative-zero", "-0"),
    ("nan", "NaN"),
    ("infinity", "Infinity"),
    ("neg-infinity", "-Infinity"),
    ("nan-in-object", "({ x: NaN, y: 1 / 0 })"),
    ("bigint-small", "5n"),
    ("bigint-big", "2n ** 70n"),
    ("float-tiny", "5e-324"),
    ("point-three", "0.1 + 0.2"),
    ("string-unicode", "'héllo wörld ✓ 😀'"),
    ("string-lone-surrogate", "'\\ud800'"),
    ("string-nul", "'a\\u0000b'"),
    ("frozen-object", "Object.freeze({ a: 1 })"),
    ("global-this", "typeof globalThis"),
    ("generator-object", "(function* () { yield 1; })()"),
    ("weakmap", "new WeakMap()"),
    ("array-of-dates", "[new Date(0)]"),
]:
    case("result/" + name, src, {}, origin="synthetic:result-conversion", tags=["result"])

# ------------------------------------------------------------------------------------------
# 6. Engine behaviour: numbers, strings, regex, dates, Intl, JSON, language, globals, errors
# ------------------------------------------------------------------------------------------
def group(prefix, tag, items, bindings=None):
    for name, src in items:
        case(prefix + "/" + name, src, {} if bindings is None else bindings,
             origin="synthetic:" + tag, tags=[tag])

group("num", "number", [
    ("to-fixed", "(1234.5678).toFixed(2)"),
    ("to-fixed-round-half", "[(1.005).toFixed(2), (2.5).toFixed(0), (0.5).toFixed(0), (1.45).toFixed(1)].join(',')"),
    ("to-fixed-large", "(1e21).toFixed(2)"),
    ("to-precision", "(123.456).toPrecision(4)"),
    ("to-exponential", "(123.456).toExponential(2)"),
    ("to-string-radix", "(255).toString(16) + ',' + (255).toString(2) + ',' + (0.5).toString(2)"),
    ("to-string-radix-36-frac", "(Math.PI).toString(36)"),
    ("string-of-tiny", "String(1e-7) + ',' + String(0.000001) + ',' + String(123e20) + ',' + String(1e21)"),
    ("shortest-roundtrip", "[0.1, 1/3, 2/3, 100/3, 5e-324, 1.7976931348623157e308].map(String).join(',')"),
    ("parse-int", "[parseInt('08'), parseInt('0x1f'), parseInt('12px'), parseInt(''), parseInt('1e3')].join(',')"),
    ("parse-float", "[parseFloat('3.14abc'), parseFloat('.5'), parseFloat('-0'), parseFloat('1e400')].join(',')"),
    ("number-coercion", "[Number('12px'), Number(''), Number(' 42 '), Number('0b101'), Number(null), Number(undefined), Number([5]), Number(true)].join(',')"),
    ("math-round", "[Math.round(-2.5), Math.round(2.5), Math.round(-0.4), Math.round(0.49999999999999994)].join(',')"),
    ("math-misc", "[Math.max(), Math.min(), Math.sign(-3), Math.trunc(-4.7), Math.cbrt(27), Math.hypot(3, 4)].join(',')"),
    ("math-transcendental", "[Math.sin(1), Math.exp(1), Math.log(10), Math.pow(2, 0.5), Math.atan2(1, 2), Math.tanh(0.5)].join(',')"),
    ("math-fround", "Math.fround(5.5) + ',' + Math.fround(5.05)"),
    ("integer-division", "[7 / 2, 7 % 3, -7 % 3, 2 ** 31, 2 ** 53 + 1, 0.1 * 3].join(',')"),
    ("bitwise", "[1 << 31, -1 >>> 0, ~5, 5 ^ 3, 2 ** 32 | 0].join(',')"),
    ("number-statics", "[Number.EPSILON, Number.MIN_VALUE, Number.MAX_VALUE, Number.isSafeInteger(2**53)].join(',')"),
    ("bigint-ops", "(2n ** 64n - 1n).toString() + ',' + (10n / 3n) + ',' + typeof 1n"),
    ("bigint-mix-error", "1n + 1"),
    ("currency-round", "Math.round(19.995 * 100) / 100"),
    ("number-to-locale-default", "(1234567.891).toLocaleString()"),
    ("number-to-locale-round-half", "(1.0005).toLocaleString()"),
    ("number-to-locale-round-carry", "(999.9995).toLocaleString()"),
    ("number-to-locale-neg-zero", "(-0).toLocaleString()"),
    ("number-to-locale-tiny", "(0.0001).toLocaleString() + ',' + (1.5e-7).toLocaleString() + ',' + (-0.0004).toLocaleString()"),
    ("number-to-locale-neg", "(-1234.5).toLocaleString('en-US')"),
    ("number-to-locale-huge", "(1e21).toLocaleString() + ',' + (2 ** 53 + 2).toLocaleString()"),
    ("number-to-locale-special", "[NaN, Infinity, -Infinity].map(function (n) { return n.toLocaleString(); }).join(',')"),
    ("number-to-locale-float-noise", "(0.1 + 0.2).toLocaleString() + ',' + (1234.5678).toLocaleString('en')"),
    ("number-to-locale-int", "(42).toLocaleString() + ',' + (1000).toLocaleString() + ',' + (-1000000).toLocaleString()"),
    ("number-to-locale-de", "(1234567.891).toLocaleString('de-DE')"),
    ("number-to-locale-opts", "(0.256).toLocaleString('en-US', { style: 'percent' })"),
])
group("str", "string", [
    ("template", "var n = 3; `n=${n}, sq=${n * n}`"),
    ("pad", "'5'.padStart(3, '0') + '|' + 'ab'.padEnd(4, '.')"),
    ("replace-all", "'a-b-c'.replaceAll('-', '+')"),
    ("replace-fn", "'john smith'.replace(/\\b\\w/g, c => c.toUpperCase())"),
    ("split-limit", "'a,b,,c'.split(',', 3)"),
    ("split-regex", "'one  two\\tthree'.split(/\\s+/)"),
    ("trim", "'  x  '.trim() + '|' + '  x  '.trimStart() + '|' + '  x  '.trimEnd() + '|'"),
    ("case", "'İstanbul'.toLowerCase() + ',' + 'straße'.toUpperCase() + ',' + 'ǅ'.toLowerCase()"),
    ("locale-case", "'istanbul'.toLocaleUpperCase('tr-TR') + ',' + 'I'.toLocaleLowerCase('tr')"),
    ("normalize", "'é'.normalize('NFD').length + ',' + 'e\\u0301'.normalize('NFC').length + ',' + 'ﬁ'.normalize('NFKC')"),
    ("locale-compare", "['b', 'a', 'C', 'ä'].sort((x, y) => x.localeCompare(y)).join(',')"),
    ("locale-compare-value", "'a'.localeCompare('B')"),
    ("locale-compare-de", "'ä'.localeCompare('z', 'de')"),
    ("surrogates", "'😀'.length + ',' + [...'😀a'].length + ',' + '😀'.codePointAt(0) + ',' + String.fromCodePoint(128512)"),
    ("at", "'hello'.at(-1)"),
    ("raw", "String.raw`a\\nb`"),
    ("repeat", "'ab'.repeat(3)"),
    ("includes-starts", "['abc'.includes('b'), 'abc'.startsWith('ab'), 'abc'.endsWith('bc')].join(',')"),
    ("substr-family", "['abcdef'.substr(-3, 2), 'abcdef'.substring(4, 1), 'abcdef'.slice(-2)].join(',')"),
    ("char-codes", "'A'.charCodeAt(0) + ',' + String.fromCharCode(72, 105)"),
    ("encode-uri", "encodeURIComponent('a b&c/ü') + ',' + decodeURIComponent('%E2%9C%93') + ',' + encodeURI('http://x/a b')"),
    ("escape", "escape('ä b') + ',' + unescape('%u00E4')"),
    ("well-formed", "typeof ''.isWellFormed === 'function' ? '\\ud800'.isWellFormed() : 'n/a'"),
    ("html-methods", "'x'.bold()"),
    ("string-compare", "['a' < 'B', 'a' < 'b', '10' < '9'].join(',')"),
    ("btoa", "typeof btoa === 'function' ? btoa('hello') : 'n/a'"),
])
group("regex", "regex", [
    ("named-groups", "var m = '2025-07-12'.match(/(?<y>\\d{4})-(?<m>\\d{2})-(?<d>\\d{2})/); m.groups.d + '/' + m.groups.m + '/' + m.groups.y"),
    ("replace-named", "'2025-07-12'.replace(/(?<y>\\d+)-(?<m>\\d+)-(?<d>\\d+)/, '$<d>.$<m>.$<y>')"),
    ("lookbehind", "'price: $42, cost: $7'.match(/(?<=\\$)\\d+/g)"),
    ("negative-lookbehind", "'x1 y2 x3'.match(/(?<!x)\\d/g)"),
    ("unicode-property", "'Ünïcødé 123 ok'.match(/\\p{L}+/gu)"),
    ("unicode-script", "/\\p{Script=Greek}/u.test('α')"),
    ("sticky", "var r = /a/y; r.lastIndex = 1; r.test('ba') + ',' + r.lastIndex"),
    ("dotall", "/a.b/s.test('a\\nb') + ',' + /a.b/.test('a\\nb')"),
    ("match-all", "Array.from('a1b2c3'.matchAll(/[a-z](\\d)/g), m => m[1]).join('')"),
    ("case-insensitive-unicode", "/straße/iu.test('STRASSE') + ',' + /ß/iu.test('ẞ')"),
    ("email", "/^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$/.test('ada@example.org') + ',' + /^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$/.test('bad@x')"),
    ("phone-normalize", "'+1 (555) 010-9999'.replace(/[^\\d+]/g, '')"),
    ("backreference", "/(\\w)\\1/.test('hello')"),
    ("split-capture", "'a1b2c'.split(/(\\d)/)"),
    ("exec-indices", "var r = /b(c)/d.exec('abcd'); r ? JSON.stringify(r.indices) : 'n/a'"),
    ("v-flag", "(function () { try { return new RegExp('[\\\\p{L}--[a-z]]', 'v').test('A'); } catch (e) { return e.name; } })()"),
    ("source-flags", "var r = /a\\/b/gim; r.source + ',' + r.flags"),
    ("catastrophic-short", "/^(a+)+$/.test('aaaaaaaaaaaaaaaaaaaab')"),
    ("lastindex-global", "var r = /o/g; var s = 'foo'; r.exec(s); r.lastIndex"),
    ("invalid-regex", "new RegExp('(')"),
])
group("date", "date", [
    ("iso", "new Date(Date.UTC(2025, 6, 12, 1, 50)).toISOString()"),
    ("parse-iso-date-only", "Date.parse('2025-07-12')"),
    ("parse-iso-local", "Date.parse('2025-07-12T10:00:00')"),
    ("parse-iso-offset", "Date.parse('2025-07-12T10:00:00+02:00')"),
    ("parse-iso-millis", "Date.parse('2025-07-12T10:00:00.123456Z')"),
    ("parse-rfc2822", "Date.parse('Sat, 12 Jul 2025 10:00:00 GMT')"),
    ("parse-us-long", "Date.parse('July 12, 2025')"),
    ("parse-us-slash", "Date.parse('07/12/2025')"),
    ("parse-dotted", "Date.parse('12.07.2025')"),
    ("parse-space-time", "Date.parse('2025-07-12 10:00:00')"),
    ("parse-garbage", "Date.parse('not a date')"),
    ("parse-overflow-day", "new Date('2025-02-30').getTime()"),
    ("to-string", "new Date(1752285000000).toString()"),
    ("to-date-string", "new Date(1752285000000).toDateString()"),
    ("to-time-string", "new Date(1752285000000).toTimeString()"),
    ("to-utc-string", "new Date(1752285000000).toUTCString()"),
    ("to-json", "JSON.stringify({ d: new Date(1752285000000) })"),
    ("to-locale-string", "new Date(1752285000000).toLocaleString()"),
    ("to-locale-string-midnight", "new Date(Date.UTC(2025, 0, 5, 0, 0, 7)).toLocaleString()"),
    ("to-locale-string-noon", "new Date(Date.UTC(2025, 11, 31, 12, 30, 0)).toLocaleString()"),
    ("to-locale-date-default", "new Date(Date.UTC(2025, 0, 5, 23, 59, 59)).toLocaleDateString()"),
    ("to-locale-time-default-pm", "new Date(Date.UTC(2025, 0, 5, 13, 5, 9)).toLocaleTimeString()"),
    ("to-locale-invalid", "new Date(NaN).toLocaleString() + ',' + new Date(NaN).toLocaleDateString()"),
    ("to-string-invalid", "String(new Date(NaN)) + ',' + new Date(NaN).toTimeString()"),
    ("to-string-template", "`${new Date(0)}`"),
    ("to-locale-date-us", "new Date(1752285000000).toLocaleDateString('en-US')"),
    ("to-locale-date-de", "new Date(1752285000000).toLocaleDateString('de-DE')"),
    ("to-locale-date-opts", "new Date(1752285000000).toLocaleDateString('en-US', { weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' })"),
    ("to-locale-time", "new Date(1752285000000).toLocaleTimeString('en-US')"),
    ("tz-offset", "new Date(1752285000000).getTimezoneOffset()"),
    ("local-getters", "var d = new Date(1752285000000); [d.getFullYear(), d.getMonth(), d.getDate(), d.getDay(), d.getHours()].join(',')"),
    ("local-constructor", "new Date(2025, 0, 31, 12).getTime()"),
    ("month-overflow", "var d = new Date(Date.UTC(2025, 0, 31)); d.setUTCMonth(1); d.toISOString()"),
    ("add-days", "var d = new Date('2025-07-12T00:00:00Z'); d.setUTCDate(d.getUTCDate() + 30); d.toISOString().slice(0, 10)"),
    ("diff-days", "Math.floor((Date.parse('2025-12-25') - Date.parse('2025-07-12')) / 86400000)"),
    ("invalid-date-string", "String(new Date('nope'))"),
    ("invalid-date-iso", "new Date('nope').toISOString()"),
    ("year-extremes", "new Date(8.64e15).toISOString() + ',' + new Date(-62198755200000).toISOString()"),
    ("date-now-type", "typeof Date.now() === 'number' && Date.now() > 1700000000000"),
    ("new-date-now-type", "new Date() instanceof Date"),
    ("date-utc-two-digit-year", "Date.UTC(99, 0)"),
    ("get-year", "new Date(1752285000000).getYear()"),
])
group("intl", "intl", [
    ("typeof-intl", "typeof Intl"),
    ("number-format-currency", "new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' }).format(1234.5)"),
    ("number-format-eur-de", "new Intl.NumberFormat('de-DE', { style: 'currency', currency: 'EUR' }).format(1234.5)"),
    ("number-format-compact", "new Intl.NumberFormat('en', { notation: 'compact' }).format(1234567)"),
    ("date-time-format", "new Intl.DateTimeFormat('en-GB', { dateStyle: 'medium', timeZone: 'UTC' }).format(new Date(1752285000000))"),
    ("date-time-format-tz", "new Intl.DateTimeFormat('en-US', { timeZone: 'America/New_York', hour: 'numeric', minute: '2-digit' }).format(new Date(1752285000000))"),
    ("resolved-options-tz", "Intl.DateTimeFormat().resolvedOptions().timeZone"),
    ("plural-rules", "new Intl.PluralRules('en-US').select(1) + ',' + new Intl.PluralRules('en-US').select(2)"),
    ("collator", "['b', 'a', 'C'].sort(new Intl.Collator('en').compare).join(',')"),
    ("relative-time", "new Intl.RelativeTimeFormat('en').format(-1, 'day')"),
    ("list-format", "new Intl.ListFormat('en', { type: 'conjunction' }).format(['a', 'b', 'c'])"),
])
group("json", "json", [
    ("key-order", "JSON.stringify({ b: 1, a: 2, 1: 'x', 0: 'y' })"),
    ("pretty", "JSON.stringify({ a: [1, { b: 2 }] }, null, 2)"),
    ("replacer-array", "JSON.stringify({ a: 1, b: 2, c: 3 }, ['c', 'a'])"),
    ("reviver", "JSON.parse('{\"a\":1,\"b\":[2]}', (k, v) => typeof v === 'number' ? v * 10 : v).b[0]"),
    ("undefined-func-symbol", "JSON.stringify({ a: undefined, b: function () {}, c: Symbol('x'), d: [undefined, function () {}] })"),
    ("special-numbers", "JSON.stringify([NaN, Infinity, -0, 1e21, 0.1])"),
    ("unicode-escape", "JSON.stringify('\\u2028\\ud800é')"),
    ("map-set", "JSON.stringify({ m: new Map([[1, 2]]), s: new Set([1]) })"),
    ("to-json-method", "JSON.stringify({ toJSON() { return 'custom'; } })"),
    ("parse-big-number", "JSON.parse('12345678901234567890')"),
    ("parse-deep-precision", "JSON.parse('0.1234567890123456789')"),
    ("parse-invalid", "JSON.parse('{bad json}')"),
    ("parse-trailing-comma", "JSON.parse('[1,2,]')"),
    ("parse-duplicate-key", "JSON.parse('{\"a\":1,\"a\":2}').a"),
    ("roundtrip-object-order", "Object.keys(JSON.parse('{\"z\":1,\"a\":2,\"5\":3,\"m\":4}')).join(',')"),
    ("bigint-stringify", "JSON.stringify({ n: 1n })"),
    ("cyclic-stringify", "var a = {}; a.a = a; JSON.stringify(a)"),
])
group("lang", "language", [
    ("sloppy-implicit-global", "undeclared = 5; undeclared + 1"),
    ("use-strict-implicit-global", "'use strict'; undeclared2 = 5;"),
    ("this-is-global", "this === globalThis"),
    ("var-hoisting", "var r = typeof h; var h = 1; r"),
    ("function-hoisting", "var r = f(); function f() { return 'hoisted'; } r"),
    ("let-tdz", "(function () { try { x; let x = 1; } catch (e) { return e.name; } })()"),
    ("const-reassign", "const c = 1; c = 2;"),
    ("destructuring", "var { a, b: [c, ...rest] = [] } = { a: 1, b: [2, 3, 4] }; [a, c, rest.length].join(',')"),
    ("optional-chaining", "var o = { a: null }; [o?.a?.b, o.x?.(), o.a ?? 'dflt'].join(',')"),
    ("logical-assign", "var a = null; a ??= 5; var b = 0; b ||= 7; [a, b].join(',')"),
    ("classes-private", "class C { #p = 1; static s = 2; static { C.t = 3; } get p() { return this.#p; } } [new C().p, C.s, C.t].join(',')"),
    ("generators", "function* g() { yield 1; yield 2; } [...g()].join(',')"),
    ("closures", "var fs = []; for (let i = 0; i < 3; i++) fs.push(() => i); fs.map(f => f()).join(',')"),
    ("var-closure", "var fs = []; for (var i = 0; i < 3; i++) fs.push(function () { return i; }); fs.map(f => f()).join(',')"),
    ("labels", "outer: for (var i = 0; i < 3; i++) { for (var j = 0; j < 3; j++) { if (j == 1) continue outer; if (i == 2) break outer; } } i + ',' + j"),
    ("switch", "var r; switch ('b') { case 'a': r = 1; break; case 'b': r = 2; default: r = (r || 0) + 10; } r"),
    ("with-statement", "var o = { w: 4 }; with (o) { w * 2 }"),
    ("octal-sloppy", "010 + 0o10"),
    ("arguments-callee", "(function f(n) { return n <= 1 ? 1 : n * arguments.callee(n - 1); })(5)"),
    ("eval-direct", "eval('1 + 1')"),
    ("eval-var-leak", "eval('var leaked = 3'); leaked"),
    ("new-function", "new Function('a', 'b', 'return a * b')(6, 7)"),
    ("getter-setter", "var o = { _v: 1, get v() { return this._v; }, set v(x) { this._v = x * 2; } }; o.v = 5; o.v"),
    ("symbol-iterator", "var it = { *[Symbol.iterator]() { yield 'x'; yield 'y'; } }; [...it].join('')"),
    ("proxy", "var p = new Proxy({}, { get: (t, k) => 'got-' + String(k) }); p.foo"),
    ("reflect", "Reflect.ownKeys({ a: 1, [Symbol.iterator]: 2 }).length"),
    ("sort-stability", "[{ k: 1, v: 'a' }, { k: 0, v: 'b' }, { k: 1, v: 'c' }, { k: 0, v: 'd' }].sort((x, y) => x.k - y.k).map(o => o.v).join('')"),
    ("default-sort", "[10, 9, 1, 100].sort().join(',')"),
    ("sort-undefined-holes", "[3, undefined, 1, , 2].sort().length"),
    ("array-from-length", "Array.from({ length: 3 }, (_, i) => i * i)"),
    ("flat-infinity", "[1, [2, [3, [4]]]].flat(Infinity)"),
    ("object-group-by", "typeof Object.groupBy === 'function' ? JSON.stringify(Object.groupBy([1, 2, 3, 4], x => x % 2 ? 'odd' : 'even')) : 'n/a'"),
    ("set-methods", "typeof Set.prototype.union === 'function' ? [...new Set([1, 2]).union(new Set([3]))].join(',') : 'n/a'"),
    ("iterator-helpers", "typeof Iterator === 'function' && Iterator.prototype.map ? [1, 2, 3].values().map(x => x * 2).toArray().join(',') : 'n/a'"),
    ("array-with", "typeof [].with === 'function' ? [1, 2, 3].with(1, 9).join(',') : 'n/a'"),
    ("string-match-null", "String('abc'.match(/z/))"),
    ("typeof-null", "typeof null"),
    ("equality-quirks", "[null == undefined, NaN === NaN, Object.is(NaN, NaN), [] + [], [] + {}, 0 == ''].join(',')"),
    ("date-in-arith", "typeof (new Date(0) + 1)"),
    ("tostring-tag", "Object.prototype.toString.call(null) + Object.prototype.toString.call([])"),
    ("function-tostring", "(function add(a, b) { return a + b; }).toString()"),
    ("arrow-tostring", "((a) => a * 2).toString()"),
    ("error-stack-type", "typeof new Error('x').stack"),
    ("weakref", "typeof WeakRef"),
    ("async-side-effect", "var r = 'sync'; Promise.resolve().then(() => { r = 'async'; }); r"),
    ("async-await", "(async function () { var v = await 1; return v; })(); 'done'"),
    ("promise-job-mutates-result", "var r = []; Promise.resolve().then(function () { r.push(1); }); r"),
    ("promise-job-throws", "Promise.resolve().then(function () { throw new Error('late'); }); 1"),
    ("promise-job-reads-binding", "var out = { v: 0 }; Promise.resolve().then(function () { out.v = record.amount; }); out"),
    ("top-level-await", "await 1"),
    ("recursion-fib", "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); } fib(20)"),
    ("recursion-1000", "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); } d(1000)"),
    ("recursion-2500", "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); } d(2500)"),
    ("recursion-5000", "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); } d(5000)"),
    ("recursion-10000", "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); } d(10000)"),
    ("recursion-max-depth",
     "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); } var ok = 0; "
     "for (var k = 250; k <= 64000; k += 250) { try { d(k); ok = k; } catch (e) { break; } } ok"),
    ("recursion-via-map-1000", "function m(n) { return n === 0 ? 0 : [n].map(function (x) { return m(x - 1); })[0] + 1; } m(1000)"),
    ("recursion-json-reviver-depth",
     "var o = {}; var c = o; for (var i = 0; i < 500; i++) { c.n = {}; c = c.n; } "
     "JSON.parse(JSON.stringify(o), function (k, v) { return v; }) !== null"),
    ("large-loop", "var s = 0; for (var i = 0; i < 1000000; i++) s += i % 7; s"),
    ("string-builder", "var s = ''; for (var i = 0; i < 10000; i++) s += String.fromCharCode(97 + i % 26); s.length"),
    ("array-big", "var a = new Array(100000).fill(1); a.reduce((x, y) => x + y)"),
    ("object-many-keys", "var o = {}; for (var i = 0; i < 5000; i++) o['k' + i] = i; Object.keys(o).length"),
    ("map-ops", "var m = new Map(); m.set('a', 1).set('b', 2); m.delete('a'); [...m.keys()].join(',') + m.size"),
    ("math-random-range", "var x = Math.random(); x >= 0 && x < 1"),
    ("crypto-random", "typeof crypto"),
])
group("globals", "globals", [
    ("console-exists", "typeof console + ',' + typeof console.log"),
    ("console-log-returns", "console.log('hello from script')"),
    ("console-methods", "['log', 'info', 'warn', 'error', 'debug', 'trace', 'assert', 'dir', 'time', 'timeEnd', 'count', 'group', 'groupEnd', 'table'].map(m => m + ':' + typeof console[m]).join(',')"),
    ("console-log-object", "console.log({ a: 1 }, [1, 2], 'x'); 'ok'"),
    ("print", "typeof print"),
    ("print-call", "typeof print === 'function' ? (print('x'), 'printed') : 'n/a'"),
    ("load", "typeof load"),
    ("graal", "typeof Graal"),
    ("java", "typeof Java"),
    ("polyglot", "typeof Polyglot"),
    ("java-type", "Java.type('java.lang.System')"),
    ("set-timeout", "typeof setTimeout"),
    ("queue-microtask", "typeof queueMicrotask"),
    ("process", "typeof process"),
    ("require", "typeof require"),
    ("module-exports", "typeof module + ',' + typeof exports"),
    ("fetch", "typeof fetch"),
    ("text-encoder", "typeof TextEncoder"),
    ("text-encoder-use", "typeof TextEncoder === 'function' ? new TextEncoder().encode('é').length : 'n/a'"),
    ("url", "typeof URL"),
    ("webassembly", "typeof WebAssembly"),
    ("shared-array-buffer", "typeof SharedArrayBuffer + ',' + typeof Atomics"),
    ("performance", "typeof performance"),
    ("global-names", "Object.getOwnPropertyNames(globalThis).filter(n => !/^[A-Z]/.test(n)).sort().join(',')"),
    ("global-ctor-names", "Object.getOwnPropertyNames(globalThis).filter(n => /^[A-Z]/.test(n)).sort().join(',')"),
    ("javy", "typeof Javy"),
    ("bindings-are-globals", "typeof globalThis.record + ',' + typeof globalThis.context"),
])
group("err", "error", [
    ("throw-string", "throw 'plain string';"),
    ("throw-number", "throw 42;"),
    ("throw-object", "throw { error: 'x', field: 'y' };"),
    ("throw-null", "throw null;"),
    ("throw-type-error", "throw new TypeError('bad type');"),
    ("throw-range-error", "throw new RangeError('out of range');"),
    ("throw-custom-class", "class ValidationError extends Error { constructor(m) { super(m); this.name = 'ValidationError'; } } throw new ValidationError('amount must be positive');"),
    ("throw-custom-class-no-name", "class E2 extends Error {} throw new E2('no name set');"),
    ("throw-error-no-message", "throw new Error();"),
    ("throw-error-multiline", "throw new Error('line1\\nline2');"),
    ("throw-error-with-cause", "throw new Error('outer', { cause: new Error('inner') });"),
    ("throw-aggregate", "throw new AggregateError([new Error('a')], 'many');"),
    ("reference-error", "missingFn()"),
    ("type-error-null-prop", "var o = null; o.x"),
    ("type-error-undefined-prop", "var o; o.x.y"),
    ("type-error-not-function", "var o = {}; o.f()"),
    ("type-error-binding-missing", "record.missing.deeper"),
    ("syntax-error-unclosed-string", "'abc"),
    ("syntax-error-bad-token", "var 1x = 2;"),
    ("syntax-error-return", "return 5;"),
    ("json-parse-error", "JSON.parse('{')"),
    ("to-fixed-range", "(1).toFixed(101)"),
    ("invalid-array-length", "new Array(-1)"),
    ("stack-overflow-caught", "function r() { return r(); } try { r(); } catch (e) { e.name + ': ' + e.message }"),
    ("caught-error-message", "try { null.x } catch (e) { e instanceof TypeError }"),
    ("finally-value", "try { 1 } finally { 2 }"),
    ("error-tostring", "String(new TypeError('m'))"),
    ("error-name-message", "var e = new SyntaxError('s'); e.name + '|' + e.message"),
])
group("err", "error", [
    ("throw-object-name-message", "throw { name: 'Custom', message: 'with message' };"),
    ("throw-object-message-only", "throw { message: 'only message' };"),
    ("throw-object-name-only", "throw { name: 'OnlyName' };"),
    ("throw-error-renamed", "var e = new Error('m'); e.name = 'Renamed'; throw e;"),
    ("throw-error-message-changed", "var e = new TypeError('a'); e.message = 'b'; throw e;"),
    ("throw-error-proto-object", "throw Object.create(Error.prototype);"),
    ("throw-array", "throw [1, 2];"),
    ("throw-undefined", "throw undefined;"),
    ("throw-boolean", "throw false;"),
    ("throw-symbol", "throw Symbol('s');"),
    ("throw-date", "throw new Date(0);"),
    ("throw-error-empty-name", "var e = new Error('msg'); e.name = ''; throw e;"),
    ("throw-error-tostring-override", "var e = new Error('m'); e.toString = function () { return 'custom'; }; throw e;"),
    ("throw-subclass-explicit-ctor", "class E4 extends Error { constructor(m) { super(m); } } throw new E4('m');"),
    ("throw-subclass-of-typeerror", "class E5 extends TypeError {} throw new E5('m');"),
    ("throw-subclass-var-instance", "class E3 extends Error {} var e = new E3('m'); throw e;"),
    ("throw-anon-class-expr", "var E6 = class extends Error {}; throw new E6('m');"),
    ("throw-es5-subclass", "function F(m) { this.message = m; } F.prototype = Object.create(Error.prototype); F.prototype.constructor = F; throw new F('m');"),
    ("throw-empty-object", "throw {};"),
    ("throw-class-instance", "class Foo { constructor() { this.message = 'foo msg'; } } throw new Foo();"),
    ("throw-null-proto", "var o = Object.create(null); o.message = 'np'; throw o;"),
    ("throw-numeric-name", "throw { name: 5, message: 6 };"),
    ("throw-name-empty-message", "throw { name: 'N', message: '' };"),
    ("throw-proto-name", "function G() {} G.prototype.name = 'ProtoName'; throw new G();"),
    ("throw-subclass-proto-name", "class E7 extends Error {} E7.prototype.name = 'E7Name'; throw new E7('m');"),
    ("throw-subclass-static-name", "class E8 extends Error { static name = 'Static'; } throw new E8('m');"),
    ("throw-error-call-no-new", "throw Error('called');"),
    ("throw-rethrow-caught", "try { null.x } catch (e) { throw e; }"),
    ("throw-error-from-function", "function v(x) { if (!x) throw new Error('validation failed: x'); } v(0);"),
    ("throw-dom-like", "class HttpError extends TypeError { constructor(s) { super('status ' + s); } } throw new HttpError(404);"),
])
case("interop/binding-var-redeclare", "var record = 5; record", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-assign", "record = 'replaced'; record", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-let-redeclare", "let record = 7; record", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-function-redeclare", "function record() { return 1; } typeof record", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-in-globalthis", "('record' in globalThis) + ',' + Object.keys(globalThis).indexOf('record')", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-delete", "delete record; typeof record", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-in-function-scope", "function f() { return record.status; } f()", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-via-this", "typeof this.record", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-eval", "eval('record.status')", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-new-function", "new Function('return typeof record')()", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-is-frozen", "Object.isFrozen(input.items) + ',' + Object.isExtensible(record)", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-length-assign", "input.items.length = 1; input.items.length", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-set-index", "input.items[1] = 42; input.items", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-pop", "input.items.pop()", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-splice", "input.items.splice(0, 1)", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-reverse", "input.items.reverse()", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-to-string", "String(input.items)", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-record-json-pretty", "JSON.stringify(record.owner, null, 1).length", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-items-sort-numeric", "input.items.sort((a, b) => b - a)", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
case("interop/binding-entries-sorted", "Object.entries(record.owner).sort().map(e => e.join('=')).join('&')", ib(), "flow", "synthetic:bindings-interop", tags=["interop"])
for name, src in [
    ("instant-get-time", "previousRecord.createdAt.getTime()"),
    ("instant-instanceof-date", "previousRecord.createdAt instanceof Date"),
    ("instant-compare-date", "previousRecord.createdAt > new Date(0)"),
    ("instant-to-iso", "previousRecord.createdAt.toISOString()"),
    ("instant-arith", "previousRecord.createdAt - 0"),
    ("bigdecimal-to-string-method", "previousRecord.amount.toString()"),
    ("bigdecimal-plus-string", "previousRecord.amount + ''"),
    ("bigdecimal-json", "JSON.stringify(previousRecord.amount)"),
    ("bigdecimal-loose-eq", "previousRecord.amount == 1234.5"),
    ("uuid-template", "`${previousRecord.id}`"),
    ("record-amount-plain", "record.amount * 2"),
]:
    case("typed/" + name, src, tb(), "hook", "synthetic:jdbc-typed-bindings", tags=["typed"])
case("err/type-error-binding-missing-hook", "record.missing.deeper",
     hook("BEFORE_CREATE", {"name": "x"}), "hook", "synthetic:error", tags=["error"],
     note="hook surfaces this message to the API caller as a 422")

# ------------------------------------------------------------------------------------------
# 7. Limits
# ------------------------------------------------------------------------------------------
L = "synthetic:limits"
case("limit/infinite-loop", "while (true) {}", {}, origin=L, timeout=1, tags=["limit"])
case("limit/infinite-loop-catch", "while (true) { try { for (;;) {} } catch (e) {} }", {}, origin=L,
     timeout=1, tags=["limit"])
case("limit/infinite-loop-in-finally", "try { while (true) {} } finally { 'cleanup' }", {}, origin=L,
     timeout=1, tags=["limit"])
case("limit/infinite-loop-in-promise-job", "Promise.resolve().then(function () { while (true) {} }); 1", {},
     origin=L, timeout=1, tags=["limit"])
case("limit/deep-recursion", "function f(n) { return f(n + 1) + 1; } f(0)", {}, origin=L,
     timeout=5, tags=["limit"])
case("limit/deep-recursion-in-tostring", "var o = {}; o.toString = function () { return '' + o; }; '' + o",
     {}, origin=L, timeout=5, tags=["limit"])
case("limit/memory-bomb-array", "var a = []; while (true) { a.push(new Array(100000).fill(a.length)); }",
     {}, origin=L, timeout=30, tags=["limit", "memory"])
case("limit/memory-bomb-string", "var s = 'x'; while (true) { s = s + s; }", {}, origin=L,
     timeout=30, tags=["limit", "memory"])
case("limit/memory-bomb-object", "var o = {}; var i = 0; while (true) { o['k' + i] = 'v' + i; i++; }",
     {}, origin=L, timeout=30, tags=["limit", "memory", "slow"])
case("limit/catch-oom-and-continue",
     "var a = []; try { while (true) a.push(new Array(100000).fill(1)); } catch (e) { a = null; } 'survived'",
     {}, origin=L, timeout=30, tags=["limit", "memory"])

doc = {
    "reference": REFERENCE,
    "defaultTimeoutSeconds": DEFAULT_TIMEOUT,
    "cases": cases,
}
ids = [c["id"] for c in cases]
assert len(ids) == len(set(ids)), "duplicate case id"
here = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(here, "corpus.json"), "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=1, ensure_ascii=False)
    f.write("\n")
repo = sum(1 for c in cases if c["id"].startswith("repo/"))
print(f"corpus: {len(cases)} cases ({repo} from the repo, {len(cases) - repo} synthetic)")
