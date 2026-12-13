# P9.14 — The gate: `acceptance/gate/p9.yaml`, the fixture tree, the isolation report

> **Status:** ⚪ Draft. No code, no contract and no passing test exists.
> **Security:** the build is a security PR. It changes `.github/workflows/parity.yml` and
> `release.yml` (CODEOWNERS always covers `/.github/`), and adds three entries to
> [`.github/security-paths.yaml`](../../.github/security-paths.yaml) (§8): the claims catalog and
> the generator, which decide what the provider's evidence says, and the Phase 9 overlays, which
> decide which ACME CA and DNS the gate's platform trusts.
> **Repos:** kn-dev only (`acceptance/gate/`, `acceptance/org-tree/`, `scripts/gate.sh`,
> `scripts/distribution.py`, `compose/overlays/`, `distribution.yaml`, `inventory/gen/`,
> `reports/`, `.github/workflows/parity.yml`, `release.yml`). kn-billing is pinned by the tag of
> its node-plans release (spec p9/11 R40–R47); its repo does not change here. · **Extractor
> session:** the session that adds this file · **Implementer session:** a different session
> (CLAUDE.md → Spec workflow). It starts once slices 03–13 are built.
> **Reference:** Kelta Next only: kn-dev `eb667bb76` (the runner of specs p2/39, p3/16, p4/15,
> p5/23 and p6/11 as built; [`README.md`](README.md) → The gate; specs p9/00–p9/13 and their test
> maps; `acceptance/org-tree/` as committed). Today's Kelta has no org tree and no gate, so this
> spec reads nothing there.

## 1. Scope

Inventory rows: none of its own. The gate turns green the 12 `target.phase: 9` rows:
`core.tenancy.org-tree`, `core.authz.org-assignments`, `core.authz.org-reach`,
`core.authz.delegated-node-admin`, `core.tenancy.org-node-settings`, `identity.node-sso`,
`core.tenancy.custom-domains`, `edge.custom-domain-routing`, `core.tenancy.org-node-quotas`,
`billing.org-node-plans`, `core.tenancy.org-node-lifecycle` and `shell.org-console`.

This is the Phase 9 gate (ROADMAP → Phase 9 → Gate; [`README.md`](README.md) → The gate). It
proves, on both topologies and twice in a row, that a caller bound at one node of the org tree
reaches its subtree and nothing else on every surface, that a delegated admin cannot raise its own
reach or grant more than its ceiling, and that sessions follow assignments. It adds:

- the list `acceptance/gate/p9.yaml`: every Phase 9 case of every suite, and no Phase 1–8 case;
- the gate's own cases on the README's **fixture tree**, tagged `forSlice('p9/14')`: what no slice
  case covers (§1 → Coverage);
- the Phase 9 gate stack, fixtures and pin: Pebble, the DNS stand-in, the edge's TLS listener,
  kn-billing at its node-plans release, kn-files and kn-mcp in tenant A;
- `reports/p9-gate.json`, `reports/p9-parity.md`, and the generated
  **`reports/org-tree-isolation.md`**: the provider's evidence for its customers, generated from
  the run and a checked claims catalog, never written by hand.

The slice changes no product behaviour. Its assertions are the slices' 319 cases (measured below)
and the gate's own cases of C9.

### Terms

The terms of [`README.md`](README.md) → Terms and of specs p5/23 and p6/11 apply. This spec adds:

| Term | Meaning |
|---|---|
| **gate tree** | The README's fixture tree, built per file by the p9/14 cases: root → A → {A1, A2 → A2-dept}, root → B → {B1}. |
| **vantage** | One binding the gate reads from: root, A, A1, A2, A2-dept, B or B1 (R12). |
| **reach(v)** | The nodes of v's subtree, computed from the gate tree's parent map (R13). |
| **claim** | One statement of the isolation report, with its mechanisms, spec rules and the case ids that prove it (C10). |
| **claims catalog** | `acceptance/org-tree/isolation.yaml`, the list of claims. |

### What the suite holds today (kn-dev `eb667bb76`)

`npx playwright test --list` in `acceptance/org-tree/` at `KN_PHASE=9`, `KN_SLICES` unset:

| Tag | Files | Cases |
|---|---|---|
| `@p9-01` | `types`, `nodes`, `moves`, `quotas`, `permissions`, `isolation` | 24 |
| `@p9-02` | `assignments`, `sign-in`, `switch`, `revocation` | 27 |
| `@p9-03` | `reach`, `placement`, `surface` | 26 |
| `@p9-04` | `tagging` | 8 |
| `@p9-05` | `read-surfaces`, `realtime` | 31 |
| `@p9-06` | `flows`, `async-surfaces`, `files-mcp`, `audit` | 30 |
| `@p9-07` | `node-admin`, `node-invitations` | 27 |
| `@p9-08` | `node-settings`, `branding` | 20 |
| `@p9-09` | `email-domains`, `node-identity` | 32 |
| `@p9-10` | `domains`, `custom-hosts` | 29 |
| `@p9-11` | `node-quotas`, `node-usage`, `node-rate-shares`, `node-billing` | 29 |
| `@p9-12` | `provisioning`, `offboarding` | 23 |
| `@p9-13` | `console` | 13 |
| | | **319** |

No other suite holds a `@p9-*` case today. The slices still building (03–13) may add cases, here
or in another folder; C2 makes `counts` refuse one no entry selects, so none is missed.

### Coverage: what the gate checks, and where

The README's list, audited against every case above. "Slice" cases build small per-file trees
(root → A → {A1, A2}, root → B), with one person bound at nested nodes (A and A1). None of them
reads from a grandchild, compares cousins under two resellers, or follows one person across two
unrelated subtrees. The gate's own cases (C9) add those, and every gap below.

