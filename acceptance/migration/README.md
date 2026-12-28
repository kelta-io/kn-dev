# Migration acceptance (Phase 7)

This first executable suite exercises P7.01 source contract rules R1–R5, R16–R17, R22 and the read-only/no-target-write portion of the gate. It covers the initial inspection and blocked-plan interface. Real export, import, independent target verification, positive plan against a migrated KN database, authentication, module, client and rehearsal acceptance remain required as described in [P7.01](../../specs/p7/01-tenant-converter.md). A green source-contract result cannot be promoted to a migration or Phase 7 gate pass.

## Running the synthetic suite

Requirements: Node.js, Docker with local Postgres 15 fixture image (set `KN_MIGRATION_FIXTURE_POSTGRES_IMAGE` to the workflow's pinned fixture image), a local checkout containing the exact legacy commit, and the built converter binary. No real connections, credentials or snapshots are accepted; the harness provisions two fresh disposable Docker containers with unique names, dynamic loopback-only ports and randomly generated test-only credentials. The source role has read-only access with explicit SELECT grants and no object creation/write privileges, even though it has BYPASSRLS for cross-table completeness. Its selected-tenant scoping is the converter's independent responsibility. The target is a writable canary database without the KN schema, so `plan` must refuse. Both fixture containers are removed after the test or startup failure.

```sh
export KN_MIGRATION_REFERENCE_REPO=/path/to/legacy/kelta-checkout
export KN_MIGRATION_CONVERTER=/path/to/target/debug/kn-migrate-from-kelta
npm test --prefix acceptance/migration
```

The test invokes the converter directly, using the proposed tested first interface:

```text
kn-migrate-from-kelta inspect --synthetic --source-tag migration-source/v227-8c7ea76 --tenant migration-alpha
kn-migrate-from-kelta plan --synthetic --source-tag migration-source/v227-8c7ea76 --tenant migration-alpha
```

The harness supplies only `PATH`, `KN_MIGRATION_SOURCE_DSN` and `KN_MIGRATION_TARGET_DSN` to the converter process. The test-only DSN variables are never set from ambient credentials. Refusals exit nonzero and still emit the actual structured result on stdout; accepted source inspection exits zero. Reports include `operation`, `status` (`ready` or `blocked`), `migrationReady: false`, typed `blockers` (`code`), and on accepted source inspection the exact `source` identity (`tag`, `commit`, `historyKind`, `version`, `migrationCount`), and `census: { selectedTenantCount, linkedSandboxCount, tables: [{ table, selectedRows, classification }] }`. Physical collection labels are ordinal `physical.collection-N` to avoid exposing a real tenant's identifiers. The tests compare independent selected-tenant census counts and source/target fingerprints across every invocation. The current implementation must refuse unverified non-synthetic descriptors and the unimplemented mutation operations explicitly; those refusal cases must be replaced with valid stage-specific acceptance cases as the stages are implemented. They do not accept a fabricated success, any nonzero result in lieu of a specific blocker, a missing binary or skipped fixture.

## Data-only import (P7.03)

`tests/data-import.spec.mjs` imports a synthetic source into a tenant that is already configured and suspended ([P7.03](../../specs/p7/03-data-only-import.md)). The target is kn-core's own service, running in the ignored test `authz_it::data_import::phase7_data_import_target`: `support/data-target.mjs` starts that test binary and drives it with one JSON command per line. The converter is the real binary, built with `--features configured-target`, and writes to the same disposable database. kn-identity and the edge are not started: the suite checks the stored password hash, the internal token lookup and calls with a user's assertion instead of a browser sign-in.

```sh
cargo build -p kn-migrate-from-kelta --features configured-target
cargo test -p kn-core --lib --no-run      # prints the path of the test binary
eval "$(scripts/test-db.sh up)"           # DATABASE_URL and PGBOUNCER_URL
export KN_MIGRATION_TARGET_TEST_BINARY=/path/to/target/debug/deps/kn_core-<hash>
npm run test:data --prefix acceptance/migration
```

One source container and one target process serve the whole file; each test makes its own tenant.

### Fixture generation

The source fixture replays all 67 exact SQL files from immutable commit `8c7ea76e978892002741c76c426acbaf84186321` identified by migration-source tag `migration-source/v227-8c7ea76`. If the local tag is present, it must resolve to this commit. A fresh synthetic Flyway history records the `V1__baseline.sql` plus V162–V227 sequence; the alternate case replaces the first history row with `BASELINE@92` and requires exactly the same remaining records. The fixture generates the checksum independently over each source file using Flyway's line-based UTF-8 CRC32 algorithm. It executes the actual SQL rather than fabricating empty tables. The baseline-92 case reconstructs only the known historical marker pattern against the synthetic flattened schema. It is never proof of the production restore or of the original historical baseline's schema lineage.

Fixture data uses only synthetic tenants, unrelated peer records/credentials and an eligible and ineligible selection set, including an active sandbox child. It verifies every direct tenant-scoped public table, including the module/alerting/support/billing-adjacent/flow/identity/history families, and all V202 tenantless ownership joins, including the two-hop field-version relation. Nonempty synthetic support mailbox, message, attachment, SLA, auto reply, inbound, identity, alerting, email, flow, environment, SEO, analytics and history rows exercise those census entries. Public shared tables are classified independently by the converter. The peer's mailbox must not be reported in the selected tenant's counts. Dynamic physical collections are checked separately.

The helper `publicSchemaManifest()` produces ordered table/column/type/nullability and FK information from the tagged worker schema, independent of the converter. This is schema metadata from a synthetic replay. It covers the worker's base tables and its Flyway history, and excludes independently managed service schema such as kelta-ai. Production clone validation must explicitly account for any such additional service schema or deployment-specific drift before source admission. A catalog manifest with matching table/column/FK metadata is necessary evidence, but does not by itself prove all database object definitions, ownership, policies, views or data integrity. The source converter remains responsible for all checks required in its specification.

### Fixture sanity check

A separate developer command can verify the fixture and CRC algorithm without a converter:

```sh
KN_MIGRATION_REFERENCE_REPO=/path/to/legacy/kelta-checkout npm run fixture:self-check --prefix acceptance/migration
```

It emits only fixture validation, never a migration gate verdict. The real acceptance suite has no optional skips or stub converter.

The synthetic partial-artifact case additionally decrypts the selected tenant projection independently using Node's standard AES-GCM library, checks source scope and UUIDv7 identity mapping, recomputes per-dataset and whole-payload digests, then checks the converter's independent verifier against wrong key, wrong tenant, tampering and truncation. Source and target fingerprints remain identical for every invocation, and the partial export/verification still exits with a blocked migration report.

## Synthetic artifact-to-target rehearsal

The separate target rehearsal exercises an actual export from the pinned legacy source fixture and a fresh database migrated by the normal KN test framework. It independently decrypts the artifact, computes the approved header/final-manifest digest and checks every mapped collection/field/record identity, exact LONG/PERCENT/DOUBLE/DATE/DATETIME/BOOLEAN/STRING values, explicit nulls, cross-collection cyclic LOOKUP references and repeated raw IDs in separate physical tables, a zero-record collection, original audit timestamp and actor-digest receipts, restart, target readback, wrong manifest and destination refusal. It also exports authenticated negative fixtures for dangling self/peer-tenant lookups, conflicting typed reference definitions, a null required field and unsupported immutable metadata and confirms they produce no import plan. The target importer is test-feature-only and the CLI still refuses every import and activation. The source fixture and its unused target fixture must remain unchanged.

To execute the target rehearsal, build the converter and the KN library test binary. Start the repository's isolated test database in the same checkout using a unique key, set the path to the actual KN test executable, and run the dedicated harness.

```sh
cargo build -p kn-migrate-from-kelta --locked
cargo test -p kn-core --lib --no-run --locked
export KN_MIGRATION_CONVERTER="$PWD/target/debug/kn-migrate-from-kelta"
export KN_MIGRATION_TARGET_TEST_BINARY=/path/to/target/debug/deps/kn_core-TEST_HASH
export KN_MIGRATION_REFERENCE_REPO=/path/to/legacy/kelta-checkout
export KN_MIGRATION_FIXTURE_POSTGRES_IMAGE=postgres:15@sha256:baa22e6286bf832cb147b8bb5aa9d8bc999846d69c21d11bf63f58fbeed1fa48
export KN_TEST_DB_KEY=phase7-target-rehearsal
eval "$(scripts/test-db.sh up)"
npm run target:rehearsal --prefix acceptance/migration
scripts/test-db.sh down
```

This narrow projection excludes users, credentials, authorization grants, module data, legacy actor rebinding to target users and native historical audit stamps, and all unsupported data families. It cannot establish production migration readiness.

The source-contract suite also verifies the authenticated artifact's private identity mapper, incl. credential clocks, normalized login collision checks, bcrypt/history rows and a synthetic PAT. It checks only safe aggregate counts in the report and confirms malformed live PATs block without exposing a digest. Mapper unit tests compare typed references and original credential bytes/clocks independently; neither result claims target authentication or migration readiness.


## Isolated target identity rehearsal

Use the same local converter and KN test binary requirements as the typed-record target rehearsal, then run:

```sh
npm run target:identity-rehearsal --prefix acceptance/migration
```

The harness creates a fresh synthetic source fixture with three physical collections (twelve fields and five records, including an empty collection) and explicit API-access/retired/denied grants, two users with a manager relationship, a known bcrypt verifier and live/expired/revoked/malformed-retired synthetic PATs. It authenticates the actual v5 source artifact and supplies independent expected identities to the target test. The target test installs the normal identity module's SQL migrations, independently computes their history digest and provisions the mapped tenant without an admin. It proves target-global PAT digest collision rollback, resume, independent exact readback, root assignment binding, source bcrypt/tenant-scoped lookup and PAT digest lookup/expiry/revocation. The same run maps and reconciles the physical records before activation refusal. The source fixture remains unchanged by migration commands. This does not activate the tenant or exercise routed OIDC login; those remain production gate acceptance items.

The identity rehearsal runs the authenticated artifact and target identity test twice, with the source’s implicit defaults and with a selected explicit password policy. It checks the nine guarded settings, approved minimum-length floor, inherited history-refusal limit, private source provenance, stable replay, conflict, rollback, altered target definition and value refusal, and peer-tenant isolation.
