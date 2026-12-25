import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const source = readFileSync(new URL('../fixtures.sh', import.meta.url), 'utf8');
const ready = source.match(/^profile_ready\(\) \{[\s\S]*?^\}/m)?.[0];
assert(ready);

function run(statuses, budget = 5) {
  return spawnSync('bash', ['-c', `
set -euo pipefail
WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
A_BASE=https://example.test/gate-a; TENANT_A=gate-a; SETTLE_SECONDS=${budget}
printf '%s\\n' ${statuses.join(' ')} >"$WORK/statuses"
step() { printf '%s\\n' "$1" >&2; }
die() { printf '%s\\n' "$1" >&2; exit 1; }
errors_of() { printf '%s' 'fixture response'; }
sleep() { :; }
api() {
  [[ "$3" == GET ]] || die "unexpected mutation"
  local status
  status="$(head -n1 "$WORK/statuses")"
  [[ -n "$status" ]] || die 'unexpected retry'
  tail -n +2 "$WORK/statuses" >"$WORK/next"; mv "$WORK/next" "$WORK/statuses"
  printf '{"data":[{"id":"profile-1"}]}' >"$2"
  printf '%s' "$status"
}
${ready}
profile_ready 'Standard User'
cat "$WORK/profiles"
`], { encoding: 'utf8' });
}

test('profile fixture waits for a read after authorization changes', () => {
  const result = run([503, 503, 200]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(JSON.parse(result.stdout).data[0].id, 'profile-1');
  assert.match(result.stderr, /authorization converged/);
});

test('profile fixture refuses denials and a depleted readiness budget', () => {
  const denied = run([403, 200]);
  assert.equal(denied.status, 1);
  assert.match(denied.stderr, /answered 403/);
  const exhausted = run([503, 200], 0);
  assert.equal(exhausted.status, 1);
  assert.match(exhausted.stderr, /answered 503/);
});
