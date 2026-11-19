/**
 * P5.22 — the created-token dialog's "use with an MCP client" snippet (spec
 * kn-dev/specs/p5/22-cli-agent-ergonomics.md C16, C17), in a browser. Kelta Next only; skips until
 * slice p5/22 is built.
 *
 * Tenant A's admin (UI_*) holds KN_MCP__USE through System Administrator once kn-mcp is installed
 * (spec p5/14 C7), so the dialog shows the section. Each case mints its token on the account's
 * tokens page (`/account/tokens`, spec p2/01 C14), registers it as a run secret, and revokes it
 * through the API at the end. Traces and screenshots are off, so no token is recorded.
 */
import { expect, type APIRequestContext, type Page } from '@playwright/test';

import { admin, call, resourcesOf } from '../support/api';
import { signIn, test, uiPath } from '../support/browser';
import { endpoint, ensureInstalled } from '../support/mcp';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

/** Mints a token named `name` through the page; returns the dialog's token (registered). */
async function mintInPage(page: Page, name: string): Promise<string> {
  await page.goto(uiPath('/account/tokens'));
  await page.getByTestId('create-api-token-button').click();
  await page.getByTestId('api-token-name').fill(name);
  await page.getByTestId('create-api-token-submit').click();
  const dialog = page.getByTestId('api-token-created-dialog');
  await expect(dialog).toBeVisible({ timeout: 30_000 });
  const token = registerSecret(await page.getByTestId('api-token-value').inputValue());
  expect(token.length).toBeGreaterThan(20);
  return token;
}

async function revokeByName(request: APIRequestContext, name: string): Promise<void> {
  const listed = await call(request, admin, 'GET', '/api/me/tokens');
  for (const token of resourcesOf(listed)) {
    if (token.attributes.name === name) await call(request, admin, 'DELETE', `/api/me/tokens/${token.id}`);
  }
}

/** The snippet's text for the selected client. */
async function snippetOf(page: Page): Promise<string> {
  const block = page.getByTestId('api-token-snippet');
  await expect(block).toBeVisible();
  return (await block.textContent()) ?? '';
}

test.describe('P5.22 created-token dialog: use with an MCP client', forSlice('p5/22'), () => {
  test.beforeAll(async ({ request }) => {
    await ensureInstalled(request, admin);
  });

  test('the created-token dialog shows a use-with snippet with the endpoint and the token', async ({ page, request }) => {
    const name = `acc-snippet-${Date.now()}`;
    try {
      await signIn(page);
      const token = await mintInPage(page, name);
      const section = page.getByTestId('api-token-use-with');
      await expect(section).toBeVisible();
      const url = endpoint(admin);
      const select = page.getByTestId('api-token-use-with-client');
      const clients = await select.locator('option').evaluateAll((options) => options.map((option) => (option as HTMLOptionElement).value));
      // Claude Desktop has no HTTP form in its configuration file (C11), so it is not offered.
      expect(clients).toEqual(expect.arrayContaining(['claude-code', 'cursor', 'vscode']));
      expect(clients).not.toContain('claude-desktop');
      for (const client of clients) {
        await select.selectOption(client);
        const text = await snippetOf(page);
        expect(text, client).toContain(url);
        expect(text, client).toContain(token);
      }
      await select.selectOption('cursor');
      const cursor = JSON.parse(await snippetOf(page)) as { mcpServers: Record<string, { url: string; headers: Record<string, string> }> };
      const slug = new URL(url).pathname.split('/').filter((part) => part !== '')[0];
      const entry = cursor.mcpServers[`kn-${slug}`];
      expect(entry.url).toBe(url);
      expect(entry.headers.Authorization).toBe(`Bearer ${token}`);
      await expect(section).toContainText('kelta mcp install');
    } finally {
      await revokeByName(request, name);
    }
  });

  test('the snippet\'s URL and header reach kn-mcp, and closing the dialog leaves the token in no storage', async ({ page, request }) => {
    const name = `acc-snippet-${Date.now()}`;
    try {
      await signIn(page);
      const token = await mintInPage(page, name);
      await page.getByTestId('api-token-use-with-client').selectOption('vscode');
      const vscode = JSON.parse(await snippetOf(page)) as { servers: Record<string, { type: string; url: string; headers: Record<string, string> }> };
      const entry = Object.values(vscode.servers)[0] as { type: string; url: string; headers: Record<string, string> };
      expect(entry.type).toBe('http');
      const answer = await request.post(entry.url, {
        headers: { ...entry.headers, Accept: 'application/json, text/event-stream', 'Content-Type': 'application/json' },
        data: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'acceptance', version: '1' } } }),
      });
      expect(answer.status()).toBe(200);
      expect(await answer.text()).toContain('"protocolVersion"');

      await page.getByTestId('api-token-created-done').click();
      await expect(page.getByTestId('api-token-created-dialog')).toBeHidden();
      await expect(page.getByTestId('api-token-snippet')).toHaveCount(0);
      const stored = await page.evaluate(() => {
        const values: string[] = [];
        for (const storage of [window.localStorage, window.sessionStorage]) {
          for (let i = 0; i < storage.length; i++) values.push(storage.getItem(storage.key(i) ?? '') ?? '');
        }
        return values.join('\n');
      });
      expect(stored).not.toContain(token);
      expect(await page.content()).not.toContain(token);
    } finally {
      await revokeByName(request, name);
    }
  });
});
