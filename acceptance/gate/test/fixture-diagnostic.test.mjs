import test from 'node:test';
import assert from 'node:assert/strict';
import { classifyFixtureFailure } from '../fixture-diagnostic.mjs';

test('fixture failure exports only a closed stage, category and numeric HTTP failure', () => {
  const secret = 'never-export-this-token';
  for (const text of [
    `fixtures: first access: the platform admin\nclaim ${secret} answered 403\n`,
    `fixtures: first access: tenants gate-a and gate-b\n${secret}\ncredential inventory incomplete`,
    `fixtures: the stack origin ${secret}\nCannot find module '${secret}'`,
    `${secret}\nfixtures: ${secret} answered 500`,
  ]) {
    const result = classifyFixtureFailure(text);
    assert.deepEqual(Object.keys(result), ['kind', 'stage', 'category', 'httpStatus']);
    assert.equal(result.kind, 'fixture-failure');
    assert.ok(['inputs', 'platform-first-access', 'tenant-first-access', 'stack-origin'].includes(result.stage));
    assert.ok(!JSON.stringify(result).includes(secret));
  }
  assert.deepEqual(classifyFixtureFailure('fixtures: first access: the platform admin\nclaim answered 403'), {
    kind: 'fixture-failure', stage: 'platform-first-access', category: 'first-access', httpStatus: 403,
  });
  assert.equal(classifyFixtureFailure('answered 200; status token-canary').httpStatus, null);
});
