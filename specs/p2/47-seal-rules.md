# P2.47 — Seal rules: refuse changes to a record by its stored state, and prior-value functions in validation rules

> **Status:** 🟡 Built (2026-12-15), in the combined p10 PR, awaiting review. Amended by p10/08 R43 (2026-12-16): `seal-rules` gains `allowErasure`, an anonymizing erasure passes a rule that allows it, and a delete erasure is judged as a delete (R7, R9) with the confirmer's override permissions. (Drafted 2026-12-15.) Security slice: it decides who may change which records, and
> adds a permission and a pipeline stage. Craig reviews the spec; the reviewer bot reviews it too.
> **Repos:** kn-protocol, kn-core (`core-metadata`, `core-authz`, `core-formula`, `core-model`),
> kn-sdk-rust (`kn-audit`), kn-sdk-web (`@kn/formula`, `@kn/blocks` client rules), kn-shell
> (setup pages), kn-dev (acceptance, inventory) · **Extractor session:** the session that adds this
> file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has no stored-state refusal: its validation
> rules see only the merged record, and its approval lock is the only record freeze. This spec
> reads Kelta Next's own pipeline (kn-core `core-metadata/src/pipeline.rs`, `lock.rs`, `rules.rs`) as
> audited at `origin/main` `2112f4cbd`.

"Spec pN/NN" names another slice and its terms are used as defined there: p2/26 (validation
rules), p2/05 (unique constraints), p2/11 (audit), p2/36 (bundles), p2/37 (git workflow), p9/03
(tree scope) and p3/11 (approvals, whose pending-approval lock this spec must not be confused with).

## 1. Scope

Inventory rows: new `core.metadata.seal-rules`, `core.formula.prior-value`.

**The jobs.** A tenant needs some records to stop changing once they reach a state: a signed
agreement, an issued invoice, a released payroll result, a closed period, a published price
version. Today a validation rule cannot do it: it sees only the record as it would be after the
write, so a rule that refuses edits to a sealed record also refuses the write that seals it, and
no formula function reads the stored value. The only freeze is the approval lock (spec p3/11),
which lasts while an approval is pending. A tenant that wants a seal must install a module with a
`beforeUpdate` hook. That is a code release for a generic job.

**What this slice makes work.** Two parts, separable but designed together.

1. **Seal rules.** A new config type `seal-rules` (a child of a collection, as `validation-rules`
   is). A seal rule names a condition over the *stored* record. While the stored record satisfies it,
   an update or delete is refused (`409 RECORD_SEALED`) except for the fields the rule allows, and
   unless the caller holds the override permission, whose use is audited. The write that makes the
   condition true is not refused, because the condition is judged on the stored record, not the
   result of the write. It holds against API callers, flows, approvals, bulk jobs and cascades.
2. **Prior-value functions in validation rules.** `PRIORVALUE(field)` and `ISCHANGED(field)`, so a
   rule can compare the stored and the new value (a counter that never decreases, a closed period
   that never reopens, a status that cannot return to draft). Rules only; every other formula
   surface refuses them.

