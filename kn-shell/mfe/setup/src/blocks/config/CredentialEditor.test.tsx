import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { CredentialEditor } from './CredentialEditor.tsx';

const ID = '019a4b2c-3d4e-7f50-8a61-0000000000c1';
const CANARY = 'ghp_canary-secret-91ab';

const type = (key: string, scopes: string[], propertiesSchema: unknown, secretSchema: unknown) => ({
  type: 'credential-types',
  id: `0190a000-0000-7000-8000-${key.length.toString().padStart(12, '0')}`,
  attributes: { key, displayName: key, scopes, testable: true, propertiesSchema, secretSchema },
});
const GITHUB = type(
  'github-token',
  ['tenant'],
  {
    type: 'object',
    required: ['apiBaseUrl', 'repository'],
    properties: {
      apiBaseUrl: { type: 'string', title: 'API base URL', format: 'uri', default: 'https://api.github.com' },
      repository: { type: 'string', title: 'Repository' },
    },
  },
  { type: 'object', required: ['token'], properties: { token: { type: 'string', title: 'Token', writeOnly: true } } },
);
const SMTP = type(
  'smtp-login',
  ['platform'],
  { type: 'object', properties: { host: { type: 'string', title: 'Relay host' } } },
  { type: 'object', properties: { password: { type: 'string', title: 'Password', writeOnly: true } } },
);

const FIELD_TYPES = () =>
  list(
    [
      ['STRING', 'text', 'string'],
      ['URL', 'url', 'string'],
    ].map(([key, renderer, storageType]) => ({
      type: 'field-types',
      id: key,
      attributes: { key, displayName: key, renderer, formatter: null, storageType, companions: [], active: true },
    })),
    '/api/field-types',
  );

const stored = (attributes: Record<string, unknown> = {}) => ({
  type: 'credentials',
  id: ID,
  attributes: {
    name: 'config-repo',
    displayName: 'Config repository',
    credentialType: 'github-token',
    description: null,
    active: true,
    properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
    secretSet: true,
    secretUpdatedAt: '2026-11-08T12:00:00Z',
    lastTestedAt: null,
    lastTestStatus: null,
    lastTestCode: null,
    ...attributes,
  },
  links: { self: `/acme-co/api/credentials/${ID}` },
});

function setup(props: Record<string, unknown>, routes: Record<string, ApiHandler> = {}) {
  const writes: ApiRequest[] = [];
  const record =
    (answer: ApiHandler): ApiHandler =>
    (request) => {
      writes.push(request);
      return answer(request);
    };
  const view = renderBlock(
    CredentialEditor,
    { resource: 'credentials', listRoute: 'core.credentials', recordRoute: 'core.credentials.detail', ...props },
    {
      api: {
        'GET /api/credential-types': () => list([GITHUB, SMTP], '/api/credential-types'),
        'GET /api/field-types': FIELD_TYPES,
        [`GET /api/credentials/${ID}`]: () => jsonApi(200, { data: stored() }, { ETag: '"3"' }),
        'POST /api/credentials': record(() => jsonApi(201, { data: stored() })),
        [`PATCH /api/credentials/${ID}`]: record(() => jsonApi(200, { data: stored() })),
        ...Object.fromEntries(Object.entries(routes).map(([key, handler]) => [key, record(handler)])),
      },
    },
  );
  return { ...view, writes };
}

