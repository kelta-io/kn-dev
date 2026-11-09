import { describe, expect, it } from 'vitest';
import {
  codeSegment,
  credentialType,
  DraftError,
  memberField,
  propertiesDraft,
  propertiesValue,
  secretValue,
  TEST_CODES,
  testResult,
} from './credentials.ts';

const SMTP = credentialType({
  key: 'smtp-login',
  displayName: 'SMTP login',
  scopes: ['platform'],
  testable: true,
  propertiesSchema: {
    type: 'object',
    required: ['host', 'username'],
    properties: {
      host: { type: 'string', title: 'Relay host', format: 'hostname' },
      username: { type: 'string', title: 'Username' },
      port: { type: 'integer', default: 587 },
      verbose: { type: 'boolean' },
      extra: { type: 'object' },
    },
  },
  secretSchema: {
    type: 'object',
    required: ['password'],
    properties: { password: { type: 'string', title: 'Password', writeOnly: true, maxLength: 1024 } },
  },
});

describe('the vault model', () => {
  it('reads a credential type and refuses a row without a key', () => {
    expect(SMTP?.scopes).toEqual(['platform']);
    expect(SMTP?.propertiesSchema.required).toEqual(['host', 'username']);
    expect(Object.keys(SMTP?.secretSchema.properties ?? {})).toEqual(['password']);
    expect(credentialType({ displayName: 'No key' })).toBeNull();
    expect(credentialType({ key: 'bare' })).toMatchObject({
      displayName: 'bare',
      scopes: [],
      propertiesSchema: { properties: {}, required: [] },
      testable: false,
    });
  });

  it('a secret member is a write-only text field; an edit replaces its description with the keep hint', () => {
    const member = SMTP?.secretSchema.properties.password ?? {};
    expect(memberField('secret-password', member, { required: false, secret: true, keepHint: 'Keep' })).toMatchObject({
      name: 'secret-password',
      displayName: 'Password',
      type: 'STRING',
      writeOnly: true,
      required: false,
      description: 'Keep',
      maxLength: 1024,
    });
    const property = memberField('property-port', { type: 'integer' }, { required: true });
    expect(property).toMatchObject({ type: 'INTEGER', required: true, displayName: 'property-port' });
    expect(property).not.toHaveProperty('writeOnly');
    expect(memberField('u', { type: 'string', format: 'uri' }, { required: false }).type).toBe('URL');
  });

  it('drafts properties from defaults or stored values and writes them back typed', () => {
    const schema = SMTP?.propertiesSchema ?? { properties: {}, required: [] };
    expect(propertiesDraft(schema, null)).toEqual({ host: '', username: '', port: '587', verbose: false, extra: '' });
    const stored = propertiesDraft(schema, { host: 'smtp.example.com', port: 25, verbose: true, extra: { a: 1 } });
    expect(stored).toEqual({ host: 'smtp.example.com', username: '', port: '25', verbose: true, extra: '{"a":1}' });
    expect(propertiesValue(schema, { ...stored, username: 'relay' })).toEqual({
      host: 'smtp.example.com',
      username: 'relay',
      port: 25,
      verbose: true,
      extra: { a: 1 },
    });
    expect(() => propertiesValue(schema, { ...stored, port: '2.5' })).toThrow(DraftError);
    expect(() => propertiesValue(schema, { ...stored, extra: '{' })).toThrow(DraftError);
  });

  it('a blank secret is omitted (kept), a typed one is sent whole, and clear sends null', () => {
    expect(secretValue({}, false)).toBeUndefined();
    expect(secretValue({ password: '' }, false)).toBeUndefined();
    expect(secretValue({ password: 'canary-secret' }, false)).toEqual({ password: 'canary-secret' });
    expect(secretValue({ password: 'canary-secret' }, true)).toBeNull();
  });

  it('a test result is read only from its closed status and code', () => {
    expect(testResult({ status: 'PASSED', code: 'OK', httpStatus: 200 })).toEqual({ status: 'PASSED', code: 'OK' });
    expect(testResult({ status: 'FAILED', code: 'REJECTED' })).toEqual({ status: 'FAILED', code: 'REJECTED' });
    expect(testResult({ status: 'FAILED', code: 'Bad token canary-secret' })).toBeNull();
    expect(testResult({ status: 'MAYBE', code: 'OK' })).toBeNull();
    expect(testResult(null)).toBeNull();
  });

  it('a code is a ui-messages key segment: no underscore', () => {
    expect(codeSegment('SECRET_MISSING')).toBe('secret-missing');
    for (const code of TEST_CODES)
      expect(`core.credentialTest.code.${codeSegment(code)}`).toMatch(/^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9-]+)+$/);
  });
});
