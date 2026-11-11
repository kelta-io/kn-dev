import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { PlatformCredentials } from './PlatformCredentials.tsx';

const ID = '019a4b2c-3d4e-7f50-8a61-0000000000e1';
const PATH = '/api/admin/platform-credentials';
const CANARY = 'canary-secret-7f3a';

const SMTP = {
  type: 'credential-types',
  id: '019a4b2c-3d4e-7f50-8a61-0000000000a1',
  attributes: {
    key: 'smtp-login',
    displayName: 'SMTP login',
    scopes: ['platform'],
    testable: true,
    propertiesSchema: {
      type: 'object',
      additionalProperties: false,
      required: ['host', 'username'],
      properties: {
        host: { type: 'string', title: 'Relay host', format: 'hostname', 'x-kn-secret-binding': true },
        username: { type: 'string', title: 'Username' },
      },
    },
    secretSchema: {
      type: 'object',
      additionalProperties: false,
      required: ['password'],
      properties: { password: { type: 'string', title: 'Password', writeOnly: true } },
    },
  },
};
const GITHUB = {
  type: 'credential-types',
  id: '019a4b2c-3d4e-7f50-8a61-0000000000a2',
  attributes: {
    key: 'github-token',
    displayName: 'GitHub token',
    scopes: ['tenant'],
    testable: true,
    propertiesSchema: { type: 'object', properties: {} },
    secretSchema: { type: 'object', properties: { token: { type: 'string', writeOnly: true } } },
  },
};

// The field-types catalog the controls read (kn-core's seed rows the vault's schemas map to).
const FIELD_TYPES = () =>
  list(
    [
      ['STRING', 'text', 'string'],
      ['URL', 'url', 'string'],
      ['INTEGER', 'integer', 'integer'],
      ['BOOLEAN', 'checkbox', 'boolean'],
      ['JSON', 'json', 'json'],
    ].map(([key, renderer, storageType]) => ({
      type: 'field-types',
      id: key,
      attributes: { key, displayName: key, renderer, formatter: null, storageType, companions: [], active: true },
    })),
    '/api/field-types',
  );

const credential = (attributes: Record<string, unknown> = {}) => ({
  type: 'platform-credentials',
  id: ID,
  attributes: {
    name: 'relay-login',
    displayName: 'Relay login',
    credentialType: 'smtp-login',
    description: null,
    active: true,
    properties: { host: 'smtp.example.com', username: 'kelta' },
    secretSet: true,
    secretUpdatedAt: '2026-11-08T12:00:00Z',
    lastTestedAt: '2026-11-08T12:05:00Z',
    lastTestStatus: 'FAILED',
    lastTestCode: 'REJECTED',
    ...attributes,
  },
  links: { self: `/acme-co${PATH}/${ID}` },
});

function setup(routes: Record<string, ApiHandler> = {}, rows: readonly unknown[] = [credential()]) {
  const writes: ApiRequest[] = [];
  const record =
    (answer: ApiHandler): ApiHandler =>
    (request) => {
      writes.push(request);
      return answer(request);
    };
  const view = renderBlock(
    PlatformCredentials,
    {},
    {
      api: {
        [`GET ${PATH}`]: () => list(rows, PATH),
        'GET /api/credential-types': () => list([GITHUB, SMTP], '/api/credential-types'),
        'GET /api/field-types': FIELD_TYPES,
        [`POST ${PATH}`]: record(() => jsonApi(201, { data: credential() })),
        [`PATCH ${PATH}/${ID}`]: record(() => jsonApi(200, { data: credential() })),
        [`DELETE ${PATH}/${ID}`]: record(() => jsonApi(204)),
        ...Object.fromEntries(Object.entries(routes).map(([key, handler]) => [key, record(handler)])),
      },
    },
  );
  return { ...view, writes };
}