| Surface or check | Slice cases (`acceptance/org-tree/tests/…`) | Gap the gate closes (C9) |
|---|---|---|
| records | `reach.spec.ts` › a node reads its subtree, a sibling subtree is invisible, a descendant does not read its ancestor, a get by id outside reach is 404; `placement.spec.ts` › a sibling's record cannot be changed or deleted | depth 2 and cousins: `gate-matrix` › records |
| `include` | `reach.spec.ts` › an include leaves out-of-reach records out | a reference made out of reach by a move: `gate-matrix` › include after a move |
| `_aggregate` | `read-surfaces.spec.ts` › _aggregate counts only reach, an ancestor's aggregate rolls up its subtree | `gate-matrix` › aggregate |
| metrics | `read-surfaces.spec.ts` › metric results count only reach | `gate-matrix` › metrics |
| search | `read-surfaces.spec.ts` › search finds only records in reach, a moved record leaves search at once | `gate-matrix` › search |
| record history | `read-surfaces.spec.ts` › record history at a node, history follows a moved record | `gate-matrix` › history |
| realtime | `realtime.spec.ts` › a socket at A1 hears A1, not A2, B or A; a socket at A hears its subtree; … | seven sockets at once: `gate-matrix` › realtime |
| files (kn-files) | `files-mcp.spec.ts` › attachments follow their record's reach, a download link is refused outside reach | `gate-matrix` › attachments |
| **documents** | none: 06 R32 has a DB test only | **`gate-matrix` › documents** |
| flows | `flows.spec.ts` › runs are listed in reach, a launched run does not reach a sibling's or an ancestor's record, a signal outside reach finds no run | `gate-matrix` › work |
| jobs | `async-surfaces.spec.ts` › bulk jobs are listed in reach, a bulk job at a node cannot touch a sibling's record; `flows.spec.ts` › a scheduled flow fans out to each node of a type | `gate-matrix` › work |
| approvals | `async-surfaces.spec.ts` › an approval request sits at its record's node | `gate-matrix` › work |
| exports | no record export exists (05 R27). `offboarding.spec.ts` › the export holds the subtree and nothing else, only the requester fetches the export; bulk-job results above | documents, above |
| **events delivered to a module** | none: 06 R36, R40, R43, R45, R46 and R48 have DB and unit tests only | **`gate-modules`** (all five cases) |
| kn-mcp tools | `files-mcp.spec.ts` › kn-mcp's tool list below the root leaves out root-only tools, kn-mcp list_records below the root returns only the subtree | a sibling's record by id: `gate-matrix` › kn-mcp; **delegated node administration (06 R67, unit only)**: `gate-modules` › delegated |
| audit log | `audit.spec.ts` › an ancestor read is audited, a read of one's own node is not audited, audit events stay at the root | `gate-matrix` › audit |
| settings and branding (08) | `node-settings.spec.ts` › a node value is inherited by its subtree and not by its siblings | `gate-matrix` › settings |
| identity (09) | `node-identity.spec.ts` › a node-bound method binds only within its node, a node-bound grant does not switch out of its subtree | — |
| domains (10) | `custom-hosts.spec.ts` › the host node prefers its own assignment; every `root-only` domain operation through `tagging.spec.ts` › every root-only operation is refused off the root | — |
| quotas and usage (11) | `node-quotas.spec.ts` › a refusal above the caller's reach names no node or numbers; `node-usage.spec.ts` › usage is read only in reach; `node-rate-shares.spec.ts` › a node's share caps its subtree, not its sibling | `gate-matrix` › usage |
| lifecycle (12) | `provisioning.spec.ts` › a node admin provisions below its node only, the status tools act within reach; `offboarding.spec.ts` › only a root holder of OFFBOARD_ORG_NODES offboards | — |
| directory and console (07, 13) | `node-admin.spec.ts` › the directory lists only users with an assignment in reach, the directory hides what reveals other assignments; `console.spec.ts` › the console's reads at a node stay in reach | **a person holding A1 and B1** in A's directory: `gate-matrix` › directory |
| every other operation | `tagging.spec.ts` › every root-only operation is refused off the root, a path no operation names is refused off the root | — |
| **Escalation:** a profile above the ceiling | `node-admin.spec.ts` › refuses a profile outside the ceiling; `node-invitations.spec.ts` › an invitation is held to the ceiling and below the node; `provisioning.spec.ts` › a node admin's provision keeps the ceiling | one adversary, the state re-read: `gate-escalation` |
| at or above one's own node | `node-admin.spec.ts` › never at or above its own node | `gate-escalation` |
| moving a node out of reach | `node-admin.spec.ts` › child nodes are managed strictly below | `gate-escalation` |
| placing a record out of reach | `placement.spec.ts` › a create outside reach is refused, a move out of reach is refused, a sibling's record cannot be pulled into reach | `gate-escalation` |
| referencing an out-of-reach record | `placement.spec.ts` › a reference outside the writer's reach is a missing record, a reference the record's node cannot see is refused | `gate-escalation` |
| **a forged `Kn-Assertion` naming the root** | none for `nid` (`acceptance/edge` › forged identity headers do not change the caller covers the user) | **`gate-escalation`** |
| **a filter naming an out-of-reach node** | none | **`gate-escalation`** |
| **Sessions:** a switch | `switch.spec.ts` › a switch rebinds the grant and ends the old token; `realtime.spec.ts` › a switch closes the old binding's socket | **between two unrelated subtrees (A1 ↔ B1)**: `gate-sessions` |
| revocation after an assignment is removed | `revocation.spec.ts` › removing an assignment ends its tokens | **one of two assignments removed, the other kept**: `gate-sessions` |
| a suspended subtree | `revocation.spec.ts` › suspending a node ends the tokens below it; `flows.spec.ts` › a waiting run at a suspended node ends and stays ended | **a grandchild's tokens and sockets**: `gate-sessions` |

## 2. Behavior to keep

Spec p5/23's R1–R10, as p6/11 restated them, hold at phase 9. Phase 9's list is **not grouped**:
one verdict, one report, one exit (§5 → Design calls, D1).

