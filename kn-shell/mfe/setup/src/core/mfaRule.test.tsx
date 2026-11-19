// kn-dev spec p5/05 C14: the MFA rule editor, through `kn.config-editor`'s `fieldEditors`.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { jsonApi, list } from '../../../../src/testing/shell.tsx';
import { ConfigEditor } from '../blocks/config/ConfigEditor.tsx';
import { renderBlock } from '../testing.tsx';
import { ACCEPT_AMR, ruleOf, toggled, withRequired } from './mfaRule.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const SCHEMA = {
  name: 'auth-methods',
  displayName: 'Sign-in methods',
  systemCollection: true,
  readOnly: false,
  displayField: 'name',
  kind: 'config',
  tenancy: 'tenant',
  fields: [
    { name: 'name', displayName: 'Name', type: 'STRING', required: true },
    { name: 'kind', displayName: 'Kind', type: 'STRING', required: true },
    { name: 'mfa', displayName: 'MFA', type: 'JSON', required: true },
  ],
};
const method = (kind: string, mfa: unknown) => ({
  type: 'auth-methods',
  id: ID,
  attributes: { name: 'main', kind, mfa },
  links: { self: `/acme-co/api/auth-methods/${ID}` },
  meta: { version: 1 },
});
const profile = (name: string, n: number) => ({
  type: 'profiles',
  id: `0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f2${n}`,
  attributes: { name },
  links: { self: `/acme-co/api/profiles/${n}` },
});
const FIELD_TYPES = () =>
  list(
    [
      ['STRING', 'text', 'string'],
      ['JSON', 'json', 'json'],
    ].map(([key, renderer, storageType]) => ({
      type: 'field-types',
      id: key,
      attributes: { key, displayName: key, renderer, formatter: null, storageType, companions: [], active: true },
    })),
    '/api/field-types',
  );
function api(kind: string, mfa: unknown) {
  return {
    'GET /api/field-types': FIELD_TYPES,
    'GET /api/admin/config/types/auth-methods': () =>
      jsonApi(200, { data: { type: 'config-types', id: 'auth-methods', attributes: { name: 'auth-methods' } } }),
    'GET /api/collection-definitions/auth-methods': () =>
      jsonApi(200, { data: { type: 'collection-definitions', id: 'auth-methods', attributes: SCHEMA } }),
    [`GET /api/auth-methods/${ID}`]: () => jsonApi(200, { data: method(kind, mfa) }),
    [`PATCH /api/auth-methods/${ID}`]: () => jsonApi(200, { data: method(kind, mfa) }),
    'GET /api/profiles': () => list([profile('Admins', 1), profile('Staff', 2)], '/api/profiles'),
  };
}
const mfaOf = (body: unknown): unknown =>
  (body as { data?: { attributes?: { mfa?: unknown } } } | undefined)?.data?.attributes?.mfa;
const PROPS = {
  configType: 'auth-methods',
  id: ID,
  listRoute: 'core.auth-methods',
  recordRoute: 'core.auth-methods.edit',
  fieldEditors: { mfa: 'core.auth-methods.mfa-rule', name: 'test.no-such-editor' },
};

describe('the MFA rule editor', () => {
  it('replaces the JSON control and saves the chosen profiles', async () => {
    const { user, requests } = renderBlock(ConfigEditor, PROPS, { api: api('password', { required: 'never' }) });
    expect(await screen.findByTestId('mfa-rule')).toBeVisible();
    expect(screen.getByTestId('mfa-rule-never')).toBeChecked();
    expect(screen.queryByTestId('mfa-rule-accept-amr')).toBeNull();
    await user.click(screen.getByTestId('mfa-rule-profiles'));
    await user.click(await screen.findByRole('checkbox', { name: 'Staff' }));
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(requests.some((request) => request.method === 'PATCH')).toBe(true));
    const patch = requests.find((request) => request.method === 'PATCH');
    expect(mfaOf(patch?.body)).toEqual({
      required: 'profiles',
      profiles: ['Staff'],
    });
    const read = requests.find((request) => request.path === '/api/profiles');
    expect(read?.query.get('sort')).toBe('name');
  });

  it("offers the provider's factors on an oidc method only", async () => {
    const { user, requests } = renderBlock(ConfigEditor, PROPS, {
      api: api('oidc', { required: 'always', acceptAmr: ['otp'] }),
    });
    expect(await screen.findByTestId('mfa-rule-accept-amr')).toBeVisible();
    expect(screen.getByTestId('mfa-rule-amr-otp')).toBeChecked();
    expect(screen.queryByTestId('mfa-rule-profiles')).not.toBeChecked();
    await user.click(screen.getByTestId('mfa-rule-amr-hwk'));
    await user.click(screen.getByTestId('mfa-rule-amr-otp'));
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(requests.some((request) => request.method === 'PATCH')).toBe(true));
    const patch = requests.find((request) => request.method === 'PATCH');
    expect(mfaOf(patch?.body)).toEqual({
      required: 'always',
      acceptAmr: ['hwk'],
    });
  });

  it('keeps the rule shape the schema asks', () => {
    expect(withRequired({ required: 'profiles', profiles: ['A'], acceptAmr: ['mfa'] }, 'always')).toEqual({
      required: 'always',
      acceptAmr: ['mfa'],
    });
    expect(withRequired({ required: 'never' }, 'profiles')).toEqual({ required: 'profiles', profiles: [] });
    expect(toggled({ required: 'always', acceptAmr: ['otp'] }, 'acceptAmr', 'otp', false)).toEqual({
      required: 'always',
    });
    expect(toggled({ required: 'profiles', profiles: ['B'] }, 'profiles', 'A', true)).toEqual({
      required: 'profiles',
      profiles: ['A', 'B'],
    });
    expect(ruleOf('not json')).toBeNull();
    expect(ruleOf('[]')).toBeNull();
  });

  it("offers exactly auth-method-mfa.v1's acceptAmr values", () => {
    const schema = JSON.parse(
      readFileSync(
        join(__dirname, '../../../../../kn-protocol/schemas/identity/auth-method-mfa.v1.schema.json'),
        'utf8',
      ),
    ) as { properties: { acceptAmr: { items: { enum: string[] } } } };
    expect([...ACCEPT_AMR]).toEqual(schema.properties.acceptAmr.items.enum);
  });
});
