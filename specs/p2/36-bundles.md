# P2.36 — Bundles

> **Status:** ✅ Built 2026-11-07: kelta-io/kn-protocol#135, kelta-io/kn-core#152, kelta-io/kn-sdk-web#62, kelta-io/kn-shell#72 and kelta-io/kn-dev#376, #384 (the sample bundle); its cases ran in the Phase 2 gate that passed on 2026-11-11 ([p2/39](39-source-candidate-gate.md)). Decisions recorded (Craig, 2026-11-06).
> **Repos:** kn-core, kn-protocol, kn-shell, kn-sdk-web, kn-dev · **Extractor session:** spec
> extractor for slices 31, 36, 37, 2026-11-06 · **Implementer session:** unassigned; this
> extractor read the Java and must not implement this slice.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Trust the code at
> that SHA over any doc.
> **Audited Next sources (origin/main, 2026-11-06):** kn-core `c30839a`, kn-protocol `16ebb01`,
> kn-shell `94c8897`.

Reference paths: `PIS` = `kelta-worker/src/main/java/io/kelta/worker/service/PackageImportService.java`,
`PUI` = `kelta-ui/app/src/pages/PackagesPage/PackagesPage.tsx`, `PKD` =
`docs/authoring/packages.md`.

## 1. Scope

Inventory rows: `core.tenancy.packages`, `core.tenancy.tenant-templates`.

A bundle is the config tree of p2/20, compressed, with a small manifest and optional seed
records. The packages page imports one: upload, see the plan, apply. Rows a bundle installs carry
provenance `bundle:<name>`, so an upgrade keeps a tenant's edits. Samples, templates and
installable packages are all bundles. `acceptance/config/` moves. p2/31's engine does the work;
this slice adds provenance stamping, seed records, the file container and the page.

### What exists today

`core_metadata::provenance` has `decide`, `removal`, `Ownership`, and `package_provenance` already
accepts a `bundle:<name>` key. `package_resource` and `package_install` are the tables, with
`(tenant_id, package_key, resource_type, natural_key)` unique. There is no bundle code, no seed
record code, and the setup bundle has no packages page. The reference's templates are three
JSON packages (`examples/templates/{crm,applicant-tracking,inspections}`) installed by a CLI line,
each with collections, fields, layouts, one flow, list views, one dashboard and 46–48 seed rows.

## 2. Behavior to keep

