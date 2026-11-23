// acceptance/metadata-contract/schemas/ holds copies of kn-protocol's meta-schemas, which the suite
// compiles with Ajv. A copy that falls behind refuses what the platform serves: #724 added
// `x-kn-principal-email` to kn-protocol's config type meta-schema only, and four cases failed in
// Phase 5 gate diagnostics 2 and 3. Each copy must equal its kn-protocol file byte for byte.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { REPO_ROOT } from "../lib/list.mjs";

const COPIES = {
  "config-type-schema.v1.schema.json": "kn-protocol/schemas/config/config-type-schema.v1.schema.json",
  "config-graph.v1.schema.json": "kn-protocol/schemas/config/config-graph.v1.schema.json",
  "collection-type-schema.v1.schema.json": "kn-protocol/schemas/metadata/collection-type-schema.v1.schema.json",
};

for (const [copy, source] of Object.entries(COPIES)) {
  test(`metadata-contract's ${copy} is kn-protocol's`, () => {
    const ours = readFileSync(path.join(REPO_ROOT, "acceptance/metadata-contract/schemas", copy));
    const theirs = readFileSync(path.join(REPO_ROOT, source));
    assert.ok(ours.equals(theirs), `copy ${source} to acceptance/metadata-contract/schemas/${copy}`);
  });
}
