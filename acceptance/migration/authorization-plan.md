# P7.01 authorization acceptance plan

This plan extends the existing synthetic artifact-to-target and identity rehearsals for the approved [tenant converter](../../specs/p7/01-tenant-converter.md). Its first increment covers custom profile CRUD and exact field grants for mapped tenant-owned data collections. Craig approved this design on 2026-12-26. The planned cases have not been implemented or executed. The tenant remains PROVISIONING. The full authorization gate still requires actual routed KN API evidence on both topologies after explicitly approved isolated activation.

## Fixture and independent oracle

Use the exact tagged V227 Flyway replay in `support/source-fixture.mjs`, including the selected and unrelated tenant. Add authorization-specific fixture rows without changing the existing narrow identity and physical tests. Seed two custom profiles (Reader and Writer), one API-only profile and one profile with neither API nor record grants. Use existing synthetic users, stable mapped root assignments, credential and PAT fixtures; add distinct synthetic users where needed. Use two imported data collections with mapped field identities and ordinary writable fields (one unrestricted, one VISIBLE explicitly, one READ_ONLY, one HIDDEN), a lookup to the second collection, two records with different mapped owners, and an empty imported collection. For the first increment, use only fixtures whose owner references are already proved by the physical mapper; exercise owner-sensitive cases in the owner-rebinding increment. Include system collections in negative and explicit catalog read checks, not source target grants guessed by name.

Extend `support/identity-target-rehearsal.mjs` to independently decrypt the actual source artifact and derive expected selected profile, grant, collection, field and receipt identities from its authenticated map. The source oracle is a literal decision table derived from tagged Cerbos generation, not converter-produced results. Preserve source grant IDs, audit actor dispositions and clocks. Target readback checks exact positive system and CRUD/field rows, private grant receipts and independent compiled authorization decisions at the committed revision using existing core authorization components. Inspect installed package seed grants independently. PROVISIONING prohibits normal routed authentication, so an internal compiled decision is only synthetic projection evidence.

### First increment cases

| Profile / collection | Create | Read | Edit | Delete |
| --- | --- | --- | --- | --- |
| Reader / first | deny | allow | deny | deny |
| Reader / second (no grant row) | deny | deny | deny | deny |
| Writer / first | allow | deny | allow | deny |
| Writer / second | deny | allow | deny | allow |
| API-only / first (explicit all-false grant) | deny | deny | deny | deny |
| No-grant / first | deny | deny | deny | deny |

Every flag is independent; the Writer's edit-only decision must not imply read. For operations whose KN response requires read, verify no protected read response leaks. For permitted object actions, field decisions are separate:

| Field grant | Read | Create/edit field value |
| --- | --- | --- |
| Missing or VISIBLE | allow | allow |
| READ_ONLY | allow | deny |
| HIDDEN | deny | deny |

For otherwise denied object actions, no field grant authorizes the object. Test collection CRUD and field decision evaluation independently, then full effective decisions. After isolated activation becomes authorized, exercise normal API list/get/create/edit/delete, sparse fields, relationships/includes, filter, sort and aggregate paths; hidden fields and write-only actions must not leak via projection, error or alternate query. Apply p2/24 field policy to lookup target exposure, not merely source value presence. Validate an ungranted collection denies action even if a same-named collection or field exists in the unrelated tenant.

| Negative or integrity case | Expected result |
| --- | --- |
| Missing, foreign-tenant or duplicate profile/collection/field identity; field references a different collection; grant's tenant disagrees with reference | Authenticated source plan refuses before target writes. |
| Physical dataset absent, system/module-owned collection grant lacking approved key crosswalk | Refuse dependent grant projection; no guessed mapping by name. |
| False API_ACCESS, false unknown key, granted retired MANAGE_TENANTS | Account each private disposition; no corresponding target grant, catalog mutation or platform admin. |
| True unknown/unsupported permission, MASKED or invalid visibility | Refuse plan without exposing raw names or rows in report. |
| Custom profile collides with a core/identity template, built-in source profile, any group/share/delegated/custom-rule row | Refuse first increment before applying authorization. |
| Explicit all-false object grant and VISIBLE row | Preserve configured rows and stable identity; decisions equal no-grant defaults. |
| Exact restart/resume, changed plan or manifest, concurrent conflicting run, changed/missing/extra target grant | Exact resume independently reconciles; all divergent cases refuse, no overwrite. |
| Grant write failure after prior stages; retry with original inputs | Grant effects and stage receipt roll back together. Prior exact committed stages remain PROVISIONING and reconciled; successful retry has no duplicate effects. |
| Stale policy revision/compiled snapshot, interrupted publication | No successful authorization reconciliation until exact committed revision is independently available. |
| Cross-tenant target grant/profile reference, wrong target database, wrong source digest, normal routed request during PROVISIONING | Refuse; no cross-tenant data read, grant, session or route admission. |

## Remaining matrix and approved-disposition cases

These cases are required for corresponding subsequent mappers and the full gate. Until implemented, fixtures exercising a nonempty unsupported source feature must return the documented blocker.

