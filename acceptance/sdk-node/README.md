# Installed Node SDK against real Core

This probe prepares P2/10 and P2/39 installed-package integration coverage. It has
not run against the final coherent candidate and does not claim a live pass.
It is separate from the official full-phase gate; milestone wiring follows review.

Run from a disposable integration stack with its normal private fixtures:

```sh
python3 scripts/node_sdk_probe.py --distribution candidates/<reviewed-source-candidate>.yaml
```

Required environment: `API_BASE_URL`, tenant-admin `API_TOKEN`, and
`KN_GATE_SECRETS` pointing to the owned mode-0600 private fixture inventory.
The existing Actions reader uses `KN_GATE_GH_TOKEN`/`GITHUB_TOKEN` or its normal
local read credential. Credentials are never command-line arguments. Install the
locked Python distribution requirements and metadata-contract suite's locked npm
tools first; Node 24 and npm must be on PATH.

Before any SDK archive code executes, the launcher validates the phase2 candidate,
its exact SDK main CI and trusted publisher/current-attempt artifact, required
installed-package proof, archive checksum, bounded archive membership and clean
exact-source provenance. A missing artifact, wrong source or unsafe archive fails.
It uses the existing strict readers; a local tarball or standalone receipt cannot
replace authoritative provenance. The rest of the candidate/stack is verified by
the normal milestone preflight, not certified by this SDK-specific probe alone.

Only then does npm install that archive offline with lifecycle scripts disabled in
a fresh private directory. There are no workspace links, SDK source aliases,
React/browser dependencies or forwarded Actions/deploy/npm credentials. The
compiler is the locked metadata-suite tool; the generated consumer resolves the
SDK solely from its own node_modules, with NodeNext, strict types and ES2023
without DOM/React globals.

The installed SDK creates two fresh related collections through ordinary APIs,
reads `/api/me` and grants the current profile CRUD only on those collections. It
waits a bounded period for real metadata/grant propagation and never retries a
write. It mints a real self PAT through the JWT session, registers it in the private
scan inventory before use, and uses the PAT for actual collection discovery,
live CLI generation/check, schema generation and typed record operations. Coverage
includes create/read/PATCH/delete, strong ETags and a rejected stale write,
filters, multi-key sort, paging/next links, sparse fieldsets, include, related()
and includedIndex(). Unknown write/query fields must fail TypeScript compilation.

The PAT, own grants and own collections are cleaned up even on failure. Cleanup
failure cannot produce PASS. The directory and subprocess output are private and
removed; output is exactly one fixed nonsecret PASS line or a redacted FAIL. On failure,
only the allowlisted stage (install/import/metadata/CLI/compile/CRUD/cleanup) is
reported; raw SDK, API, compiler and npm output is never retained.
Incomplete PAT capture leaves the existing scanner's fail-closed private marker.
Portable unit stubs test boundaries/redaction only and never count as real Core
integration evidence.

For future runner wiring, the host must retain the strictly verified exact archive
from preflight and transport it privately into the runner, then recheck its bound
checksum/provenance before execution. This change does not distribute Actions
credentials to the runner or alter the official phase list. That transport and the
final reviewed artifact/cohort remain required before milestone execution.

For a named milestone, the trusted host now prepares private custody before starting suites:

```sh
python3 scripts/node_sdk_bundle.py --distribution candidates/<reviewed>.yaml --output <new-private-directory>
```

The host still performs authenticated exact-main-CI, publisher/current-attempt and artifact
membership checks. Its closed receipt retains the complete canonical candidate hash, selected
SDK commit and Node run/artifact IDs, actual runtime checkout/main-history proofs, publisher
Node proof and archive provenance. This receipt is a trusted-host custody record, **not a
signature or a replacement for authoritative host verification**. The host directly copies the
owned700 directory/600 files into the runner's private tmpfs and retains the nonsecret receipt.

The runner uses `--prepared <private-directory>` alongside its separately selected distribution.
It rejects missing/mixed/tampered/unsafe files, revalidates exact identities, proof fields and
archive bytes, then installs a private verified byte copy offline. It never creates an Actions
client or receives a GitHub/deploy/npm credential. The SDK tool Python modules and their hashed
requirements are runner tooling; the runner image builds no SDK/application package. Those tool
inputs now participate in the runner image cache key. A missing bundle fails the selected probe;
no real manifest, count freeze or live pass is supplied by this transport change.