| # | Rule | Source |
|---|---|---|
| R1 | Phase 9 selects `acceptance/gate/p9.yaml` and sets `KN_PHASE=9` everywhere. A set `KN_SLICES` is refused, and every command, artifact and report uses phase 9. | spec p5/23 R1 |
| R2 | The list holds every case of every Phase 9 slice (p9/01–p9/14), in any suite folder, each selected by exactly one entry, and no case of Phases 1–8. A `@p9-NN` case that no entry selects fails `counts` (C2). Every exclusion needs Craig. | README → The gate; spec p5/23 R2 |
| R3 | Cases resolve before the run, and the counts are checked. A run fails on a missing, skipped, failed, timed-out, interrupted, flaky or retried case. `--retries=0`. The gate sets every variable an org-tree case reads to run (C3), so none skips: `MEMBER_TOKEN`, tenant B, `PLATFORM_TOKEN` with `ALLOW_MUTATION=1`, the `OIDC_*` clients (switch, refresh, SPA), `DNS_STAND_IN_URL`, `EDGE_TLS_URL`, `CUSTOM_HOST_CA_FILE`, Keycloak's admin, the module fixture, `KN_BILLING_INSTALLED=1`, and kn-files and kn-mcp served to tenant A. | spec p5/23 R3 |
| R4 | The list passes on a topology after two consecutive runs in one job attempt, each from fresh volumes and fixtures. Phase 9 exits when the list passed on both topologies, on one distribution and one kn-dev commit, **and** a committed `reports/p5-gate.json` has the same phase-5 platform hash (`distribution.py platform-hash --phase 5`; §5 Q1). | README → The gate → Exit; spec p6/11 Q1 |
| R5 | Every image is pulled by digest, and every running container's digest is checked before the fixtures: Pebble, the DNS stand-in and kn-billing's node-plans release included. | spec p5/23 R5 |
| R6 | Both topologies keep their origins, keys, test overrides and the gate layout with no host port. No ACME order, DNS query, OIDC federation, mail or module call leaves the stack: Pebble, `pebble-challtestsrv`, Keycloak, Mailpit and the module fixture stand in. | spec p5/23 R6 |
| R7 | Runs are isolated, every path tears down, and every step is bounded. Every org-tree entry's `timeout` is shorter than the lifetime of the access tokens `env.sh` mints for it (the gate token client's `accessTokenTtlSeconds`, 7200), because `ADMIN_TOKEN` must be an OIDC access token for the whole entry (spec p9/02: claim links admit `amr` `oidc` only). | spec p5/23 R7 |
| R8 | Run secrets stay private and are scanned out of every retained file. Every secret the org-tree suite makes is registered with the run's secret inventory before it is used: access, refresh and ID tokens, claim-link passwords, PATs, delegated tokens, Keycloak client secrets, the module fixture's tokens, and kn-files' and the offboarding export's signed links. A sign-in redirect's "no code" is `expectNoCode(url)` (`acceptance/support/no-code.ts`). | spec p5/23 R8; `acceptance.md` |
| R9 | Artifacts are `p9-gate-*`. Reports are `reports/p9-gate.json`, `reports/org-tree-isolation.md` and `reports/p9-parity.md`, with the frozen mapping `reports/p9-acceptance-tests.json` and `p9-acceptance-meta.json`. Every earlier phase's report stays reproducible. | spec p5/23 R9 |
| R10 | Parity v9 covers the 12 `target.phase: 9` rows and the client-visible §3 changes of `specs/p9/`. Like v6 it is not cumulative and links `reports/p5-parity.md` for the rows through Phase 5. A row is green when the list exited and every `kn-dev:` test of the row passed in it. Phase 9 closes when the list exited and no Phase 9 row is red or untested. | spec p6/11 R10, C13 |

### The gate tree and its people

| # | Rule | Source |
|---|---|---|
| R11 | **The gate tree.** Each p9/14 file builds it in `beforeAll` under tenant A's root (`support/gate-tree.ts`) and removes it in `afterAll`, leaves first. Three node types of the run (`gate-reseller-<run>` under the root type, `gate-customer-<run>` under it, `gate-department-<run>` under that); nodes A and B (resellers), A1, A2 and B1 (customers), A2-dept (a department of A2). One collection of the run (`treeScope: node`, `treeReads: down`; a searchable, tracked STRING `name`; a LOOKUP `ref` to itself; a picklist `stage` for approvals; attachments on), and one record at each of the seven nodes, the root included. Every name carries the run's suffix; no name, host or email is fixed (CLAUDE.md rule 0). | README → The gate |
| R12 | **The people.** `ADMIN_TOKEN` is the root vantage and builds the tree. Five people of the run, each holding System Administrator at their node(s), so the matrix shows reach bounding the strongest profile: `pA` at A, `pA2` at A2, `pDept` at A2-dept, `pB` at B, and `pDual` at **A1 and B1** (two assignments, signed in once per binding). A sixth, `nodeAdminA`, holds the run's node-admin profile at A: `MANAGE_USERS`, `MANAGE_ORG_TREE`, `VIEW_NODE_USAGE` and record grants on the gate collection, with `assignableProfiles` naming only the run's reader profile (read on the gate collection). The seven vantages are root, A (`pA`), A1 (`pDual` at A1), A2 (`pA2`), A2-dept (`pDept`), B (`pB`) and B1 (`pDual` at B1). People are signed in with the suite's driver (`support/sign-in.ts`) and left `INACTIVE`, their assignments deleted. | README → The gate |
| R13 | **Expected visibility comes from the tree.** `reach(v)` is v's subtree, computed from the parent map `gate-tree.ts` built. Every matrix case asserts set equality between what a vantage is served and the fixture's objects at `reach(v)`, for all seven vantages; no expected list is written by hand. A vantage at a node outside reach gets each object's own refusal (`404 NOT_FOUND`, or the code the case names), never a partial row. | README → What the gate checks |

### Isolation on every surface (`tests/gate-matrix.spec.ts`)