Part 1 does not need part 2, and part 2 does not need part 1. Part 1 is the larger value and the
larger risk.

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/seal-rules.spec.ts` and
`acceptance/api/tests/validation-rules.spec.ts` (new cases).

## 2. Behavior

There is nothing to keep from the reference. The rules are new.

### Seal rules

| # | Rule |
|---|---|
| R1 | `seal-rules` is a config type with natural key `collectionId:name`, a master-detail child of `collections` (as `validation-rules`, spec p2/26), `moduleWrite: user`, writable with `CUSTOMIZE_APPLICATION`. Attributes: `collectionId`, `name`, `description`, `active` (default `true`), `condition` (a boolean formula over the collection's own fields, required), `operations` (a non-empty subset of `update`, `delete`; default both), `allowedFields` (field names that may still change while sealed, default none), `overrideBy` (a permission name from the `permissions` catalog, default none), `errorMessage` (1–1000 characters, served as written). An inactive rule is skipped everywhere. |
| R2 | A collection may hold at most `metadata.seal-rules.max-per-collection` rules (a setting, seeded default 10, spec p2/40). A system collection takes none (`400 systemCollection`). |
| R3 | `condition` is compiled on save with the formula language of spec p2/26 and must return a boolean or null (`400 FORMULA_INVALID` at `condition`, `meta.diagnostics`, as for a validation rule). It may not read a protected field (`PROTECTED_FIELD`, as rules do). A null result is "not sealed". `PRIORVALUE` and `ISCHANGED` are refused in it (part 2, R16). |
| R4 | A field a seal rule's `condition` or `allowedFields` names cannot be deleted (`409 IN_USE`, `x-kn-ref` `onDelete: restrict`). `allowedFields` names fields of the same collection (`400 reference` otherwise) and never a system field other than the audit stamps. |
| R5 | **Judged on the stored record.** On an update or a delete, after the row is loaded under its lock (`pipeline.rs` `update_admission` and `delete_if`, where `lock_check` runs today) the active rules whose `operations` include the write are evaluated against the **stored** record. A rule is *matched* when its condition is true. The check runs at admission, before the field stages, so a refused write changes nothing and costs no validation. |
| R6 | **A write that matches no rule is unaffected.** In particular the write that makes a condition true is judged on the record before it, so it passes. A create is never refused by a seal rule. |
| R7 | **Matched and not overridden.** A delete is refused with `409 RECORD_SEALED`. An update is refused with `409 RECORD_SEALED` unless every field the write changes is in the matched rule's `allowedFields`; with several matched rules, a field must be allowed by **all** of them. A write that changes nothing is a no-op as today (no refusal, no version). |
| R8 | The refusal is a conflict like `RECORD_LOCKED`, `meta`: `rule` (the first matched rule by name), `collection`, `fields` (the changed fields that were not allowed; absent on delete). `detail` is the rule's `errorMessage`. It is not a field error, so no pointer. |
| R9 | **The override.** A rule's `overrideBy` names a permission. A caller whose profile holds that permission (and no other permission, `MODIFY_ALL_DATA` included, §5 Q2) passes the rule: the write proceeds through the normal stages. With several matched rules, the caller needs the override of **each** (a rule with no `overrideBy` cannot be overridden). A caller who needs an override but lacks it gets R7's refusal, and the refusal never says which permission would pass. |
| R10 | **Every override that is used is audited**: an `audit: true` event `record.seal-overridden` (category `record`, severity `warning`, lane `ordinary`) with the collection, the record id, the rule names, the changed fields and the actor, written in the write's transaction, so it commits with the write and rolls back with it. A refusal is not audited by this slice (a refused write rolls back its transaction, so an audit row in it would roll back too; spec p2/11 has no out-of-transaction path for it, §5 Q4). |
| R11 | **Who is bound.** Every actor is bound: users, guests, flows (`change source` `WORKFLOW`), approvals, bulk jobs and cascade deletes and clears. A flow that writes a sealed record is an ordinary caller with the run's user's grants (p3/06). A cascade that would delete or clear a sealed child is refused as one write (`409 RECORD_SEALED`) and rolls the whole cascade back. The one exemption is `Actor::Platform` for the platform's own infrastructure writers (the outbox relay, migrations, the job queue's claim): they never touch tenant records through the pipeline. A tenant import (`Import` source) is bound. |
| R12 | **Seals compose with a system-maintained field.** A tenant seals by a flag only a flow may write (a `systemMaintained` field set by `record.update` with the field named literally, p3/06 C5) and allows that flag in `allowedFields` where a controlled reopening is wanted. The flag is then writable by that flow alone, and an ordinary caller cannot clear it. The spec does not make the flag special: any field may be in `allowedFields`. |
| R13 | **Order with the other refusals.** `RECORD_SEALED` runs after the owner scope's `404`, the personal reach and the placement checks, and before the stale-write precondition (`412`), the approval `RECORD_LOCKED`, field permission refusals and validation. So a caller who cannot see a record gets `404` first; a caller who can see it and cannot change it gets `409 RECORD_SEALED` before it learns anything about its body. |
| R14 | **Evaluation limits.** A condition evaluates with the formula limits of rules (spec p2/26) and the stored record's values the caller may read. A field the caller may not read (field security) is evaluated as the **stored value** for the seal decision (the seal is a fact about the record, not about the caller's view), and `meta` never carries a field value. An evaluation error refuses the write with `409 SEAL_RULE_ERROR` and names the rule (fail closed). |
| R15 | **A seal rule is a security change.** Writing, activating, deactivating, relaxing or deleting one is a **security-grade config change**: it needs `CUSTOMIZE_APPLICATION`, is an *access attribute* for config plans (spec p2/31 R21, R49: the change is classed as an access change, so a plan that creates, relaxes or deletes one is a destructive step and a git apply needs the signed approval, spec p2/37 R10; the local spike of 2026-12-15 showed profile grants and flows classed this way, the implementer confirms the class for this type), and emits the audit event `seal-rule.changed` (category `config`). |

### Prior-value functions

| # | Rule |
|---|---|
| R16 | `PRIORVALUE(field)` returns the stored value of `field` and null on create; `ISCHANGED(field)` returns true when the write sets `field` to a value different from the stored one, and on create when `field` has a value. `field` is a literal field name of the rule's collection (not an expression). Both are valid **only** in a validation rule's `errorConditionFormula`. Every other formula surface (`applicableWhen`, derived fields, rollups, approvals conditions, view conditions, `POST /api/formula-checks` without a rule context, seal rule conditions; a lifecycle transition's `guard` of spec p10/01 is a rule condition and accepts them) refuses them with `400 FORMULA_INVALID`, `meta.diagnostics[].code` `PRIOR_VALUE_UNAVAILABLE`. |
| R17 | `PRIORVALUE(field)` has the type of `field`. A protected field is refused (`PROTECTED_FIELD`). Naming `field` counts as a read of it for the rule's read closure, field security and the delete guards, as a plain reference does. |
| R18 | The rule hook gets the before image: `RuleHook::check` takes `before: Option<&Record>` (today only the merged `after`); the pipeline already holds it in `Pipeline::rules`. On create it is `None`. |
| R19 | Rules still skip platform writers (except approvals) and `skips_rules` requests, unchanged. A rule using prior-value functions follows the same skip. |
| R20 | **Clients.** The client rules evaluator (`@kn/blocks` `clientRules`) skips a rule that uses a prior-value function (it has no stored record); the server evaluates every rule regardless (spec p2/26). |
| R21 | The formula engine's parity surfaces are updated together: Rust builtins, the shared vectors, the wasm wrapper and the `@kn/formula` TypeScript package. A prior-value function evaluated outside a rule is a compile error in every one of them. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A new refusal code `RECORD_SEALED` (409) and `SEAL_RULE_ERROR` (409), next to `RECORD_LOCKED`. The approval lock's name and code are unchanged. | Yes | One code per refusal a client can act on. The names differ on purpose: a *lock* is the approval lock (pending, temporary); a *seal* is a state of the record's own data. |
| C2 | A new system permission `OVERRIDE_SEAL` (catalog entry, `setupGrade: true`, `dataActions` empty, held by no ordinary profile), used by a rule's `overrideBy` as the recommended default. A rule may name any catalog permission instead. | Yes | Overrides are data (rule 1): which permission opens a seal is a tenant's choice. |
| C3 | The record write admission gains a fact: the profile's held permission names (`WriteAdmission.permissions`), computed in `core-authz` and carried in the admission facts. | no | The pipeline has no generic "does the actor hold permission X" check today (only `dataActions`-derived owner exemption). |
| C4 | `RuleHook::check` takes the before image; a rule may call `PRIORVALUE`/`ISCHANGED`. The function is a closed-enum builtin, not a host function (there is no production function registry). | no | See R18, R21. |
| C5 | Two new settings: `metadata.seal-rules.max-per-collection` (R2) and none other. No behavior is a code constant a tenant could want different (CLAUDE.md rule 1). | no | — |

## 4. Not ported

Nothing. A module's `beforeUpdate` hook remains the way to express a seal that depends on other
records (a parent's status, a count); a seal rule's condition reads the record's own fields only.

## 5. Open questions

For Craig. Each has my recommendation.

1. **Where do seal rules live?** A child config type `seal-rules` (R1; diffs per rule in git, a
   setup page like validation rules), or an attribute `seals` on the collection (one fewer type).
   *Recommend the config type*: it follows `validation-rules`, whose per-item plan, history and
   grants are already built, and a git review of one rule is a one-file change.
2. **What opens a seal?** (a) A named permission per rule (R9, C2), (b) `MODIFY_ALL_DATA` always,
   (c) both. *Recommend (a) alone*: `MODIFY_ALL_DATA` is "owner-exempt", not "can break a seal",
   and a seal that any administrator passes without trace is weaker than the job needs. A profile
   that should pass gets the permission explicitly, and the use is audited (R10).
3. **Do seals bind flows and cascades?** R11 says yes. A flow that must reopen a record does so by
   writing an allowed field (R12) or by running as a user who holds the override. *Recommend yes*:
   a seal that a flow can bypass is not a seal. The cost: deleting a parent with sealed children is
   refused as a whole; document it in the error `detail`.
4. **Audit the refusals?** R10 audits only a used override because a refused write rolls back its
   transaction. Auditing refusals needs an out-of-transaction enqueue (`records.ancestor-read` is
   the pattern). *Recommend deferring*: the `409` is visible to the caller and the request log; add
   it only if a tenant needs a refused-attempt trail.
5. **Cross-record conditions** (a sealed child while its parent is closed). Out of scope (§4):
   *recommend* a module for now; a later slice may add a related-field read to the condition.
6. **Prior-value functions with seal rules.** R3 refuses them in a seal condition, since a seal is
   a fact about the stored record. Confirm.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R4 | `seal-rules.spec.ts › the config type, its limit and its references` | `acceptance/api` (black-box) |
| R3 | `seal-rules.spec.ts › a bad or protected-field condition is refused` | black-box |
| R5, R6 | `seal-rules.spec.ts › the write that makes the condition true passes, the next write is refused` | black-box |
| R7, R8 | `seal-rules.spec.ts › allowed fields pass, others and delete are refused with the conflict` | black-box |
| R9, R10 | `seal-rules.spec.ts › an override passes and is audited; a caller without it is refused` | black-box |
| R11 | `record-tools.spec.ts › a seal blocks the flow until it reopens the record through a system-maintained flag`; `approvals.spec.ts › a seal rolls back the approval decision and its field updates`; `bulk-jobs.spec.ts › a sealed row fails alone on bulk update`; `seal-rules.spec.ts › a sealed child rolls back the parent cascade` | `acceptance/automation`, `acceptance/api` |
| R12 | `record-tools.spec.ts › a seal blocks the flow until it reopens the record through a system-maintained flag` | `acceptance/automation` |
| R13 | `seal-rules.spec.ts › a seal is judged before the stale-write check`; `records_it::seal::a_seal_write_makes_a_stale_pod_retry` | `acceptance/api`; kn-core DB test |
| R14 | `core_metadata::seal::tests::unreadable_field_is_judged_stored`, `…::evaluation_error_fails_closed` | kn-core unit |
| R15 | `seal-rules.spec.ts › changing a rule is audited as a seal-rule change`; `seal-rules.spec.ts › relaxing a seal rule is a destructive plan step` | `acceptance/api`, `acceptance/config` |
| R16, R17 | `validation-rules.spec.ts › PRIORVALUE and ISCHANGED`; `core_formula::tests::prior_value_only_in_rules` | black-box; kn-core unit |
| R18, R19 | `core_metadata::rules::tests::rule_sees_the_before_image`, `…::platform_actor_skips_prior_value_rules` | kn-core unit |
| R20 | `clientRules.test.ts › a prior-value rule is skipped` | kn-sdk-web unit |
| R21 | `core-formula` shared vectors (`shared-parity.vectors.json`) run by Rust, wasm and TypeScript | unit, three runtimes |
| C1–C3 | `errors.yaml` check; `core_authz::compiler::tests::bundle_is_unchanged` (snapshot, unchanged); `core_authz::compiler::tests::held_permissions_are_a_fact` and `core_metadata::admission::tests::held_permissions_are_a_fact` | kn-protocol, kn-core |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/seal-rules.v1.schema.json` (new), the `collections` config type's
children list, `errors.yaml` (`RECORD_SEALED`, `SEAL_RULE_ERROR`, the formula diagnostic
`PRIOR_VALUE_UNAVAILABLE`), `schemas/events/event-types.v1.yaml` (`record.seal-overridden`,
`seal-rule.changed`, with `examples/audit.*.json`), `metadata/system/records/permissions.json`
(`OVERRIDE_SEAL`), the OpenAPI components for the new resource, and the generated types
(`pnpm generate`). kn-sdk-rust: `kn-audit` catalog and typed details. `kn-core/c/core-formula`
vectors and the wasm package. A migration for the `seal_rule` table; the collection `definition
version` bump on a rule write (as `validation-rules`).

