# Required Phase39 follow-up: bind official gate results to execution completion

Status: implementation in review, 2026-11-03. The complete deployed Phase 2 gate remains pending.
No historical gate failure is asserted from code inspection, and no full-phase fix is claimed.

Current official host flow evaluates/writes `verdict.json` before secret scanning and EXIT
cleanup. A secret-scan hit can remove another file while leaving a clean evaluation verdict
marked passed; cleanup errors are currently logged/suppressed rather than bound to that
verdict. The aggregate evaluator only sees run verdicts, so it cannot independently discover
those later failures from its present result schema. A failing topology job and a passing
aggregate JSON must never be treated as equivalent successful phase evidence.

The separate milestone path therefore writes a non-passing provisional result, then requires
a strict host execution receipt after actual scanning and bounded explicit cleanup. The
receipt binds manifest/discovery, topology/run, workflow/source/distribution cohort and exact
provisional evaluation SHA256. Missing/mismatched/unsealed receipts cannot aggregate; false
fixture/digest/scan/cleanup checks cannot pass or be resealed green. This is milestone-only
protection; preserving old unit canaries does not prove official end-to-end ordering correct.

Before the complete Phase2 gate can be accepted, extend the official run/result contract and
host/aggregate ordering with equivalent execution-completion proof. Keep current complete
list, first-attempt test rules, source/digest checks and accepted exclusions. Add real host
failure canaries for scan1, scan2/incomplete, cleanup failure, missing/mismatched receipt and
failed second run. Do not infer scan/cleanup success from an application-test exit status,
exclude failed-output files and then declare the remaining evaluation a pass, or retry failed
cleanup into a claimed first clean run. Re-run the complete official gate after the fix with
its exact distribution/test/source provenance; milestone success never replaces that work.


The proposed fix makes all new official results provisional, applies strict scan/cleanup
ordering to the host, and verifies sealed receipt bindings in the official merge and Python
parity readers. New tests cover pending and mismatched results, failed cleanup/scan checks,
a failed second run, the real host ordering, and cross-language receipt verification. Linux
CI and the full deployed gate must still pass before this follow-up can be marked complete.
