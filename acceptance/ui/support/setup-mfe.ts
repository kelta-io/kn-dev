/**
 * P2.09a — helpers for the setup MFE cases (spec: kn-dev/specs/p2/09a-setup-mfe.md §6). Not a
 * test file.
 *
 * The slice moves the setup UI out of the shell into the `setup` bundle under `/ui/setup/`, which
 * a browser loads only for a route of the caller's table that needs it. These helpers watch what
 * a page requests and how much JavaScript it runs.
 */
import type { Locator, Page, Request } from '@playwright/test';

import { sliceBuilt } from './slices';
import { UI_BASE_URL } from './ui';

export const SETUP_MFE_SLICE = 'p2/09a';

/**
 * True when slice p2/09a is built (./slices.ts `sliceBuilt`: KN_PHASE 2 with KN_SLICES unset or
 * naming p2/09a, or KN_PHASE 3 or later). The Phase 1 cases it changes (spec p2/09a C3, C4) branch
 * on it; setup-mfe.spec.ts's own cases take `forSlice('p2/09a')`, its tag and its skip.
 */
export function setupMfeBuilt(): boolean {
  return sliceBuilt(SETUP_MFE_SLICE);
}

/**
 * The end-user walk's JavaScript budget, uncompressed bytes (spec p2/09a D9). kn-shell's
 * `scripts/check-bundles.mjs` (B5) holds the same number: a change raises both. Spec p2/01 raised
 * it from 720,000 to its measured 721,065 plus 4% (the user menu's API tokens entry and route).
 * Spec p2/29 raised it to its measured 756,464 plus 4% (the shell's view watch and the SDK's
 * RecordForm controls and block messages; the view runtime itself is a lazy chunk). Spec p2/35
 * raised it to its measured 787,741 plus 4% (sharing the view runtime with the setup bundle moves
 * code between chunks; the builder is setup code). Spec p2/23 raised it to its measured 819,343
 * plus 4% (the theme provider, the first-paint cache and the user menu's mode and density). Spec
 * p2/28 raised it to its measured 866,693 plus 4% (the list views, filter builder, column chooser
 * and mode renderers in the record-list chunk). Spec p3/12 raised it to its measured 919,753 plus
 * 4% (the record page's approval badge and timeline parts, the lists' row parameters and user
 * filters, the menu count badges and the app copy at boot; the approval dialog is a lazy chunk).
 */
// Hierarchy navigation and record view controls measured 962,776 bytes; the optional directory and PDF renderers load on demand.
// Kn-dev spec p2/43 raised it to its measured 1,008,006 plus 4%: the view contracts of `kn.chart`, `kn.stat` and
// `kn.date-range-input` in `compiled.json`, their `blocks.*` messages and `@kn/ui`'s chart palette; the blocks
// themselves are view-runtime code outside the walk.
// Kn-dev spec p2/45 raised it to its measured 1,054,834 plus 4%: its ten keys' view contracts in `compiled.json`,
// their `blocks.*` messages and the web device ports the shell offers the core; the blocks are lazy chunks.
// Kn-dev spec p8/18 raised it to its measured 1,097,844 plus 4%: `@kn/blocks`' relative-value binder in the record
// blocks' chunk and `kn.record-list` 1.11.0's and `kn.stage-path` 1.1.0's contracts in `compiled.json`.
// Kn-dev spec p8/14 PR 2 raised it to its measured 1,156,353 plus 4%: the value-format contracts in `compiled.json`,
// the format members, unit list and display drawing in `@kn/blocks`, and the field-display editor's messages.
// Kn-dev spec p8/31 raised it to its measured 1,349,686 plus 4% (p8/32 included): moving a record on the board and the calendar.
// Kn-dev spec p11/02 raised it to its measured 1,414,624 plus 4%: the report and pivot messages and contracts; the blocks are lazy chunks.
export const END_USER_JS_BUDGET = 1_471_208;

/** Where the setup bundle is served (spec p2/09a Serving). */
export const SETUP_PREFIX = '/ui/setup/';

/** The not-found page's description for a path the caller cannot open (spec p2/09a C3, Q1). */
export const NOT_FOUND_DESCRIPTION = 'The address is wrong, or you do not have access to this page.';

/** The setup paths of Phase 1's seed (spec p1/11 Seeded routes) that a member may not open. */
export const MEMBER_DENIED_PATHS = ['/setup', '/collections', '/resources', '/users'] as const;

function sameOrigin(url: URL): boolean {
  return UI_BASE_URL === '' || url.origin === new URL(UI_BASE_URL).origin;
}

/** Records the path of every request the page makes from now on. */
export class RequestLog {
  readonly paths: string[] = [];

  constructor(page: Page) {
    page.on('request', (request) => {
      const url = new URL(request.url());
      if (sameOrigin(url)) {
        this.paths.push(url.pathname);
      }
    });
  }

  /** The requests under `/ui/setup/`. */
  setup(): string[] {
    return this.paths.filter((path) => path.startsWith(SETUP_PREFIX));
  }

  count(path: string): number {
    return this.paths.filter((seen) => seen === path).length;
  }
}

/**
 * Sums the decoded bodies of every distinct JavaScript response of the page from now on (by URL,
 * so a file loaded twice counts once). Call `settle()` before each navigation, so every body is
 * read while its document is still alive.
 */
export class ScriptBytes {
  private readonly sizes = new Map<string, Promise<number>>();
  private readonly pending = new Set<Request>();
  private lastActivity = Date.now();

  constructor(page: Page) {
    page.on('request', (request) => {
      const url = new URL(request.url());
      if (sameOrigin(url) && (url.pathname.endsWith('.js') || url.pathname.startsWith(SETUP_PREFIX))) {
        this.pending.add(request);
        this.lastActivity = Date.now();
      }
    });
    const finished = (request: Request) => {
      if (this.pending.delete(request)) this.lastActivity = Date.now();
    };
    page.on('requestfinished', finished);
    page.on('requestfailed', finished);
    page.on('response', (response) => {
      const url = new URL(response.url());
      if (!sameOrigin(url) || !url.pathname.endsWith('.js') || response.status() !== 200 || this.sizes.has(url.href)) {
        return;
      }
      this.sizes.set(
        url.href,
        response.body().then(
          (body) => body.length,
          (error: unknown) => {
            throw new Error(`could not read ${url.pathname}: ${String(error)}`);
          },
        ),
      );
    });
  }

  async settle(): Promise<void> {
    // The page has rendered. Wait for the assets this check measures to be quiet while reading
    // their bodies in the same document. Live API and realtime traffic can keep a page busy.
    const start = Date.now();
    const deadline = start + 20_000;
    while (this.pending.size > 0 || Date.now() - Math.max(start, this.lastActivity) < 500) {
      if (Date.now() >= deadline) throw new Error('timed out waiting for shell scripts and setup requests');
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    await Promise.all(this.sizes.values());
  }

  async total(): Promise<number> {
    let sum = 0;
    for (const size of this.sizes.values()) {
      sum += await size;
    }
    return sum;
  }

  urls(): string[] {
    return [...this.sizes.keys()];
  }
}

/** Waits until one of `locators` is visible (content or an error: the walk counts bytes only). */
export async function waitForAny(...locators: Locator[]): Promise<void> {
  const [first, ...rest] = locators;
  if (first === undefined) {
    return;
  }
  const any = rest.reduce((all, next) => all.or(next), first);
  await any.first().waitFor({ state: 'visible', timeout: 20_000 });
}

/** The `bundle-unavailable` notice (spec p2/09a Router integration). */
export function bundleNotice(page: Page): Locator {
  return page.getByTestId('bundle-unavailable');
}
