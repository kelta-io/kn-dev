import test from 'node:test';
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
const run = promisify(execFile);
const source = readFileSync(new URL('../fixtures.sh', import.meta.url), 'utf8');
const helper = source.match(/^wait_platform_authorization\(\) \{[\s\S]*?^\}/m)?.[0];
assert(helper);

async function barrier(firstStatus, recover) {
  const directory = mkdtempSync(path.join(tmpdir(), 'kn-authz-readiness-'));
  const counter = path.join(directory, 'calls');
  const body = `set -euo pipefail
WORK="$FIXTURE_WORK"; PLATFORM_BASE=http://platform.invalid/dev
api() {
  printf x >> "$FIXTURE_COUNTER"
  local count; count="$(wc -c < "$FIXTURE_COUNTER")"
  if [[ "$FIXTURE_RECOVER" == 1 && "$count" -gt 1 ]]; then printf 200; else printf '%s' "$FIXTURE_STATUS"; fi
}
errors_of() { printf 'closed diagnostic'; }
die() { printf 'fixture precondition failed\\n' >&2; exit 1; }
${helper}
wait_platform_authorization
`;
  try {
    let success = true;
    try {
      await run('bash', ['-c', body], { timeout: 12000, env: { ...process.env,
        FIXTURE_WORK: directory, FIXTURE_COUNTER: counter, FIXTURE_RECOVER: recover ? '1' : '0', FIXTURE_STATUS: String(firstStatus) } });
    } catch (error) {
      assert.equal(error.code, 1); // A real deadline/refusal, never a killed test process.
      success = false;
    }
    return { success, calls: readFileSync(counter).length };
  } finally { rmSync(directory, { recursive: true, force: true }); }
}
test('known positive admin waits for a fresh authorization view before any setting write', async () => {
  for (const status of [403, 503]) assert.deepEqual(await barrier(status, true), { success: true, calls: 2 });
  assert.deepEqual(await barrier(200, false), { success: true, calls: 1 });
  assert.deepEqual(await barrier(401, true), { success: false, calls: 1 });
  const refused = await barrier(403, false);
  assert.equal(refused.success, false);
  assert(refused.calls >= 1 && refused.calls <= 6);
});
