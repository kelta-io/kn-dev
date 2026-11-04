import assert from 'node:assert/strict';
import { test } from 'node:test';
import Ajv2020 from 'ajv/dist/2020.js';
import { registerEmbeddedResources } from './compound-schema.ts';

const id = 'https://schemas.example.test/recursive';
const schema = {
  $id: 'https://schemas.example.test/compound', type: 'object', additionalProperties: false,
  properties: { variables: { $ref: id } }, required: ['variables'],
  $defs: { recursive: { $id: id, type: 'object', additionalProperties: false,
    properties: { value: { type: 'string' }, children: { type: 'array', items: { $ref: id } } } } },
};
test('embedded recursive resource compiles with strict validation and rejects nested invalid data', () => {
  const ajv = new Ajv2020({ strict: true, allErrors: true });
  registerEmbeddedResources(ajv, schema);
  const validate = ajv.compile(schema);
  assert.equal(validate({variables: {value: 'root', children: [{value: 'child'}]}}), true);
  assert.equal(validate({variables: {children: [{value: 7}]}}), false);
  assert.equal(validate({variables: {children: [{unexpected: true}]}}), false);
});
test('registration does not invent a missing external resource or fetch it', () => {
  const ajv = new Ajv2020({ strict: true });
  const missing = {...schema, $defs: {}};
  registerEmbeddedResources(ajv, missing);
  assert.throws(() => ajv.compile(missing), /can't resolve reference/);
});