| # | Rule | Reference / Next |
|---|---|---|
| R1 | A bundle file is a gzip-compressed POSIX `tar` named `*.kn-bundle.tgz`. It holds `bundle.json`, a sealed config tree under `tree/`, and optional seed records under `seed/`. Nothing else: no symlink, hard link, device, absolute path or `..` entry. A path no ustar name and prefix can hold (an escaped key triples each upper-case letter, so an export meets one) comes in a pax extended header (type `x`) right before its entry, whose one record is `path`; any other pax record, a global header (`g`), or a pax header with no regular file after it is refused. | PUI:190 `.json` upload; README row 36 |
| R2 | `bundle.json` is closed: `{formatVersion: 1, name, version, title, description?, requires: {platform?, bundles?: [{name, version}]}}`. `name` matches `^[a-z][a-z0-9-]{0,62}$`. `version` is semver. `requires.platform` is a semver range against the running Core package version. | README row 36 |
| R3 | Unpacking happens at the client, never on the server: the browser (`DecompressionStream`) and the CLI unpack to a file set, and send p2/31's `files` plus `bundle`. The server receives no archive. | D1. Rule 2: no binary route under `/api` |
| R4 | The client bounds unpacking before it trusts anything: at most `bundle.max-unpacked-bytes` (default 33554432) and `bundle.max-files` (default 40000), checked while it reads, so a gzip bomb stops early. The server repeats its own bounds (p2/31 R45), whatever the client did. | Next. Reference had no limit of its own |
| R5 | A bundle's tree is `merge` mode: a bundle never deletes what it does not name, in a first install. The tree must be sealed; its manifest and hashes are checked. Any file of `tree/` not in the inventory refuses the bundle. | p2/31 R1, R2 |
| R6 | `POST /api/admin/config/plans` and `…/applies` take an optional `bundle: {manifest, seed}`. With it, the plan decides each item with `provenance::decide` against `package_resource` rows of key `bundle:<name>`, using p2/31 R12's form comparison as its "content differs" test, since a tree form has no `provenance::content_hash` (that hash holds ids): absent and no provenance is `create`; present without provenance is `adopt` (recorded, never written, and the plan lists it as a conflict for a human to see); provenance unedited and content differs is `update`; tenant changed it is `keep-modified`; tenant deleted it is `keep-deleted`. | `provenance::decide`; PKD:6-8 re-apply safely; reference bug 28: a same-named collection was skipped and seeds failed |
| R7 | An upgrade (same `name`, other `version`) also lists items the old version had and the new one lacks. The rule is `removal`: `CREATED` and unedited is `delete` (destructive rules of p2/31 apply), anything else is `orphan`, kept and listed. | `provenance::removal` |
| R8 | A downgrade or a re-install of the installed version is allowed and planned the same way. `package_install` always holds what was last applied. | Next |
| R9 | Apply stamps `package_resource` for every created, updated or adopted item (an `adopt` writes this row and nothing else), with `content_hash` from `provenance::content_hash` and `ownership` `CREATED` or `ADOPTED`, and upserts `package_install` with `bundle:<name>`, `version` and the bundle hash, in p2/31's one transaction. | Next p2/08 Handoffs |
| R10 | `requires` is checked at plan: an unmet platform range or a missing or older required bundle is `422 BUNDLE_REQUIREMENT_UNMET`, naming it. There is no automatic install of a dependency. | README row 36 |
| R11 | A bundle row the tenant has not edited stays outside the tenant's tree (p2/08 `in_tree`); once edited it is in the tree. `in_tree` and `package_provenance` need no change. Export's package check compares only `core` and `module:` keys with the binary (p2/20 annex step 3); a `bundle:` row in `package_install` is not a deployment mismatch. | p2/20 annex §2 |
| R12 | A bundle's tree may not contain a type whose items a tenant cannot write (p2/31 R7), and never secrets, users, history or personal items. Profiles and grants are allowed and appear in the plan's `access` section (p2/31 R21). | Q2; reference templates held no profiles |
| R13 | A seed record is one JSON file at `seed/<collection>/<encoded-key>.json`: `{"key": "<seed key>", "attributes": {...}, "relationships": {"<field>": {"collection": "<c>", "key": "<seed key>"}}}`, encoded as p2/20 encodes item keys. Only seed keys name other seed records: a bundle has no ids and no lookups by a business attribute. | PIS:1096-1108; reference `key[]` and `references` |
| R14 | Seed records are insert-only and are written once. `provenance::decide` per record: present is `keep`, deleted by the tenant is `keep-deleted`, never recreated, on install or upgrade. They are never updated, even when the bundle's text changes. | PIS:1096-1108 insert-only |
| R15 | Seed records run through the record engine as the caller, on a fresh evidence pipeline, never the apply's clone, whose pinned principal ends with its transaction, after the config transaction has committed and the local echo has updated this pod's registries: a collection the bundle just created is not in a registry before that (rule 3). A retry waits out `converging` inside the deadline. | Rule 3; `CedarPermission` |
| R16 | Seeds are one transaction, on their own. Their failure leaves config applied, answers `200` with `meta.outcome: "seed-failed"` and the error, marks the apply row `partial`, and a repeat of the same bundle finishes the job: a seed record still to create is a step of a bundle plan, so that plan is not empty (p2/31 R38). | PIS:1231 section-level atomicity; D2 |
| R17 | A seed record's id is derived: UUIDv5 of a fixed namespace with `bundle name`, collection and seed key, so references resolve without a lookup and a repeat cannot duplicate a row. Its provenance row is written in a later control-plane transaction, so no control-plane write joins the record's transaction (spec p8/01 S4); a repeat that finds a row with no provenance records it. | p8/01 S4 |
| R18 | A bundle that a seed-less user wants: `--no-seed` and an unchecked box skip `seed/`. The tree still installs. | PKD jobs; reference always seeded |
| R19 | Plans count seed records to create and keep. A seed record's values are not shown. | PUI:785-810 counts |
| R20 | Plan and apply admission are p2/31's. Seed writes also need the record write permissions of each collection, checked by the pipeline. `config.managed-by-git` at `block` refuses a bundle (p2/37 R15). | PC:52-65 |
| R21 | `kn config bundle pack --dir D --name N --version V --out F` builds a bundle from an exported tree and a `seed/` folder, deterministically: sorted entries, zero mtime, uid and gid, fixed mode, gzip with no name or time, so one input gives one file hash. | ci/templates-roundtrip-check.sh:12-22 |
| R22 | `kn config plan` and `apply` take `--bundle F` instead of `--dir`. | CLI:241-293 |
| R23 | The packages page is `/setup/packages`, in the setup bundle: upload, plan shown with destructive steps and conflicts apart, a seed checkbox, apply, result. A destructive plan needs an explicit tick. An apply is impossible while the plan is stale or blocked. History comes from `GET /api/admin/config/applies`. | PUI:673-967; reference bugs 6, 8: apply not blocked, failures hidden |
| R24 | Export is a button on the same page: it calls p2/20 and packs a bundle in the browser with no seeds. | PUI export tab |
| R25 | A new tenant starts from a bundle by applying one after it is created: the first admin signs in and imports it. No provisioning change. | Reference offered no template at tenant creation, TenantsPage.tsx:240-247; `core_tenancy::provision` |
| R26 | Samples live in kn-dev `samples/<name>/` as a tree and `seed/`, are packed by CI with R21 and attached to the release. Generic only: no tenant, customer or brand (rule 0). Staging imports one per release (README → Staging). | examples/templates; rule 0 |
| R27 | Sample tests: install gives the seed counts; a second apply plans empty; the sample's tree applied as an authored `merge` tree to an empty tenant, with no `bundle`, exports byte-identical to its items: an unedited bundle install exports nothing, so that is the round trip that tests anything. | ci/templates-install-check.sh:14-34 |
| R28 | (Craig 2026-11-23) The packages page sends a plan or apply again when it is answered `503` with `Retry-After` (`SCHEMA_BUSY` and `DATABASE_BUSY` roll back, p2/31 R41), in the HTTP client's read-retry window: at most 3 more sends, each after the `Retry-After`, capped at 10 s (p1/11 → Retries). A repeat of an apply that did commit fails `PLAN_STALE` on its digest, so nothing applies twice. A `503` without `Retry-After`, or still busy after the window, shows as the error. | Phase 5 gate diagnostic 3: a destructive apply answered `503` under load |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | `tar.gz` with a manifest replaces one JSON package file. | yes | One format; a tree is many files |
| C2 | Unpacking moves to the client. | yes | No archive parser, gzip bomb or binary route on the server, and rule 2 holds |
| C3 | An install is an atomic plan and apply; seeds run after, on their own. | yes | Reference partial writes; rule 3 forces the second step |
| C4 | Provenance decides conflicts; `skip` and `overwrite` modes go. | yes | A tenant's edit is kept by default, and upgrades work |
| C5 | Uninstall is not offered. An upgrade removes what a version dropped; `removal` is ready for Phase 6's module uninstall. | yes | The reference had none either |
| C6 | Package history moves to `config-applies`, with the actor. | yes | Reference bug 13 |
| C7 | Seed references name seed keys, not a business attribute. | yes | Reference bug 28; an ambiguous parent failed the section |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `package`, `package_item`, `package_history`, `platform_instance` tables | `package_resource`, `package_install`, `config-applies`; source identity is not portable | p2/20 C2 |
| Flows, dashboards and page layouts in the three templates | Their config types are not in Phase 2 or arrive with 34; samples gain them when the types exist | README; p2/20 R1 |
| Conflict mode control | C4 | Reference UI had none either, PUI:176-185 |
| Remote push to another cluster | A CI job with that environment's PAT, 37 | PKD |

