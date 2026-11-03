import test from 'node:test';
import assert from 'node:assert/strict';
import { classifyAuthorizationLogs } from '../authz-diagnostic.mjs';
import { classifyFixtureFailure } from '../fixture-diagnostic.mjs';

test('closed authorization observations retain states without reflecting private log context', () => {
  const secret = 'private-token-and-tenant-canary';
  const result = classifyAuthorizationLogs(`${secret} authz.error: tenant policy snapshot unusable: ready=true, usable=false, installed=1, minimum=0, tenant_epoch=46, follower_epoch=8 ${secret}\nauthz.denied ${secret}`);
  assert.deepEqual(result, { kind: 'authorization-failure-diagnostic', reasons: ['tenant policy snapshot unusable'],
    states: [{ ready: true, usable: false, installed: 1, minimum: 0, tenantEpoch: 46, followerEpoch: 8 }], deniedEvents: 1, errorEvents: 1 });
  assert(!JSON.stringify(result).includes(secret));
  assert.equal(classifyAuthorizationLogs('tenant policy snapshot unusable: ready=true, usable=false, installed=999999999999999999999, minimum=0, tenant_epoch=1, follower_epoch=1').states.length, 0);
  assert.equal(classifyAuthorizationLogs(Array(30).fill('tenant policy snapshot unusable: ready=true, usable=false, installed=1, minimum=0, tenant_epoch=1, follower_epoch=1').join('\n')).states.length, 20);
});
test('fixture setting stage and permission classification are fixed values', () => {
  assert.deepEqual(classifyFixtureFailure('fixtures: setting value notify.smtp.host\nPOST answered 403 [{"detail":"Insufficient permissions secret-canary"}]\ncredential inventory incomplete'), {
    kind: 'fixture-failure', stage: 'setting-smtp-host', category: 'insufficient-permissions', httpStatus: 403,
  });
});
