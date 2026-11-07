import { describe, expect, it, vi } from 'vitest';
import type { ApiErrorLike, BootApi, BootApiResponse } from '../boot/ports.ts';
import { checkSlug, normalizeSlug } from './slugCheck.ts';

function api(answer: () => unknown) {
  const calls: string[] = [];
  const get = async <T>(path: string): Promise<BootApiResponse<T>> => {
    calls.push(path);
    return { status: 200, data: answer() as T, etag: null, requestId: null };
  };
  const client: BootApi = { get, getLink: get, post: get };
  return { apiFor: vi.fn((_slug: string) => client), calls };
}

const failing = (error: ApiErrorLike) => () => {
  throw error;
};

describe('the slug check', () => {
  it('a bad pattern is refused without a call', async () => {
    const { apiFor } = api(() => ({ data: [] }));
    for (const input of ['', 'a', 'Has Space', '-lead', 'trail-', 'under_score', `a${'b'.repeat(63)}`]) {
      await expect(checkSlug(input, apiFor)).resolves.toEqual({ kind: 'invalid' });
    }
    expect(apiFor).not.toHaveBeenCalled();
  });

  it('normalizes like the server', async () => {
    expect(normalizeSlug('  Acme-Co ')).toBe('acme-co');
    const { apiFor } = api(() => ({
      data: [{ type: 'tenants', id: 't1', attributes: { name: 'Acme', slug: 'acme-co' } }],
    }));
    await expect(checkSlug(' Acme-Co', apiFor)).resolves.toEqual({ kind: 'found', slug: 'acme-co', name: 'Acme' });
    expect(apiFor).toHaveBeenCalledWith('acme-co');
  });

  it('404 shows not found and stays', async () => {
    const { apiFor } = api(failing({ kind: 'http', status: 404, code: 'TENANT_NOT_FOUND', requestId: 'r' }));
    await expect(checkSlug('acme-co', apiFor)).resolves.toEqual({ kind: 'not-found', slug: 'acme-co' });
  });

  it('a busy or offline server says try again', async () => {
    const busy = api(failing({ kind: 'http', status: 503, code: null, requestId: null }));
    await expect(checkSlug('acme-co', busy.apiFor)).resolves.toEqual({ kind: 'unavailable', slug: 'acme-co' });
    const offline = api(failing({ kind: 'network', status: null, code: null, requestId: null }));
    await expect(checkSlug('acme-co', offline.apiFor)).resolves.toEqual({ kind: 'unavailable', slug: 'acme-co' });
  });
});