## 5. Decisions

No open questions.

**Q1. Which samples ship in Phase 2?** **Decided (Craig, 2026-11-06), as recommended.** One sample, `crm`, ported without its flow and
dashboard, which is enough for the staging check and the install tests. Applicant tracking and
inspections follow when flows and dashboards exist; each is a data change. Not chosen: all three
now, with less in each.

**Q2. Should a tenant be creatable from a bundle in one step?** **Decided (Craig, 2026-11-06), as recommended.** No. The first admin imports it
after signing in (R25). The reference has no such step, and a platform admin applying config inside
a tenant needs an actor p2/31 does not allow.

## 6. Test map

Draft cases are in `acceptance/config/tests/bundles.spec.ts`, tagged `forSlice('p2/36')`, and the
page's in `acceptance/config/tests/packages-page.spec.ts` as a list of required cases until
the page exists. `unit` names are required tests.

| Rule | Test | Where |
|---|---|---|
| R1, R2, R4 | `@kn/sdk bundle::rejects_links_and_traversal`, `::stops_a_gzip_bomb_early`, `::manifest_is_closed` (the browser's reader); `kn config_export::bundle::tests::rejects_links_and_traversal`, `::stops_a_gzip_bomb_early`, `::manifest_is_closed`, `::a_bundle_tree_must_be_sealed` (the CLI's) | unit (kn-sdk-web, kn-dev) |
| R3, C2 | `tests/bundles.spec.ts › the server takes files, not an archive` | black-box |
| R5, R12 | `tests/bundles.spec.ts › a bundle tree must be sealed`, `› a bundle never deletes on first install` | black-box |
| R6, R9, R11 | `tests/bundles.spec.ts › installed rows carry provenance`, `› an unedited row is not in the tree`, `› an existing row is adopted and listed` | black-box |
| R6, R7, C4 | `tests/bundles.spec.ts › an upgrade keeps a tenant edit`, `› an upgrade removes what the version dropped` | black-box |
| R8 | `core-config plan::tests::bundles::reinstall_and_downgrade` | unit |
| R10 | `tests/bundles.spec.ts › an unmet requirement is refused` | black-box |
| R13, R14, R17 | `tests/bundles.spec.ts › seed records are created once`, `› a deleted seed record is not recreated`, `› seed references resolve by seed key` | black-box |
| R15, R16 | `tests/bundles.spec.ts › seeds reach a collection the bundle created`; `core-config plan::tests::bundles::seed_failure_is_partial_and_resumable` | black-box, unit |
| R18, R19 | `tests/bundles.spec.ts › a bundle installs without its seeds` | black-box |
| R20 | `tests/bundles.spec.ts › bundles need setup permissions` | black-box |
| R21, R22 | `tests/bundles.spec.ts › pack is deterministic`, `› the CLI imports a bundle`; `kn config_export::bundle::tests::tars_match_the_vectors`, `::a_pack_is_deterministic_and_reads_back` | black-box, unit |
| R23, R24, C6 | `tests/packages-page.spec.ts` | black-box (browser) |
| R28 | kn-shell `packages.test.tsx › a busy apply with Retry-After is sent again and applies`, `› a plan or apply still busy after the window shows the error`, `› retryBusy retries only a 503 with Retry-After, at most MAX_READ_RETRIES times` | unit (kn-shell) |
| R25, R26, R27 | `tests/bundles.spec.ts › a sample installs into a new tenant and round-trips` | black-box |

## 7. Contracts touched

kn-protocol: `schemas/config/bundle.v1.schema.json` (manifest, seed record), the `bundle` member of
`config-plan.v1`, plan actions `adopt`, `keep-modified`, `keep-deleted`, `orphan`, error
`BUNDLE_REQUIREMENT_UNMET`, `bundle.*` client settings, UUIDv5 namespace and vectors for R17 and
R21. kn-sdk-web: the bundle reader and writer. kn-shell: the `/setup/packages` route and page. No
new table.

## 8. Docs to update

kn-core `docs/metadata-package.md`, kn-dev `samples/README.md`, `acceptance/config/README.md`,
`specs/ops/homelab-staging.md` §6, inventory rows when built, this status line.

## Design calls

- **D1. No archive on the server.** Every other choice puts a decompressor and a binary route
  behind `/api`; this one costs a small reader in `@kn/sdk` and the CLI.
- **D2. Seeds apart from config.** Rule 3 means a new collection is not served until the
  transaction commits and the registry updates. One transaction would need a registry bypass; a
  resumable second step needs none.
