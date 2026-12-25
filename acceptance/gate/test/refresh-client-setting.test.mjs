import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const source = readFileSync(new URL('../../platform/identity-refresh-client.sh', import.meta.url), 'utf8');
const edit = source.slice(source.indexOf('# 2. Edit the stored platform value'), source.indexOf('# 4. kn-identity'));
const initial = [{ clientId: 'kelta-platform', redirectUris: ['https://example.test/callback'] }, { clientId: 'kn-gate-tokens' }];

test('refresh fixture preserves registered clients when the effective setting is stale', () => {
  const result = spawnSync('bash', ['-c', `
set -euo pipefail
WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
api_base=https://example.test/platform; api=(fixture-auth); suites_slug=gate-a
TEMPLATE_CLIENT_ID=kelta-platform; REFRESH_CLIENT_ID=kn-gate-refresh; SIGN_IN_CLIENT_ID=kn-gate-tokens; NO_REFRESH_CLIENT_ID=''
die() { echo "$1" >&2; exit 1; }
http() {
  case "$2 $3" in
    'GET https://example.test/platform/api/admin/setting-values?filter%5Bkey%5D=identity.clients&filter%5Bscope%5D=platform')
      printf '%s' '${JSON.stringify({ data: [{ id: 'stored', attributes: { key: 'identity.clients', scope: 'platform', value: initial } }] })}' > "$1"; printf 200;;
    'GET https://example.test/platform/api/admin/settings/identity.clients')
      printf '%s' '${JSON.stringify({ data: { attributes: { value: [initial[0]] } } })}' > "$1"; printf 200;;
    'PATCH https://example.test/platform/api/admin/setting-values/stored')
      cat > "$WORK/patch"; printf '{}' > "$1"; printf 200;;
    *) die "unexpected HTTP request: $2 $3";;
  esac
}
${edit}
cat "$WORK/patch"
`], { encoding: 'utf8' });
  assert.equal(result.status, 0, result.stderr);
  const clients = JSON.parse(result.stdout).data.attributes.value;
  assert.deepEqual(clients.map(client => client.clientId), ['kelta-platform', 'kn-gate-tokens', 'kn-gate-refresh']);
  assert.equal(clients[2].refreshTokens, true);
});