describe('kn.credential-editor', () => {
  // The block is the page (kn-dev spec p1/11: one h1 per page, blocks render their own); the
  // form's title stays an h2, since kn.platform-credentials embeds the form under its own h1.
  it('a new credential page has one h1, the create title, before the types are read', async () => {
    setup({}, { 'GET /api/credential-types': () => new Promise<never>(() => {}) });
    const heading = await screen.findByRole('heading', { level: 1 });
    expect(heading).toHaveTextContent('New credential');
    expect(screen.queryByTestId('credential-editor-form')).not.toBeInTheDocument();
  });

  it('a new credential page keeps exactly one h1 once its form shows', async () => {
    setup({});
    const form = await screen.findByTestId('credential-editor-form');
    expect(screen.getAllByRole('heading', { level: 1 })).toHaveLength(1);
    expect(screen.getByTestId('credential-editor-title')).toHaveTextContent('New credential');
    expect(form.closest('section')?.querySelector('h2')).toHaveTextContent('New credential');
  });

  it("a credential's page has one h1, its label", async () => {
    setup({ id: ID });
    await screen.findByTestId('credential-editor-form');
    const headings = screen.getAllByRole('heading', { level: 1 });
    expect(headings).toHaveLength(1);
    expect(headings[0]).toHaveTextContent(/^Config repository$/);
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent('Edit Config repository');
  });

  it('creates a tenant credential with its properties and secret; only tenant types are offered', async () => {
    const { user, writes } = setup({});
    const form = await screen.findByTestId('credential-editor-form');
    const select = within(form).getByLabelText(/^Type/) as HTMLSelectElement;
    expect([...select.options].map((option) => option.value)).toEqual(['github-token']);
    await user.type(within(form).getByLabelText(/^Name/), 'config-repo');
    expect(await within(form).findByLabelText(/^API base URL/)).toHaveValue('https://api.github.com');
    await user.type(within(form).getByLabelText(/^Repository/), 'example/config');
    const token = within(form).getByLabelText(/^Token/);
    expect(token).toHaveAttribute('type', 'password');
    expect(token).toHaveAttribute('autocomplete', 'new-password');
    await user.type(token, CANARY);
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.method).toBe('POST');
    expect(writes[0]?.body).toEqual({
      data: {
        type: 'credentials',
        attributes: {
          name: 'config-repo',
          credentialType: 'github-token',
          displayName: null,
          description: null,
          active: true,
          properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
          secret: { token: CANARY },
        },
      },
    });
    expect(await screen.findByTestId('credential-editor-notice')).toHaveTextContent('Credential saved');
    expect(document.body.innerHTML).not.toContain(CANARY);
  });

  it('an edit with a blank secret omits it; the type and name are read-only', async () => {
    const { user, writes } = setup({ id: ID });
    const form = await screen.findByTestId('credential-editor-form');
    expect(within(form).getByLabelText(/^Type/)).toBeDisabled();
    expect(within(form).getByLabelText(/^Name/)).toHaveAttribute('readonly');
    expect(await within(form).findByLabelText(/^Token/)).toHaveValue('');
    expect(form).toHaveTextContent('Leave blank to keep the stored secret');
    expect(within(form).getByTestId('credential-editor-secret-state')).toHaveTextContent('Secret set');
    const description = within(form).getByLabelText(/^Description/);
    await user.type(description, 'Pushes the configuration.');
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.method).toBe('PATCH');
    expect(writes[0]?.body).toEqual({
      data: {
        type: 'credentials',
        id: ID,
        attributes: {
          displayName: 'Config repository',
          description: 'Pushes the configuration.',
          active: true,
          properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
        },
      },
    });
  });

  it('Clear sends secret null, and a cleared secret is announced', async () => {
    const { user, writes } = setup(
      { id: ID },
      {
        [`PATCH /api/credentials/${ID}`]: () =>
          jsonApi(200, { data: stored({ secretSet: false }), meta: { secretCleared: true } }),
      },
    );
    await user.click(await screen.findByTestId('credential-editor-clear-secret'));
    expect(screen.getByLabelText(/^Token/)).toBeDisabled();
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(
      (writes[0]?.body as { data: { attributes: { secret: unknown } } } | undefined)?.data.attributes.secret,
    ).toBeNull();
    expect(await screen.findByTestId('credential-editor-notice')).toHaveTextContent('the stored secret was cleared');
  });

  it.each([
    [400, 'VALIDATION_ERROR', '/data/attributes/secret/token', 'The secret does not match this credential type.'],
    [400, 'credentialTypeNotAllowed', '/data/attributes/credentialType', 'This credential type cannot be stored here.'],
    [409, 'IN_USE', undefined, 'A setting names this credential.'],
    [403, 'DESTRUCTIVE_NEEDS_SESSION', undefined, 'needs a signed-in session'],
  ])('a %i %s refusal shows its own message, never the server detail', async (status, code, pointer, message) => {
    const { user } = setup({}, { 'POST /api/credentials': () => apiError(status, code, `detail ${CANARY}`, pointer) });
    const form = await screen.findByTestId('credential-editor-form');
    await user.type(within(form).getByLabelText(/^Name/), 'config-repo');
    await user.type(await within(form).findByLabelText(/^Repository/), 'example/config');
    await user.type(within(form).getByLabelText(/^Token/), CANARY);
    await user.click(screen.getByTestId('credential-editor-save'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent(message);
    expect(screen.getByTestId('error-message')).not.toHaveTextContent(CANARY);
  });

  it('a fake secret is never rendered: not after a save, not in a test result', async () => {
    const { user } = setup(
      { id: ID },
      {
        'POST /api/credential-tests': () =>
          jsonApi(201, {
            data: {
              type: 'credential-tests',
              id: '019a4b2c-3d4e-7f50-8a61-0000000000d1',
              attributes: {
                status: 'FAILED',
                code: 'REJECTED',
                httpStatus: 401,
                durationMs: 9,
                testedAt: '2026-11-08T12:00:01Z',
              },
              relationships: { credential: { data: { type: 'credentials', id: ID } } },
              links: { self: '/acme-co/api/credential-tests/019a4b2c-3d4e-7f50-8a61-0000000000d1' },
              meta: { echo: CANARY },
            },
          }),
      },
    );
    await user.type(await screen.findByLabelText(/^Token/), CANARY);
    await user.click(screen.getByTestId('credential-editor-save'));
    expect(await screen.findByTestId('credential-editor-notice')).toBeInTheDocument();
    expect(document.body.innerHTML).not.toContain(CANARY);
    await user.click(screen.getByTestId('credential-editor-test'));
    await user.click(screen.getByTestId('credential-test-confirm'));
    expect(await screen.findByTestId('credential-test-result')).toHaveTextContent('REJECTED');
    expect(document.body.innerHTML).not.toContain(CANARY);
  });

  it('a platform editor writes platform-credentials and offers only platform types', async () => {
    const { user, writes } = setup(
      { resource: 'platform-credentials' },
      {
        'POST /api/admin/platform-credentials': () =>
          jsonApi(201, { data: { ...stored(), type: 'platform-credentials' } }),
      },
    );
    const form = await screen.findByTestId('credential-editor-form');
    const select = within(form).getByLabelText(/^Type/) as HTMLSelectElement;
    expect([...select.options].map((option) => option.value)).toEqual(['smtp-login']);
    await user.type(within(form).getByLabelText(/^Name/), 'relay');
    await user.click(screen.getByTestId('credential-editor-save'));
    await waitFor(() => expect(writes).toHaveLength(1));
    expect(writes[0]?.path).toBe('/api/admin/platform-credentials');
    expect((writes[0]?.body as { data: { type: string } } | undefined)?.data.type).toBe('platform-credentials');
    expect((writes[0]?.body as { data: { attributes: object } } | undefined)?.data.attributes).not.toHaveProperty(
      'secret',
    );
  });

  it('a missing credential is not found, without Retry', async () => {
    renderBlock(
      CredentialEditor,
      { resource: 'credentials', id: ID },
      {
        api: {
          'GET /api/credential-types': () => list([GITHUB], '/api/credential-types'),
          [`GET /api/credentials/${ID}`]: () => apiError(404, 'NOT_FOUND'),
        },
      },
    );
    const error = await screen.findByTestId('error-message');
    expect(error).toHaveTextContent('This credential no longer exists.');
    expect(within(error).queryByRole('button', { name: /Retry/ })).not.toBeInTheDocument();
  });
});