## 8. Docs to update

`kn-core/CLAUDE.md` package map and test list, `kn-core/docs/config-types.md`, `errors.md`,
`system-collections.md`, `kn-sdk-web` formula docs, `inventory/features.yaml` (two rows), the
specs index in `specs/p2/README.md`, this status line. A **security PR**: it changes `core-authz`
(listed in `.github/security-paths.yaml`) and the write pipeline, so it waits for Craig's review.

## 9. Implementation notes (2026-12-15)

Where the build settled what the draft left open; none changes a rule's meaning.

- **R9, which rules need the override.** The caller needs the `overrideBy` permission of every
  *blocking* matched rule: a matched rule whose `allowedFields` cover every field the write changes
  does not block, so it asks for no override. A matched rule with no `overrideBy` blocks for
  everyone.
- **R5, a write with no body.** An admission with no body (`Pipeline::admit_update`, a credential
  test that writes a record's state as an update would) cannot say which fields it changes, so it
  counts as changing every field, and it cannot be audited as an override: a sealed record answers
  `409 RECORD_SEALED` to it whoever asks.
- **R7, "changes".** A field counts as changed when its body value differs from the stored JSON
  value; an unequal spelling of an equal value (`1` and `1.0`) counts as a change, which fails
  closed.
- **R2.** `400 systemCollection` is the code of the `collectionId` field error; the limit is
  `409 SEAL_RULE_LIMIT` (`meta.limit`), both in `errors.yaml`.
- **R4.** `allowedFields` names an active, served field of the collection; the audit stamps are
  such fields. `overrideBy` is checked for the shape of a permission name only: a name no profile
  holds overrides for nobody.
- **R9, who holds `OVERRIDE_SEAL`.** The core seed grants it to System Administrator, as
  `MANAGE_EGRESS` is; it is `serviceGrantable: false` and `delegationGrantable: false`, so a
  module or a delegated token never carries it.
- **R15, the access class.** `active`, `condition`, `operations`, `allowedFields` and `overrideBy`
  are `"access": true` attributes of the type, so a plan that creates or changes one is
  destructive; a delete always is.
- **R20.** The form skips a rule whose formula names `PRIORVALUE` or `ISCHANGED` before it
  compiles it.
- **R21.** `Engine::compile_rule` rewrites the two functions at compile time to reads of the
  private names `__prior__<field>` and an internal comparison (not in the public function list),
  so the evaluator, the shared vectors' `evalRule` and `validateRule` ops and the wasm run the same
  code. The vector count goes 365 to 384; the wasm package and its manifest are rebuilt by the CI
  `Formula WASM` job.
- **Setup:** the shell exposes a dedicated Seal rules list and create and edit forms.
  A module package may ship seal rules like validation rules:
  `plan::packaged_rules` covers both types.
