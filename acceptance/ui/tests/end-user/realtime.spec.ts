/**
 * P2.02 — the shell's realtime provider (spec: kn-dev/specs/p2/02-realtime.md §6, "Shell"). Ports
 * the two cases of kn-acceptance `ui/tests/end-user/realtime-updates.spec.ts` with the same titles,
 * plus the provider's reconnect rules: one socket per tab, a resync after a gap, a fresh token
 * after 4001.
 *
 * Kelta Next only (UI routes and markup are not external contract). Status (2026-11-02): written
 * with the spec; not yet run. Every case skips until slice p2/02 is built (`forSlice('p2/02')`,
 * ../../support/slices.ts, which also tags it `@p2-02`). Environment: see ../../support/ui.ts.
 */
import type { Page, WebSocket, WebSocketRoute } from '@playwright/test';

import { expect, requireSlices, test } from '../../support/ui';
import { openAppNav, RecordDetailPage, RecordListPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

const realtimeSockets = new WeakMap<Page, WebSocket[]>();

/** The page's realtime sockets from the first call on, so a later wait can join one already open. */
function socketsOf(page: Page): WebSocket[] {
  let sockets = realtimeSockets.get(page);
  if (sockets === undefined) {
    const known: WebSocket[] = [];
    sockets = known;
    realtimeSockets.set(page, known);
    page.on('websocket', (ws) => {
      if (ws.url().includes('/ws/realtime')) {
        known.push(ws);
      }
    });
  }
  return sockets;
}

/**
 * Resolves once the server acknowledges a subscription to `collection` on any socket of the page,
 * including one opened before this call (a tab keeps one socket across pages).
 */
function waitForSubscribed(page: Page, collection: string): Promise<void> {
  const open = [...socketsOf(page)];
  return new Promise((resolve) => {
    const watch = (ws: WebSocket): void => {
      ws.on('framereceived', (frame) => {
        try {
          const message = JSON.parse(String(frame.payload)) as Record<string, unknown>;
          if (message.type === 'subscribed' && message.collection === collection) {
            resolve();
          }
        } catch {
          // not JSON: ignore
        }
      });
    };
    open.forEach(watch);
    page.on('websocket', (ws) => {
      if (ws.url().includes('/ws/realtime')) {
        watch(ws);
      }
    });
  });
}

/**
 * Routes the page's realtime sockets through the test: each one is connected to the server and
 * its frames pass both ways, until `refuse` is set (new sockets are then closed with 1013).
 */
class SocketTap {
  readonly urls: string[] = [];
  readonly live: WebSocketRoute[] = [];
  refuse = false;

  static async on(page: Page): Promise<SocketTap> {
    const tap = new SocketTap();
    await page.routeWebSocket(/\/ws\/realtime/, (ws) => {
      tap.urls.push(ws.url());
      if (tap.refuse) {
        void ws.close({ code: 1013, reason: 'test: try again later' });
        return;
      }
      ws.connectToServer();
      tap.live.push(ws);
    });
    return tap;
  }

  /** Closes every live socket from the server's side with `code`. */
  async drop(code: number): Promise<void> {
    for (const ws of this.live.splice(0)) {
      await ws.close({ code, reason: 'test' });
    }
  }
}

/** Counts the page's refresh-token grants (spec S4: a 4001 close refreshes the access token first). */
function countRefreshes(page: Page): { readonly count: number } {
  const seen = { count: 0 };
  page.on('request', (request) => {
    if (request.method() === 'POST' && /grant_type=refresh_token/.test(request.postData() ?? '')) {
      seen.count += 1;
    }
  });
  return seen;
}

test.describe('Realtime updates', forSlice('p2/02'), () => {
  requireSlices();

  test('an open record page shows a change made elsewhere', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true, canEdit: true});
    const id = await data.createRecord(collection, { title: `Before ${Date.now()}` });

    const subscribed = waitForSubscribed(page, collection.name);
    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);
    await subscribed;

    const after = `After ${Date.now()}`;
    await data.patchRecord(collection, id, { title: after });
    await expect(detail.fieldValues).toContainText(after, { timeout: 15_000 });
  });

  test('an open list shows a record created elsewhere', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});

    const subscribed = waitForSubscribed(page, collection.name);
    await RecordListPage.app(page, collection.name).goto();
    await subscribed;

    const title = `Created elsewhere ${Date.now()}`;
    await data.createRecord(collection, { title });
    await expect(page.getByText(title)).toBeVisible({ timeout: 15_000 });
  });

  test('one socket serves the tab across pages', async ({ page, data }) => {
    // spec S1: one socket per tab; pages add and drop subscriptions on it
    const first = await data.titledCollection({canRead: true});
    const second = await data.titledCollection({canRead: true});
    const tap = await SocketTap.on(page);

    const firstSubscribed = waitForSubscribed(page, first.name);
    await RecordListPage.app(page, first.name).goto();
    await firstSubscribed;
    // In-app navigation (a full page load would start a new tab session and a new socket)
    const secondSubscribed = waitForSubscribed(page, second.name);
    await (await openAppNav(page)).getByRole('link', { name: second.displayName }).click();
    await secondSubscribed;

    expect(tap.urls).toHaveLength(1);
  });

  test('after a gap the list shows a record created while the socket was down', async ({ page, data }) => {
    // spec S3, C13: on reconnect the provider resubscribes and refetches what it subscribes to
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const tap = await SocketTap.on(page);

    const subscribed = waitForSubscribed(page, collection.name);
    await RecordListPage.app(page, collection.name).goto();
    await subscribed;

    tap.refuse = true;
    await tap.drop(1012);
    const title = `Created during the gap ${Date.now()}`;
    await data.createRecord(collection, { title });
    await page.waitForTimeout(1_000);
    await expect(page.getByText(title)).toHaveCount(0);

    tap.refuse = false;
    await expect(page.getByText(title)).toBeVisible({ timeout: 45_000 });
    expect(tap.urls.length).toBeGreaterThan(1);
  });

  test('after a 4001 close the provider reconnects with a fresh token', async ({ page, data }) => {
    // spec S4: 4001 means re-authenticate; the provider refreshes the access token first
    const collection = await data.titledCollection({canRead: true});
    const tap = await SocketTap.on(page);

    const subscribed = waitForSubscribed(page, collection.name);
    await RecordListPage.app(page, collection.name).goto();
    await subscribed;
    const refreshes = countRefreshes(page);

    const resubscribed = waitForSubscribed(page, collection.name);
    await tap.drop(4001);
    await resubscribed;
    expect(refreshes.count, 'a refresh grant before the reconnect').toBeGreaterThan(0);
    expect(tap.urls.length).toBeGreaterThan(1);
  });
});
