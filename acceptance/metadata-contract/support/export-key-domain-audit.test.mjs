import assert from 'node:assert/strict';
import test from 'node:test';
import { auditKeyDomains } from './export-key-domain-audit.mjs';
const schema = (type, properties, key = ['name']) => ({ 'x-kn-type': type, properties,
  'x-kn-natural-key': key, 'x-kn-natural-key-separator': ':' });

test('recursive Unicode composite key bounds include referenced keys, separators and path overhead', () => {
  const result = auditKeyDomains([
    schema('profiles', { name: { type: 'string', maxLength: 255 } }),
    schema('fields', { name: { type: 'string', maxLength: 201 } }),
    schema('profile-field-permissions', {
      profile: { type: 'string', maxLength: 36, 'x-kn-ref': { scope: 'tenant', type: 'profiles' } },
      field: { type: 'string', 'x-kn-ref': { scope: 'tenant', type: 'fields' } },
    }, ['profile', 'field']),
  ]).find(row => row.type === 'profile-field-permissions');
  assert.equal(result.encodedKeyBytes, 5475);
  assert.ok(result.conservativePathBytes > 4096 && result.conservativePathBytes < 8192);
  assert.equal(result.conservativeChunks, 31);
});

test('unbounded, cyclic, missing-target and oversized future registrations fail closed', () => {
  for (const input of [
    [schema('profiles', { name: { type: 'string' } })],
    [schema('profiles', { name: { type: 'string', maxLength: 2000 } })],
    [schema('profiles', { name: { type: 'string', 'x-kn-ref': { scope: 'tenant', type: 'profiles' } } })],
    [schema('profiles', { name: { type: 'string', 'x-kn-ref': { scope: 'tenant', type: 'absent' } } })],
  ]) assert.throws(() => auditKeyDomains(input));
});