- **Global permissions.** VIEW_ALL_DATA reads only; MODIFY_ALL_DATA writes only, including a collection with missing/all-false direct grant. Check owner restrictions, read-only system collections, installed catalog action sets and system read/write permission lists. Include module/template resources and cross-tenant controls. Assert global permissions never create platform admin, override explicit field restrictions or create a child/root administrative role. Compare legacy route admission with target action decisions before accepting any difference.
- **Every other held system key.** For each reviewed mapping add source-positive, source-negative and target-only route/action cells. Test unrelated metadata, service/tool, job, secret, org, mailbox, billing and module surfaces relevant to that key. Confirm target package entitlement and exact expected permissions; reject unknown positive entries. Never infer capability equivalence from spelling.
- **Built-in and custom provenance.** Seed unchanged and edited legacy built-ins, a mismatched target seed with an extra positive capability, an exact-match case, and a custom same-name collision. Refuse divergent automatic adoption. Once approved reconciliation exists, require actual target seed binding receipt plus independently verified CREATED/ADOPTED provenance, exact effective grant sets and root assignment/PAT binding. Re-run the package installer and confirm no migration-time or resume-time elevation. Include module profile-template grants installed after the core seed.
- **Portal and guest.** Compare member/guest own versus other subject records, internal-user records, absent ownership and direct IDs, list and write. No user assigned to KN Guest; no accidental API access, portal identity-as-internal conversion or unintended owner-scope expansion. Review source selectable guest/portal template and intentionally tightened KN decisions before allowing them.
- **Groups and shares.** Direct user/group READ and EDIT, nonmember, denied underlying profile, revoked share, nested/cyclic membership, invalid polymorphic refs and other-tenant principals. Legacy share fallback widens record access; approving a mapper requires an equivalent reviewed model with explicit negative decisions for every other object. No profile-wide approximation.
- **Custom rules.** Active allow and deny, overlapping rules including deny precedence, matching/nonmatching/null/malformed condition, malformed deny, disabled rule, unsupported action or collection, other tenant. Any allow or deny translation that cannot be proved equivalent blocks. Disabled retention/archive requires receipt and must never grant access.
- **Delegated administration.** Source delegated user and manageable-profile scope, allowed/denied create/deactivate/reset operation, inactive scope, wrong profile/subject, empty arrays and foreign refs. Reject a substituted platform, root, subtree or global user grant; approved disposition must account for every retained entry.
- **MASKED.** Legacy masked read and denied edit contrasted with an explicit review decision. Until masking lands or specific HIDDEN loss is approved, source MASKED blocks. If a narrower disposition is approved, verify hidden read/write and alternate query denial and retain private count/receipt for the approved loss.

## Evidence and graduation

The current partial tests stay enabled as they are. Add isolated mapper tests and a dedicated synthetic authorization rehearsal only when the increment is implemented. Reuse the pinned fixture, actual converter and KN test binary from [the migration test README](README.md). Maintain source/unused target fixture integrity fingerprint, independent exact target readback, atomic stage receipt, rollback/restart, and sanitized aggregate counts for all selected, mapped, retired, blocked and verified grant rows. The full authorization test in R18 remains unselected as production evidence until the missing cases and real isolated tenant rehearsal pass. The final `authorization.spec.ts` must use actual KN bootstrapped API endpoints on both all-in-one and split topologies, including known synthetic fixture login, bearer and PAT positive and negative paths, root scopes, per-tenant reviewed portal/guest/integration permissions and cross-tenant refusals. A pre-activation compiled-policy result cannot substitute for that evidence.

## Approved authorization mapping increment

See the [P7.01 authorization crosswalk](../../specs/p7/01-tenant-converter.md#authorization-crosswalk-increment). Existing coverage and gates remain unchanged until implementation and approval.

| Dataset | Next supported synthetic projection | Still blocked |
| --- | --- | --- |
| `profile_object_permission` | Stable grant ID, valid selected custom profile and imported tenant-owned collection, four independent boolean flags, scoped receipts and direct compiled decision parity | System/shared/module resource crosswalk and unresolved owner or references |
| `profile_field_permission` | Stable grant ID, exact profile/collection/field ownership, VISIBLE/READ_ONLY/HIDDEN, field decision parity | MASKED, unknown enum, foreign or mismatched references |
| `profile_system_permission` | Existing API_ACCESS, exact false/retired dispositions and independent positive-grant-set readback | All other positive keys until capability-specific crosswalk, catalog/package and scope parity |
| `profile` (identity dependency) | Existing custom profiles, checked reserved-name collision and mapped root bindings | Built-ins, source/target grant divergence, edited/guest/portal templates and Q19 package provenance |
| `user_group`, `group_membership`, `record_share`, `profile_custom_rules`, `delegated_admin_scope` | Existing zero-row census only | Nonempty source records until approved equivalent mapping or explicit per-feature disposition |

The first increment is synthetic only and never authorizes an activation. The total mapping-required count remains 133. Independent compiled authorization evidence at the committed revision supplements grant-row readback; the later actual routed API decision matrix remains mandatory.
