import type { ApiClient } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { readSettings } from './settings.ts';

describe('readSettings', () => {
  it('reads the settings and this tenant own values, and keys the overrides by setting', async () => {
    const calls: { path: string; query: unknown }[] = [];
    const answers: Record<string, unknown> = {
      '/api/admin/settings': {
        data: [{ id: 'records.page-size', attributes: { key: 'records.page-size', value: 50 } }],
      },
      '/api/admin/setting-values': {
        data: [{ id: 'v1', attributes: { key: 'records.page-size', scope: 'tenant', value: 50 } }],
      },
    };
    const api = {
      get: (path: string, options: { query?: unknown }) => {
        calls.push({ path, query: options.query });
        return Promise.resolve({ data: answers[path] });
      },
    } as unknown as ApiClient;
    const read = await readSettings(api, new AbortController().signal);
    expect(calls).toEqual([
      { path: '/api/admin/settings', query: undefined },
      { path: '/api/admin/setting-values', query: { 'filter[scope]': 'tenant' } },
    ]);
    expect(read.settings.map((s) => s.attributes.key)).toEqual(['records.page-size']);
    expect(read.overrides.get('records.page-size')?.id).toBe('v1');
  });
});

describe('readSettings with keys', () => {
  it('asks only for the keys given', async () => {
    const calls: { path: string; query: unknown }[] = [];
    const api = {
      get: (path: string, options: { query?: unknown }) => {
        calls.push({ path, query: options.query });
        return Promise.resolve({ data: { data: [] } });
      },
    } as unknown as ApiClient;
    await readSettings(api, new AbortController().signal, ['a.b', 'a.c']);
    expect(calls[0]).toEqual({ path: '/api/admin/settings', query: { 'filter[key][in]': 'a.b,a.c' } });
  });
});