describe('kn.platform-credentials', () => {
  it('has exactly one h1, also with the embedded credential form open', async () => {
    const { user } = setup();
    await screen.findByTestId('platform-credential-row');
    expect(screen.getAllByRole('heading', { level: 1 })).toHaveLength(1);
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Platform credentials');
    await user.click(await screen.findByTestId('platform-credential-new'));
    await screen.findByTestId('credential-editor-form');
    expect(screen.getAllByRole('heading', { level: 1 })).toHaveLength(1);
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Platform credentials');
  });

  it('lists name, type, secret state, last test and active; never a secret', async () => {
    setup();
    const row = await screen.findByTestId('platform-credential-row');
    expect(row).toHaveTextContent('Relay login');
    expect(row).toHaveTextContent('relay-login');
    expect(await within(row).findByText('SMTP login')).toBeInTheDocument();
    expect(row).toHaveTextContent('Secret set');
    expect(within(row).getByTestId('credential-last-test')).toHaveTextContent('FailedREJECTED');
    expect(row).toHaveTextContent('Yes');
  });

  it('creates a credential of a platform type with its properties and a masked secret', async () => {
    const { user, writes } = setup({}, []);
    expect(await screen.findByTestId('empty-state')).toBeInTheDocument();
    await user.click(await screen.findByTestId('platform-credential-new'));
    const editor = screen.getByTestId('credential-editor-form');
    // Only the types whose scopes hold `platform`.
    const type = within(editor).getByLabelText(/^Type/) as HTMLSelectElement;
    expect([...type.options].map((option) => option.value)).toEqual(['smtp-login']);
    await user.type(within(editor).getByLabelText(/^Name/), 'relay-login');
    await user.type(await within(editor).findByLabelText(/^Relay host/), 'smtp.example.com');
    await user.type(within(editor).getByLabelText(/^Username/), 'kelta');
    const password = within(editor).getByLabelText(/^Password/);
    expect(password).toHaveAttribute('type', 'password');
    expect(password).toHaveAttribute('autocomplete', 'new-password');
    await user.type(password, CANARY);
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.method).toBe('POST');
    expect(writes[0]?.body).toEqual({
      data: {
        type: 'platform-credentials',
        attributes: {
          name: 'relay-login',
          credentialType: 'smtp-login',
          displayName: null,
          description: null,
          active: true,
          properties: { host: 'smtp.example.com', username: 'kelta' },
          secret: { password: CANARY },
        },
      },
    });
    expect(await screen.findByTestId('platform-credential-notice')).toHaveTextContent('Credential saved');
    expect(screen.queryByTestId('credential-editor-form')).not.toBeInTheDocument();
    expect(document.body.innerHTML).not.toContain(CANARY);
  });

  it('an edit with a blank secret keeps it: the write has no secret member', async () => {
    const { user, writes } = setup();
    const row = await screen.findByTestId('platform-credential-row');
    await user.click(within(row).getByRole('button', { name: 'Edit' }));
    const editor = screen.getByTestId('credential-editor-form');
    expect(within(editor).getByLabelText(/^Name/)).toHaveAttribute('readonly');
    expect(within(editor).getByLabelText(/^Type/)).toBeDisabled();
    const password = await within(editor).findByLabelText(/^Password/);
    expect(password).toHaveValue('');
    expect(editor).toHaveTextContent('Leave blank to keep the stored secret');
    const username = within(editor).getByLabelText(/^Username/);
    await user.clear(username);
    await user.type(username, 'ops');
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.method).toBe('PATCH');
    const body = writes[0]?.body as { data: { attributes: Record<string, unknown> } };
    expect(body.data.attributes).toEqual({
      displayName: 'Relay login',
      description: null,
      active: true,
      properties: { host: 'smtp.example.com', username: 'ops' },
    });
  });

  it('a typed secret replaces it whole, and Clear sends null', async () => {
    const { user, writes } = setup();
    await user.click(
      within(await screen.findByTestId('platform-credential-row')).getByRole('button', { name: 'Edit' }),
    );
    await user.type(await screen.findByLabelText(/^Password/), CANARY);
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    const secretOf = (request: ApiRequest | undefined) =>
      (request?.body as { data: { attributes: { secret: unknown } } } | undefined)?.data.attributes.secret;
    expect(secretOf(writes[0])).toEqual({ password: CANARY });
    await user.click(
      within(await screen.findByTestId('platform-credential-row')).getByRole('button', { name: 'Edit' }),
    );
    await user.click(screen.getByTestId('credential-editor-clear-secret'));
    expect(screen.getByLabelText(/^Password/)).toBeDisabled();
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(2));
    expect(secretOf(writes[1])).toBeNull();
    expect(document.body.innerHTML).not.toContain(CANARY);
  });

  it('says when a binding change cleared the stored secret', async () => {
    const { user } = setup({
      [`PATCH ${PATH}/${ID}`]: () =>
        jsonApi(200, { data: credential({ secretSet: false }), meta: { secretCleared: true } }),
    });
    await user.click(
      within(await screen.findByTestId('platform-credential-row')).getByRole('button', { name: 'Edit' }),
    );
    const host = await screen.findByLabelText(/^Relay host/);
    await user.clear(host);
    await user.type(host, 'smtp2.example.com');
    await user.click(screen.getByTestId('credential-editor-save'));
    expect(await screen.findByTestId('platform-credential-notice')).toHaveTextContent('the stored secret was cleared');
  });

  it("a refused secret shows the vault's own message, never the server's detail", async () => {
    const { user } = setup({
      [`PATCH ${PATH}/${ID}`]: () =>
        apiError(400, 'VALIDATION_ERROR', `detail ${CANARY}`, '/data/attributes/secret/password'),
    });
    await user.click(
      within(await screen.findByTestId('platform-credential-row')).getByRole('button', { name: 'Edit' }),
    );
    await user.type(await screen.findByLabelText(/^Password/), 'x');
    await user.click(screen.getByTestId('credential-editor-save'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent(
      'The secret does not match this credential type.',
    );
    expect(document.body.innerHTML).not.toContain(CANARY);
  });

  it('deletes after a confirm; a credential a setting names is IN_USE', async () => {
    const { user, writes } = setup({
      [`DELETE ${PATH}/${ID}`]: () => apiError(409, 'IN_USE', 'notify.smtp.credential'),
    });
    await user.click(
      within(await screen.findByTestId('platform-credential-row')).getByRole('button', { name: 'Delete' }),
    );
    const dialog = screen.getByTestId('platform-credential-delete-dialog');
    expect(writes).toEqual([]);
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.method).toBe('DELETE');
    expect(await within(dialog).findByTestId('error-message')).toHaveTextContent('A setting names this credential.');
  });

  it('tests a credential through the platform tests', async () => {
    const tests: ApiRequest[] = [];
    const { user } = setup({
      'POST /api/admin/platform-credential-tests': (request) => {
        tests.push(request);
        return jsonApi(201, {
          data: {
            type: 'platform-credential-tests',
            id: '019a4b2c-3d4e-7f50-8a61-0000000000d2',
            attributes: {
              status: 'PASSED',
              code: 'OK',
              httpStatus: null,
              durationMs: 3,
              testedAt: '2026-11-08T12:06:00Z',
            },
            relationships: { credential: { data: { type: 'platform-credentials', id: ID } } },
            links: { self: '/acme-co/api/admin/platform-credential-tests/019a4b2c-3d4e-7f50-8a61-0000000000d2' },
          },
        });
      },
    });
    await user.click(
      within(await screen.findByTestId('platform-credential-row')).getByRole('button', { name: 'Test' }),
    );
    await user.click(screen.getByTestId('credential-test-confirm'));
    expect(await screen.findByTestId('credential-test-result')).toHaveTextContent('Passed');
    expect(tests[0]?.body).toEqual({
      data: {
        type: 'platform-credential-tests',
        relationships: { credential: { data: { type: 'platform-credentials', id: ID } } },
      },
    });
  });

  it('a failed list read shows Retry, which reads again', async () => {
    let reads = 0;
    const { user } = renderBlock(
      PlatformCredentials,
      {},
      {
        api: {
          [`GET ${PATH}`]: () => {
            reads += 1;
            return reads === 1 ? apiError(403, 'FORBIDDEN') : list([credential()], PATH);
          },
          'GET /api/credential-types': () => list([SMTP], '/api/credential-types'),
        },
      },
    );
    const error = await screen.findByTestId('error-message');
    expect(error).toHaveTextContent('Platform credentials could not be loaded');
    expect(screen.queryByTestId('platform-credential-new')).not.toBeInTheDocument();
    await user.click(within(error).getByRole('button', { name: /Retry/ }));
    expect(await screen.findByTestId('platform-credential-row')).toBeInTheDocument();
  });
});