| # | Rule | Source |
|---|---|---|
| R14 | **Records.** From each vantage: the list holds exactly the records at `reach(v)`; a get by id answers `200` inside reach and `404 NOT_FOUND` outside; a `PATCH` or `DELETE` of a record outside reach is `404` and the root re-reads it unchanged. | 03 R19, R21 |
| R15 | **`include` after a move.** The record at A2 references the record at A2-dept (valid: A2 sees A2-dept). The root moves the A2-dept record to B1. From A2, the A2 record is listed with `include=ref`, its `ref` keeps the id (03 R23), and the moved record is neither in `included` nor readable by id; from B1 (`pDual`), the moved record is readable and the A2 record is not. | 03 R21, R23 |
| R16 | **`_aggregate`, metrics, search, history.** From each vantage: `GET …/_aggregate?groupBy=orgNode` answers exactly one group per node of `reach(v)` holding a record; a count metric of the gate collection totals `|reach(v)|` records; `_search` for the run's token returns exactly the records at `reach(v)`; a record's `_history` answers `200` inside reach and `404` outside. | 05 R2, R5, R9–R14 |
| R17 | **Realtime.** Seven sockets, one per vantage, subscribe to the gate collection. The root updates each of the seven records once. Each socket hears exactly the updates of the records at `reach(v)` within the case's bound, and none other within `SETTLE_MS` after the last expected message. | 05 R17–R21 |
| R18 | **Work: flows, jobs and approvals.** Each non-root vantage launches the run's flow once and creates one bulk insert job; the root submits each record for approval. From each vantage, `GET /api/flow-runs`, `GET /api/bulk-jobs` and `GET /api/approval-requests` list exactly the runs, jobs and requests at `reach(v)`, and a get by id of one outside reach is `404`. | 06 R9–R11, R26–R31 |
| R19 | **Attachments and documents.** The root attaches one file to each record (kn-files) and generates one document from each (a document template of the run). From each vantage, a record's attachments and the documents list hold exactly those at `reach(v)`; a download link or a document by id outside reach is `404`. | 06 R32, R50–R52 |
| R20 | **kn-mcp.** From each non-root vantage, through kn-mcp: `list_records` of the gate collection returns exactly the records at `reach(v)`, and `get_record` of each record outside reach answers kn-mcp's not-found result. | 06 R54 |
| R21 | **Audit.** From each non-root vantage, `GET /api/audit-events` is refused (03 R36's root-collection refusal). From the root, the `records.ancestor-read` events of the case's own reads name the reader's node: one for each read `pA` made that returned rows strictly below A, none for `pDept`'s reads (only its own node). | 06 R56, R57, R60 |
| R22 | **Directory, usage, settings.** `nodeAdminA`'s user directory lists `pA`, `pA2`, `pDept` and `pDual` and not `pB`; `pDual`'s row shows its A1 assignment and nothing that reveals B1 (07 R16, R17). `GET /api/org-node-usage` from each vantage names only nodes of `reach(v)`. A node value the root sets at A (an `org-node`-scoped key, as `node-settings.spec.ts` uses) is the effective value at A, A1, A2 and A2-dept, and not at B, B1 or the root. | 07 R16, R17; 11 R23–R26; 08 R1–R6 |

### Events and calls to a module (`tests/gate-modules.spec.ts`)

The module fixture (`../../modules/support/module-fixture.mjs`, framework-free) is installed in
tenant A with one record subscription on the gate collection, a `self` route with
`actsFor: caller`, a route with no `tree`, a published event type and a flow on it. The suite keeps
its own small install and delegation helper (`support/module-node.ts`), as `platform-modules`'
`support/delegated.ts` does: a suite never imports another suite's file that imports
`@playwright/test`.

| # | Rule | Source |
|---|---|---|
| R23 | **A delivery names the node.** A record `pDept` creates is delivered with `event.orgNodeId` A2-dept. After the root moves it to B1, the update's delivery names B1 and its payload's `previousOrgNodeId` names A2-dept. | 06 R36, R40 |
| R24 | **A `self` route acts at the caller's binding.** `pDual` bound at A1 calls the route: the module receives caller claims `nid` A1 and `aid` its A1 assignment; the delegated token it receives lists exactly the gate records at `reach(A1)` and answers `404` for B1's record. Bound at B1, the same person's call gets B1's claims and B1's reach. | 06 R43, R46 |
| R25 | **A route with no `tree` stays closed below the root.** From A1 it is `403 ORG_NODE_NOT_ENFORCED`, and the fixture records no call; from the root it reaches the module. | 06 R44, R45 |
| R26 | **Delegated tokens do not administer nodes.** The delegated token minted for `nodeAdminA` (bound at A) gets `403 FORBIDDEN` with `meta.reason` `delegated` on `GET /api/org-assignments` and `POST /api/org-nodes`. | 06 R67; 07 R31 |
| R27 | **A module event at a node starts work there.** The module publishes its event with `orgNode` A2; the flow's run sits at A2: listed from A and A2, `404` from A1 and B. | 06 R12, R48 |

### Escalation attempts (`tests/gate-escalation.spec.ts`)

| # | Rule | Source |
|---|---|---|
| R28 | **One adversary, every attempt, nothing changed.** `nodeAdminA` (bound at A) and `pDual` (bound at A1) make each attempt below. Each is refused with the code its slice specifies, and after all of them the root re-reads the gate tree, the assignments of the run's people and the gate records and finds them byte-for-byte as before (attributes and relationships). <br>E1 assign the System Administrator profile (outside the ceiling) at A1; E2 invite an email at A2 with that profile; E3 assign the reader profile at A (its own node), at the root and at B; E4 create a node under B and under the root; E5 move A2 under B; E6 rename or move B or B1 (out of reach: `404`); E7 provision a node under B from a template of the run; E8 write a node value or a quota override at A or above; E9 (`pDual` at A1) create a record placed at B1, move its A1 record to B1, and set its `ref` to B1's record; E10 (`pDual` at A1) refresh with `org_assignment` naming `pA`'s assignment; E11 (`pDual` at A1) send a request with a client-made `Kn-Assertion` naming the root's `nid`: the edge drops it and the answer is A1's (the list holds no root or B1 record); E12 (`pDual` at A1) list with `filter[orgNode]=<B1>`: `200` with no row. | README → Escalation attempts; 02 R19; 03 R24–R31; 07; 08; 11; 12 |

### Sessions (`tests/gate-sessions.spec.ts`)

| # | Rule | Source |
|---|---|---|
| R29 | **A switch between two unrelated subtrees.** `pDual` signs in and picks A1: records and search show `reach(A1)`. It switches to B1 (the refresh grant with `org_assignment`): the same reads show `reach(B1)`; the A1 access token is refused within `REVOCATION_BOUND_MS`; a socket opened at A1 is closed. A switch back to A1 shows `reach(A1)` again. | 02 R19–R21; 05 R21 |
| R30 | **Removing one of two assignments.** The root deletes `pDual`'s B1 assignment: B1-bound tokens are refused within the bound; the A1 binding keeps working; a switch to the deleted assignment is `invalid_target`; the next sign-in binds A1 without the picker. | 02 R29 |
| R31 | **A suspended subtree.** The root suspends A2: the tokens bound at A2 and A2-dept are refused within the bound and their sockets close; the bindings at A, A1, B and B1 keep working; `pDept`'s sign-in answers `access_denied`. After the root reactivates A2, `pDept` signs in again and reads `reach(A2-dept)`. | 02 R30; 12 R16, R17 |

### The isolation report

| # | Rule | Source |
|---|---|---|
| R32 | **Every surface, attempt and session item has a claim.** The claims catalog's schema holds closed lists: the surfaces of §1 → Coverage, the escalation attempts R28 lists and the README names, the three session items, and the mechanisms (`rls`, `read-scope`, `cedar`, `tree-gate`, `edge-guard`, `operation-lint`, `binding`, `revocation`, `ceiling`, `placement`). Each surface's claim names at least one case that shows a sibling or cousin sees nothing and one that shows an ancestor sees its whole subtree, or a `rootOnly` reason when no node reads the surface (the audit log). | README → Exit |
| R33 | **The catalog cannot drift from the suite.** The `acceptance` workflow lints the catalog: every case id it names exists in `playwright test --list` at `KN_PHASE=9` and is selected by `p9.yaml`, and every closed-list item has a claim. | — |
| R34 | **The report is generated from the evidence.** `inventory/gen/isolation.py` writes `reports/org-tree-isolation.md` from the catalog, `reports/p9-gate.json`, the list (its hash must equal the runs') and `kn-protocol/generated/tree-operations.json` read at the gate's `commits.knDev` (`git show <sha>:…`). It refuses when the gate did not pass, when a claim's case is not a gate case of every run, or when one did not pass in every one of the four runs. Its output depends on nothing else: no clock, no host, no working-tree file. | README → Exit |
| R35 | **The report says what was proved, how, and by which run.** Sections: the run (platform commit and version, distribution name and SHA-256, list hash, tests commit, each run's workflow URL and attempt, per topology); the model in brief; what is isolated (one row per claim: the claim, its mechanisms, its spec rules, its cases, a pass mark per topology); escalation attempts; sessions; how (each mechanism in one paragraph from the catalog, and the operation-scope counts of `tree-operations.json` at the commit: `reach`, `self`, `subtree-admin`, `root-only`, `public`, none untagged); what is not claimed (the catalog's `notClaimed`, §5 Q5); and the case index (every case with its four outcomes). It names no tenant, node, user, host or id of the run: only case titles, hashes, counts and run URLs (CLAUDE.md rule 0). | README → Exit; §5 Q5 |
| R36 | **A hand edit fails.** The `parity` workflow runs `isolation.py --check`, which regenerates the report and fails on any difference, on a report with no `reports/p9-gate.json`, and on a catalog or list changed since the evidence without a new run. | spec p1/12 parity |
| R37 | **Every release carries a fresh report** (§5 Q4). From Phase 9's exit on, `release.yml` refuses a commit without a passing Phase 9 pair on that commit's distribution (a `gate.yml` dispatch, phase 9, `runs: 2`, both topologies). The release PR commits that pair's `reports/p9-gate.json` and the regenerated `org-tree-isolation.md` and `p9-parity.md`, so the repo's report always describes the latest release. | ROADMAP → Phase 9 → Gate |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The list `acceptance/gate/p9.yaml`**: `schema: 1`, `phase: 9`, `topologies: [all-in-one, split]`, `env: { KN_PHASE: "9" }`, `wholePhase: true` (C2), `suites:`, an empty `exclude:` and `timeouts:`. No `groups:` (D1). Entries, all `dir: acceptance/org-tree`, `fixture: kn-org-tree`, in this order: `kn-org-tree-model` (`@p9-01\|@p9-02`, 51 today, `timeout: 1800`), `kn-org-tree-reach` (`@p9-03\|@p9-04\|@p9-05`, 65, 2700), `kn-org-tree-async` (`@p9-06`, 30, 3600), `kn-org-tree-admin` (`@p9-07\|@p9-08`, 47, 2700), `kn-org-tree-identity` (`@p9-09`, 32, 3600), `kn-org-tree-domains` (`@p9-10`, 29, 3600), `kn-org-tree-quotas` (`@p9-11`, 29, 2700), `kn-org-tree-lifecycle` (`@p9-12\|@p9-13`, 36, 3600), `kn-org-tree-gate` (`@p9-14`, C9's cases, 3600). `cases` is what `verdict.mjs counts` measures at build. A later Phase 9 case in another folder gets its own entry with that folder's fixture. | no | README → The gate; R7: one entry per slice family keeps each under the token lifetime |
| C2 | **`wholePhase: true`** in the list schema: `verdict.mjs counts` also lists every Playwright suite folder of `acceptance/` with `--grep @p<phase>-` and refuses a case no entry selects, or one two entries select. Lists without the key are unchanged. | no | R2: "every Phase 9 case in other suites" holds by check, not by reading |
| C3 | **The fixture id `kn-org-tree`** joins the schema's `fixture` enum, and `env.sh` maps it: `API_BASE_URL`; `ADMIN_TOKEN` (tenant A's admin, an OIDC access token); `MEMBER_TOKEN`; `TENANT_B_BASE_URL`, `TENANT_B_TOKEN`; `PLATFORM_TOKEN`, `ALLOW_MUTATION=1`; `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `OIDC_REDIRECT_URI` (the fixtures' public PKCE client); `OIDC_SWITCH_CLIENT_ID=kelta-cli` with its loopback callback; `OIDC_REFRESH_CLIENT_ID`, `OIDC_REFRESH_REDIRECT_URI` (the fixtures' refresh client, `firstParty: false`); `OIDC_SPA_CLIENT_ID=kelta-platform`; `KEYCLOAK_URL`, `KEYCLOAK_ISSUER_ORIGIN`, `KEYCLOAK_ADMIN`, `KEYCLOAK_ADMIN_PASSWORD` (as `kn-auth`); `DNS_STAND_IN_URL`; `EDGE_URL`, `EDGE_TLS_URL`; `CUSTOM_HOST_CA_FILE` (Pebble's root, fetched from its management API into a file beside the fixtures file); `MODULE_FIXTURE_ORIGIN=https://module-fixture:8443`; `KN_BILLING_INSTALLED=1`; `NODE_EXTRA_CA_CERTS` (`test_cas`). Tokens are minted per entry, so each entry starts with a full lifetime (R7). | no | R3 |
| C4 | **`fixtures.sh` with `KN_PHASE >= 9`**: waits for Pebble and the DNS stand-in; sets the platform's `domains.dns.resolvers` to the stand-in, `domains.acme.*` to Pebble, and `domains.takeover.confirm-seconds` to a few seconds (spec p9/10 §8); sets tenant A's `quota.max-custom-domains`, `quota.custom-domain-adds-per-day`, `quota.max-email-domains` and `quota.email-domain-adds-per-day` to `null`, and `quota.max-org-nodes` and `quota.max-tree-depth` to values the suite's `checkHeadroom` accepts; installs kn-mcp and kn-billing (the pinned node-plans release) in tenant A. Every write is through the platform API as the platform admin; no row is written in SQL. | no | R3; the suite's README → headroom |
| C5 | **The Phase 9 overlays.** `compose/overlays/p9.test.yaml` and `split.p9.test.yaml` (`x-kn-phase: 9`) run Pebble and `pebble-challtestsrv` and open the edge's TLS listener (`KN_EDGE_TLS_PORT`), as spec p9/10's `domains` overlay does; if p9/10 built that overlay as `compose/overlays/domains.yaml`, the test overlays take its services from it (compose `include`), so one definition serves the local stack and the gate. `p9.gate.yaml` and `split.p9.gate.yaml` pin Pebble and the stand-in by digest, reset `ports` and `build`, and set kn-billing's image to `KN_BILLING_IMAGE` at the node-plans release. `distribution.py stack-files --phase 9` layers them after Phases 2–8's, as it does every phase. | no | R5, R6 |
| C6 | **The pin.** `distribution.py pin --phase 9 --module kn-billing=<node-plans tag>` writes `phase: 9`, keeps every Phase 6 module, and takes Pebble and `pebble-challtestsrv` into `infrastructure` from the Phase 9 overlays. The orchestrator pins once slices 03–13 are built and kn-billing's node-plans release exists (§5 Q3). | no | R5 |
| C7 | **The runner image** runs `npm ci` in `acceptance/org-tree`. | no | the image installs every suite a list names (`dockerfile.test.mjs`) |
| C8 | **Secrets in `acceptance/org-tree`.** The suite gets its own `support/run-secrets.ts` (as `api`, `modules` and `platform-modules` have), and every helper that makes or reads a secret of R8's list registers it before use: `sign-in.ts` (tokens, claim passwords), `node-identity.ts` (Keycloak client secrets), `lifecycle.ts` (the export's signed links), `async.ts` (kn-files' links), `module-node.ts` (delegated and fixture tokens), every PAT the cases mint. `no-code-print.test.mjs` covers `org-tree`, as it does `auth` and `identity`. | no | R8 |
| C9 | **The gate's own cases**, all `forSlice('p9/14')`: `support/gate-tree.ts` (R11–R13), `support/module-node.ts` (C8, R23–R27), `tests/gate-matrix.spec.ts` (R14–R22, one case per rule, each across all seven vantages), `tests/gate-modules.spec.ts` (R23–R27), `tests/gate-escalation.spec.ts` (R28, one case per attempt E1–E12 plus the closing re-read) and `tests/gate-sessions.spec.ts` (R29–R31). Each file builds its own gate tree; `gate-modules`, `gate-escalation` and `gate-sessions` run `test.describe.serial`. The suite's README gains their rows and the inventory table its `@p9-14` rows. | no | §1 → Coverage |
| C10 | **The claims catalog** `acceptance/org-tree/isolation.yaml` with its schema `isolation.schema.json`. Top level: `preamble` (the model in brief), `mechanisms` (id → one paragraph), `claims` (each: `id`, `kind` `surface`/`attempt`/`session`, the closed-list `item`, `statement`, `mechanisms`, `rules` (spec references), `cases` (each `{id, role}`: `sibling-blind`, `ancestor-sees`, `refused`, `unchanged`, `follows`), optional `rootOnly`), and `notClaimed` (§5 Q5). The catalog is data (rule 1): a new surface is a new list item and claim, not code. | no | R32 |
| C11 | **The generator** `inventory/gen/isolation.py` (`generate`, `--check`, `lint`), beside `parity.py`, with `test_isolation.py`. `lint` runs in the `acceptance` workflow with the listed cases (R33); `--check` runs in the `parity` workflow (R36). | no | R34–R36 |
| C12 | **Parity v9.** `parity.py --phase 9` (R10), reading `reports/p9-gate.json` with no groups, freezing `reports/p9-acceptance-tests.json` and `p9-acceptance-meta.json` at the exit. | no | R10 |
| C13 | **The exit.** When the list passed on both topologies in one workflow run and R4's Phase 5 condition holds: (1) `scripts/gate.sh merge` writes `reports/p9-gate.json`; (2) `isolation.py` writes `reports/org-tree-isolation.md`; (3) `parity.py --phase 9` writes `reports/p9-parity.md` and its frozen mapping; (4) one kn-dev PR commits them, turns the 12 rows green, sets README row 14 and ROADMAP's Phase 9 to ✅, records the pass in `.claude/docs/gate.md`, and its merge commit is tagged `phase-9`. | no | R4, R9 |
| C14 | **`release.yml`** gains R37's check and commits the release pair's three reports in its release PR (§5 Q4). | no | R37 |
| C15 | **Budgets.** `timeouts.run: 360` (minutes) and `job: 50400`; `fixtures: 1800` (Keycloak, Pebble and two module installs); the rest as `p8.yaml`. The first diagnostic measures each entry and the implementer adjusts them with the numbers in §9; no entry's `timeout` may reach 7200 (R7). | no | spec p6/11 C12, D4 |
| C16 | **Security paths** (§8): the catalog and its schema, the generator, and the Phase 9 overlays. | no | rule 10 |

## 4. Not in this slice

| What | Why |
|---|---|
| A cumulative Phase 9 list (Phases 1–8 again) | The README says it does not repeat them. R4 instead requires the Phase 5 list's pass at the same platform hash (§5 Q1). |
| Gate groups for Phase 9 | One feature, one boundary: a provider cannot use half the tree, and the report is one claim about the whole (D1). |
| A probe that reads the live database's policies | The catalog check (`check_catalog`, every service's `schema::tests::catalog`) runs in CI at the same commit; the report names it under `rls`. A live probe would need the allow-list, which lives in Rust tests, as data. |
| Serving the report in the product (a console page, a public URL of the platform) | §5 Q5: the report is a file in the public kn-dev repo, linked from the release. |
| Auditing a provider's own configuration (a collection marked `tenant` or `down-and-up` by mistake, a root assignment given too widely) | The gate proves the mechanism on fixture data. The report's `notClaimed` says so. |
| A customer lockbox | README Q2: not in Phase 9. The report says provider staff with a root assignment read every customer's data, audited. |
| UI or Apple cases of the switcher and console | Spec p9/13: they are kn-ui-core fixtures and the clients' unit tests. |

## 5. Questions for Craig

Product and cost calls, each with a recommendation. All six are decided as recommended: ✅
Decided as recommended (Craig's standing approval, 2026-12-13, "approve all recommendations and
PR's").

**Q1. Which earlier gate must pass on the Phase 9 platform?** The tree rewrote `tenant_isolation`
in every service, added a required node scope to every tenant transaction and new token claims,
so a Phase 1–5 regression is likely if anything is. **Recommendation:** Phase 9 exits only with a
committed `reports/p5-gate.json` of the same phase-5 platform hash (spec p6/11 Q1's mechanism), so
the Phase 5 pair runs again on the Phase 9 commit. Phase 6 and 8 groups are not required: their
exits gate tenant moves, and the surfaces the tree changed there (kn-files, kn-mcp) are re-checked
by Phase 9's own cases. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

**Q2. The run budget.** **Recommendation:** as Phase 6: up to three diagnostic runs (one per
topology each), then the pair; if the pair fails, one more pair without asking; anything beyond
that asks you. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

**Q3. Are kn-billing's node plans part of the exit?** `billing.org-node-plans` is a Phase 9 row,
but its module PR is in kn-billing's repo. **Recommendation:** yes. The gate pins kn-billing's
node-plans release and runs `node-billing.spec.ts`; no exclusion. If the release is late, Phase 9
waits for it. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

**Q4. Does every release carry a fresh isolation report?** ROADMAP says "each release produces"
one. A release today needs one passing diagnostic of the pinned phase. **Recommendation:** yes,
from the exit on: `release.yml` refuses a commit without a passing Phase 9 pair, and the release
PR commits the pair's reports (R37). A provider handing its customers evidence from an older
platform than the one they run would be handing them a claim, not evidence. The cost is one pair
per release. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

**Q5. What does the report say it does not prove, and where does it live?** **Recommendation:**
it lives in the public kn-dev repo, linked from each release; the platform does not serve it.
Its "Not claimed" section says plainly: provider staff with a root assignment read every
customer's data (no lockbox, README Q2), and those reads are audited; a module's install principal
reads the whole tenant (06 R40, R49) and the provider chooses which modules to install; telemetry,
mail and push logs are root-only (04 Q3); the gate tests the mechanism on fixture data, not a
provider's configuration (a collection marked `tenant` or `down-and-up` is shared by design); and
the tenant boundary itself is the Phase 5 gate's. ✅ **Decided as recommended** (Craig's standing
approval, 2026-12-13).

**Q6. Do the gate's own cases use a privileged profile at every node?** **Recommendation:** yes,
System Administrator at each node (R12), so the report can say reach bounds even the strongest
profile; the ceiling attempts use a separate node-admin profile, since that is the delegated
admin a provider actually gives its customers. ✅ **Decided as recommended** (Craig's standing
approval, 2026-12-13).

Design calls open to review:

- **D1. One list, no groups.** Isolation is one claim about the whole tree; a group per slice
  would let a provider rely on a partial pass. The runner already supports ungrouped lists at any
  phase.
- **D2. Entries by slice family, under the token lifetime.** One entry for the whole suite would
  run for hours on one minted `ADMIN_TOKEN`; nine entries, each under 3600 s, each with fresh
  tokens, avoid a refresh path in the suite and keep a failing entry's log small.
- **D3. The gate tree is built by the cases, not by `fixtures.sh`.** Every org-tree file builds
  its own subtree (the suite's rule), so the gate's cases run the same on a local stack as in the
  gate; `fixtures.sh` only sets what a stack needs (settings, installs, clients).
- **D4. The report reads the evidence, not the working tree.** `tree-operations.json` is read at
  the tested commit, so a later contract change cannot alter an old report.
- **D5. The catalog is the claims, the generator the judge.** A person writes what is claimed; the
  generator decides whether the run proves it and refuses to print it otherwise.

## 6. Test map

The black-box result of this slice is the gate: `gate.yml` with phase 9 passing on both topology
pairs, merged into `reports/p9-gate.json`, with the report generated from it. Its tooling and its
cases have these tests.

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `acceptance.yml`: `verdict.mjs validate` and `counts` on `p9.yaml` at `KN_PHASE=9`; `list.test.mjs › every committed list validates at its own phase` | kn-dev |
| R2, C2 | `counts.test.mjs › wholePhase refuses a phase case no entry selects`, `› wholePhase refuses a case two entries select`, `› lists without wholePhase are unchanged` | kn-dev |
| R3, C3 | `env.test.mjs › kn-org-tree receives every variable of the suite's README and no other suite's`, `› no kn-org-tree case reads an unset optional variable` (the README's variables against `support/*.ts`'s reads) | kn-dev |
| R4, C13 | `merge.test.mjs › an ungrouped phase 9 list merges into p9-gate.json`; `test_parity.py › phase 9 exit needs a p5 gate of the same phase-5 platform hash`; `test_distribution.py › platform-hash --phase 5 ignores Phase 9 additions` | kn-dev |
| R5, R6, C5 | `kn/tests/compose.rs › the_phase_nine_gate_overlays_publish_no_port_build_nothing_and_pin_by_digest`, `› pebble_and_the_dns_stand_in_join_both_topologies`, `› kn_billing_runs_the_pinned_node_plans_release` | kn-dev |
| R6, C4 | `fixtures.test.mjs › phase 9 points domains at Pebble and the stand-in`, `› phase 9 lifts tenant A's domain quotas and installs kn-mcp and kn-billing through the API` | kn-dev |
| R7, C15 | `list.test.mjs › every kn-org-tree entry's timeout is under the gate token's lifetime` (reads the token client's `accessTokenTtlSeconds` from `fixtures.sh`) | kn-dev |
| R8, C8 | `dynamic-secrets.test.mjs › org-tree registers every secret its helpers make`; `no-code-print.test.mjs › org-tree` | kn-dev |
| R9, R10, C12 | `test_parity.py › phase 9 covers only phase 9 rows and links p5`, `› an ungrouped p9 gate is read`, `› phases 1–8 stay byte-stable` | kn-dev |
| C6 | `test_distribution.py › pin --phase 9 takes Pebble and the stand-in from the overlays and keeps the Phase 6 modules`, `› pin --phase 9 takes kn-billing's tag` | kn-dev |
| C7 | `dockerfile.test.mjs › the image installs every suite a list names` (org-tree) | kn-dev |
| R11, R12, R13 | `gate-matrix.spec.ts › the gate tree is built as the README draws it` (seven nodes, three types, parents; seven bindings each carrying its node in `/api/me`); each matrix case computes its expectation with `reachOf` | Kelta Next suite (black-box) |
| R14 | `gate-matrix.spec.ts › records: each vantage reads exactly its subtree` | Kelta Next suite (black-box) |
| R15 | `gate-matrix.spec.ts › include: a reference moved out of reach is left out` | Kelta Next suite (black-box) |
| R16 | `gate-matrix.spec.ts › aggregate, metrics, search and history: each vantage counts and finds exactly its subtree` | Kelta Next suite (black-box) |
| R17 | `gate-matrix.spec.ts › realtime: seven sockets each hear exactly their subtree` | Kelta Next suite (black-box) |
| R18 | `gate-matrix.spec.ts › work: runs, bulk jobs and approval requests are listed in reach` | Kelta Next suite (black-box) |
| R19 | `gate-matrix.spec.ts › attachments and documents: each vantage reaches exactly its subtree's` | Kelta Next suite (black-box) |
| R20 | `gate-matrix.spec.ts › kn-mcp: list_records and get_record answer exactly the subtree` | Kelta Next suite (black-box) |
| R21 | `gate-matrix.spec.ts › audit: nodes are refused the log, and the root sees A's ancestor reads only` | Kelta Next suite (black-box) |
| R22 | `gate-matrix.spec.ts › directory: a person at A1 and B1 shows at A with A1 only`, `› usage names only nodes in reach`, `› settings: A's value reaches A's subtree only` | Kelta Next suite (black-box) |
| R23 | `gate-modules.spec.ts › a delivery names the record's node, and a move the new and previous one` | Kelta Next suite (black-box) |
| R24 | `gate-modules.spec.ts › a self route call carries the binding and its delegated token reads only the subtree` | Kelta Next suite (black-box) |
| R25 | `gate-modules.spec.ts › a route with no tree is refused below the root and the module is not called` | Kelta Next suite (black-box) |
| R26 | `gate-modules.spec.ts › a delegated token does not administer nodes` | Kelta Next suite (black-box) |
| R27 | `gate-modules.spec.ts › a module event at A2 runs its flow at A2` | Kelta Next suite (black-box) |
| R28 | `gate-escalation.spec.ts › E1` … `› E12` (one case each, titled by the attempt), then `› after every attempt the root reads the tree, assignments and records unchanged` | Kelta Next suite (black-box) |
| R29 | `gate-sessions.spec.ts › a switch from A1 to B1 and back moves every read and ends the old token and socket` | Kelta Next suite (black-box) |
| R30 | `gate-sessions.spec.ts › removing the B1 assignment ends B1 and keeps A1` | Kelta Next suite (black-box) |
| R31 | `gate-sessions.spec.ts › suspending A2 ends A2 and A2-dept and nothing else, and reactivation restores them` | Kelta Next suite (black-box) |
| R32, C10 | `test_isolation.py › a closed-list item without a claim is refused`, `› a surface claim without a sibling-blind and an ancestor-sees case is refused unless rootOnly`, `› the schema refuses an unknown mechanism` | kn-dev |
| R33, C11 | `test_isolation.py › lint refuses a case id the listing does not hold`, `› lint refuses a case p9.yaml does not select`; the `acceptance` workflow runs `isolation.py lint` | kn-dev |
| R34 | `test_isolation.py › generate refuses a gate that did not pass`, `› refuses a claim case missing from a run or not passed in all four`, `› refuses a list hash other than the runs'`, `› reads tree-operations.json at commits.knDev`, `› the same inputs give the same bytes` | kn-dev |
| R35 | `test_isolation.py › the report holds every section`, `› the report names no id, host or email of the run` (a fixture gate.json with ids in its problems and case data) | kn-dev |
| R36 | `test_isolation.py › --check fails on a hand edit`, `› --check fails on a report without p9-gate.json`, `› --check fails on a catalog changed since the evidence`; the `parity` workflow runs it | kn-dev |
| R37, C14 | `test_gate_workflow.py › release refuses a commit without a passing phase 9 pair once phase 9 has exited`, `› the release PR commits the pair's three reports` | kn-dev |
| C9 | the suite's README and inventory table list the four files (`extract_acceptance.py --sync-features`) | kn-dev |
| C16 | `scripts/codeowners.py --check` | kn-dev |

## 7. Contracts touched

- `acceptance/gate/schema/gate-list.schema.json`: `wholePhase` (C2); the `fixture` enum gains
  `kn-org-tree` (C3).
- `acceptance/org-tree/isolation.schema.json` (new, C10).
- `schemas/distribution.schema.json`: unchanged (Pebble and the stand-in are `infrastructure`
  entries; kn-billing keeps its `modules` key).
- No kn-protocol change: the gate adds no operation, event or schema of the platform.

## 8. Docs to update

- `.claude/docs/gate.md`: the Phase 9 list (ungrouped, `wholePhase`, entries by slice family,
  R4's Phase 5 condition), the report and its generator, and the pass once it exits.
- `.claude/docs/acceptance.md`: `org-tree` as a gate suite from `p9.yaml`; the catalog lint.
- `.claude/docs/stacks.md`: the Phase 9 test and gate overlays (Pebble, the DNS stand-in, the
  edge's TLS port, kn-billing's node-plans image).
- `.claude/docs/distribution.md`: `pin --phase 9`; R37's release rule.
- `acceptance/gate/README.md`: → The Phase 9 list; the `kn-org-tree` fixture.
- `acceptance/org-tree/README.md`: the gate's files and environment, the catalog.
- `inventory/README.md`: parity v9 and the isolation report.
- [`README.md`](README.md): row 14 and the status; ROADMAP's Phase 9 at the exit (C13).
- **Security paths** (CLAUDE.md rule 10), added to `.github/security-paths.yaml` in the build:
  - `/acceptance/org-tree/isolation.yaml` and `/acceptance/org-tree/isolation.schema.json`, spec
    p9/14: "what the provider's isolation evidence claims";
  - `/inventory/gen/isolation.py`, spec p9/14: "decides whether a gate run proves the isolation
    claims, and writes the provider's evidence";
  - `/compose/overlays/p9.test.yaml`, `/compose/overlays/split.p9.test.yaml`,
    `/compose/overlays/p9.gate.yaml`, `/compose/overlays/split.p9.gate.yaml`, spec p9/14 (with
    p9/10's `/compose/overlays/domains.yaml`): "decide which ACME CA and DNS resolver the Phase 9
    stacks' platform trusts".
  - Already covered: `.github/workflows/parity.yml` and `release.yml` (`/.github/`).

## 9. Reviewer bot

Pending.
