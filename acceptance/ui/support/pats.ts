/**
 * P2.01 — helpers for the API-token pages (spec: kn-dev/specs/p2/01-pats.md → Shell). Not a test
 * file. Tokens are never printed or stored by a helper.
 */
import { type Page } from '@playwright/test';
import { api, expect, isRecord, type Reply } from './ui';

export const TOKEN_SHAPE = /^klt_[A-Za-z0-9]{40}$/;

export function patName(prefix: string): string {
  return `acc-p201-${prefix}-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

function inDays(days: number): string {
  return new Date(Date.now() + days * 86_400_000).toISOString();
}

function idOf(reply: Reply): string {
  const data = reply.body.data;
  expect(isRecord(data) && typeof data.id === 'string', `${reply.status}: ${reply.text.slice(0, 300)}`).toBe(true);
  return String((data as Record<string, unknown>).id);
}

/** `POST <path>` with a personal-access-tokens document; returns the new token's id. */
export async function mintThroughApi(
  request: Parameters<typeof api>[0],
  path: string,
  name: string,
  days = 1,
): Promise<string> {
  const reply = await api(request, 'POST', path, {
    data: { type: 'personal-access-tokens', attributes: { name, expiresAt: inDays(days) } },
  });
  expect(reply.status, reply.status === 201 ? '' : reply.text.slice(0, 300)).toBe(201);
  return idOf(reply);
}

/** Every value in the page's web storage: the token must be in none (spec Shell). */
export async function storedValues(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    [localStorage, sessionStorage].flatMap((store) =>
      Array.from({ length: store.length }, (_, i) => store.getItem(store.key(i) ?? '') ?? ''),
    ),
  );
}
