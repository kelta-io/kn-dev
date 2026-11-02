import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, apiError, jsonApi, list, renderWithShell } from '../testing/shell.tsx';
import { ApiTokens, expiryChoices, toApiToken } from './ApiTokens.tsx';

const TOKEN = 'klt_Ab3xQ9z8Y7w6V5u4T3s2R1q0P9o8N7m6L5k4J3i2';
const DAY_MS = 86_400_000;

const resource = (id: string, attributes: Record<string, unknown>) => ({
  type: 'personal-access-tokens',
  id,
  attributes: {
    name: 'ci',
    tokenPrefix: 'klt_Ab3x',
    expiresAt: new Date(Date.now() + 30 * DAY_MS).toISOString(),
    lastUsedAt: null,
    createdAt: '2026-11-01T10:00:00Z',
    ...attributes,
  },
  relationships: { createdBy: { data: { type: 'users', id: 'u1' } } },
});

function storedEverywhere(storage: Storage): string {
  const values: string[] = [];
  for (const store of [storage, window.localStorage, window.sessionStorage]) {
    for (let i = 0; i < store.length; i += 1) {
      const key = store.key(i);
      values.push(`${key}=${key === null ? '' : store.getItem(key)}`);
    }
  }
  return values.join('\n');
}

describe('shell.api-tokens', () => {
  it('lists the tokens with Never, Expired and the prefix, never a token', async () => {
    const rows = [
      resource('t1', { name: 'nightly' }),
      resource('t2', { name: 'old', expiresAt: '2020-01-01T00:00:00Z', lastUsedAt: '2019-12-01T00:00:00Z' }),
    ];
    renderWithShell(<ApiTokens />, { api: { 'GET /api/me/tokens': () => list(rows) } });
    const first = await screen.findByTestId('api-token-row-t1');
    expect(first).toHaveTextContent('nightly');
    expect(first).toHaveTextContent('klt_Ab3x…');
    expect(first).toHaveTextContent('Never');
    expect(first).not.toHaveTextContent('Expired');
    expect(screen.getByTestId('api-token-row-t2')).toHaveTextContent('Expired');
  });

  it('an empty list says so', async () => {
    renderWithShell(<ApiTokens />, { api: { 'GET /api/me/tokens': () => list([]) } });
    expect(await screen.findByTestId('api-tokens-empty')).toHaveTextContent('No API tokens yet.');
  });

  it('creates a token, shows it once and never stores it', async () => {
    const created: ApiRequest[] = [];
    let rows: unknown[] = [];
    const { user, storage, queryClient } = renderWithShell(<ApiTokens />, {
      api: {
        'GET /api/me/tokens': () => list(rows),
        'POST /api/me/tokens': (request) => {
          created.push(request);
          rows = [resource('t9', { name: 'deploy' })];
          return jsonApi(201, { data: resource('t9', { name: 'deploy', token: TOKEN }) });
        },
      },
    });
    await screen.findByTestId('api-tokens-empty');
    await user.click(screen.getByTestId('create-api-token-button'));
    const dialog = await screen.findByTestId('create-api-token-dialog');
    await user.type(within(dialog).getByTestId('api-token-name'), 'deploy');
    await user.selectOptions(within(dialog).getByTestId('api-token-expiry'), '30');
    await user.click(within(dialog).getByTestId('create-api-token-submit'));

    const shown = await screen.findByTestId('api-token-created-dialog');
    expect(shown).toHaveTextContent('Copy this token now. It will not be shown again.');
    expect(screen.getByTestId('api-token-value')).toHaveValue(TOKEN);
    const body = created[0]?.body as { data: { type: string; attributes: { name: string; expiresAt: string } } };
    expect(body.data.type).toBe('personal-access-tokens');
    expect(body.data.attributes.name).toBe('deploy');
    const days = (Date.parse(body.data.attributes.expiresAt) - Date.now()) / DAY_MS;
    expect(days).toBeGreaterThan(29.9);
    expect(days).toBeLessThan(30.1);
    expect(await screen.findByTestId('api-token-row-t9')).toBeInTheDocument();

    await user.click(screen.getByTestId('copy-api-token-button'));
    expect(await navigator.clipboard.readText()).toBe(TOKEN);
    await user.click(screen.getByTestId('api-token-created-done'));
    await waitFor(() => expect(screen.queryByTestId('api-token-value')).toBeNull());
    // Nowhere else: no web storage, no query or mutation cache entry.
    expect(storedEverywhere(storage)).not.toContain(TOKEN);
    expect(
      JSON.stringify(
        queryClient
          .getQueryCache()
          .getAll()
          .map((q) => q.state.data),
      ),
    ).not.toContain(TOKEN);
    expect(queryClient.getMutationCache().getAll()).toHaveLength(0);
  });

  it('field errors show under their fields; TOO_MANY_TOKENS in the summary', async () => {
    let answer = (): Response => apiError(400, 'maxLength', 'Too long', '/data/attributes/name');
    const { user } = renderWithShell(<ApiTokens />, {
      api: { 'GET /api/me/tokens': () => list([]), 'POST /api/me/tokens': () => answer() },
    });
    await screen.findByTestId('api-tokens-empty');
    await user.click(screen.getByTestId('create-api-token-button'));
    await user.type(await screen.findByTestId('api-token-name'), 'x');
    await user.click(screen.getByTestId('create-api-token-submit'));
    await waitFor(() => expect(screen.getByTestId('api-token-name')).toHaveAccessibleDescription('Too long'));
    answer = () => apiError(409, 'TOO_MANY_TOKENS', 'At most 10 live personal access tokens per user');
    await user.click(screen.getByTestId('create-api-token-submit'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent('At most 10 live');
  });

  it('a blank name is refused before any call', async () => {
    const { user, requests } = renderWithShell(<ApiTokens />, { api: { 'GET /api/me/tokens': () => list([]) } });
    await screen.findByTestId('api-tokens-empty');
    await user.click(screen.getByTestId('create-api-token-button'));
    await user.click(await screen.findByTestId('create-api-token-submit'));
    expect(screen.getByTestId('api-token-name')).toHaveAccessibleDescription('Enter a name.');
    expect(requests.filter((r) => r.method === 'POST')).toHaveLength(0);
  });

  it('revokes a token after confirmation', async () => {
    let rows = [resource('t1', { name: 'nightly' })];
    const { user, requests } = renderWithShell(<ApiTokens />, {
      api: {
        'GET /api/me/tokens': () => list(rows),
        'DELETE /api/me/tokens/t1': () => {
          rows = [];
          return jsonApi(204);
        },
      },
    });
    await user.click(await screen.findByTestId('revoke-api-token-t1'));
    await user.click(await screen.findByTestId('revoke-api-token-confirm'));
    expect(await screen.findByTestId('api-tokens-empty')).toBeInTheDocument();
    expect(requests.some((r) => r.method === 'DELETE' && r.path === '/api/me/tokens/t1')).toBe(true);
  });

  it('self-service off: no Create, the notice instead; revoking still works', async () => {
    renderWithShell(<ApiTokens />, {
      settings: { 'pat.self-service-enabled': false },
      api: { 'GET /api/me/tokens': () => list([resource('t1', {})]) },
    });
    expect(await screen.findByTestId('api-tokens-turned-off')).toHaveTextContent(
      'Your administrator has turned off API tokens.',
    );
    expect(screen.queryByTestId('create-api-token-button')).toBeNull();
    expect(await screen.findByTestId('revoke-api-token-t1')).toBeVisible();
  });

  it('the expiry choices follow pat.max-lifetime-days', () => {
    expect(expiryChoices(undefined)).toEqual({ choices: [30, 60, 90, 180, 365], initial: 90 });
    expect(expiryChoices(60)).toEqual({ choices: [30, 60], initial: 60 });
    expect(expiryChoices(10)).toEqual({ choices: [10], initial: 10 });
  });

  it('reads a resource without its token', () => {
    const token = toApiToken(resource('t1', { token: TOKEN }) as never);
    expect(JSON.stringify(token)).not.toContain(TOKEN);
  });
});
