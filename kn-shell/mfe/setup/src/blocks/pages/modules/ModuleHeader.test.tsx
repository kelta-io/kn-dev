import { act, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { type ApiRequest, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import {
  errorDocument,
  INSTALL_ID,
  installResource,
  MODULE_ADMIN,
  MODULE_READER,
  MODULE_ROWS,
  NEXT_VERSION_ID,
  ROUTES,
  VERSION_ID,
  versionResource,
} from './fixtures.ts';
import { ModuleHeader, SETTLE_POLL_LIMIT_MS, SETTLE_POLL_MS } from './ModuleHeader.tsx';

const INSTALL = `/api/tenant-modules/${INSTALL_ID}`;

function setup(api: Record<string, (request: ApiRequest) => Response>, system = MODULE_ADMIN) {
  return renderBlock(
    ModuleHeader,
    { install: INSTALL_ID, routes: { upgrade: ROUTES.upgrade, uninstall: ROUTES.uninstall, list: ROUTES.list } },
    { rows: MODULE_ROWS, system, api },
  );
}

afterEach(() => vi.useRealTimers());

describe('kn.module-header (kn-dev spec p4/09 C11)', () => {
  it("disable and enable confirm with the module's name", async () => {
    let enabled = true;
    const view = setup({
      [`GET ${INSTALL}`]: () =>
        jsonApi(200, { data: installResource({ enabled, status: enabled ? 'active' : 'disabled' }) }),
      [`PATCH ${INSTALL}`]: (request) => {
        enabled = (request.body as { data: { attributes: { enabled: boolean } } }).data.attributes.enabled;
        return jsonApi(200, { data: installResource({ enabled, status: enabled ? 'active' : 'disabled' }) });
      },
    });
    expect(await screen.findByTestId('module-status')).toHaveTextContent('active');
    expect(screen.getByTestId('module-header')).toHaveTextContent('acc-billing');
    expect(screen.queryByTestId('module-enable')).toBeNull();
    await view.user.click(screen.getByTestId('module-disable'));
    expect(await screen.findByTestId('module-toggle-target')).toHaveTextContent('Billing (acc-billing)');
    expect(screen.getByTestId('module-toggle-dialog')).toHaveTextContent('stops every call');
    await view.user.click(screen.getByTestId('module-toggle-confirm'));
    await waitFor(() => expect(screen.getByTestId('module-status')).toHaveTextContent('disabled'));
    await view.user.click(await screen.findByTestId('module-enable'));
    expect(await screen.findByTestId('module-toggle-target')).toHaveTextContent('Billing (acc-billing)');
    await view.user.click(screen.getByTestId('module-toggle-confirm'));
    await waitFor(() => expect(screen.getByTestId('module-status')).toHaveTextContent('active'));
    const writes = view.requests.filter((request) => request.method === 'PATCH');
    expect(writes.map((request) => request.body)).toEqual([
      { data: { type: 'tenant-modules', id: INSTALL_ID, attributes: { enabled: false } } },
      { data: { type: 'tenant-modules', id: INSTALL_ID, attributes: { enabled: true } } },
    ]);
  });

  it('MODULE_ENABLE_BLOCKED lists blockers', async () => {
    const view = setup({
      [`GET ${INSTALL}`]: () => jsonApi(200, { data: installResource({ enabled: false, status: 'disabled' }) }),
      [`PATCH ${INSTALL}`]: () =>
        jsonApi(
          409,
          errorDocument(409, 'MODULE_ENABLE_BLOCKED', 'The install cannot be enabled', {
            meta: { blockers: [{ code: 'PORT_UNAVAILABLE', detail: 'notify.send has no provider' }] },
          }),
        ),
    });
    await view.user.click(await screen.findByTestId('module-enable'));
    await view.user.click(await screen.findByTestId('module-toggle-confirm'));
    const error = await screen.findByTestId('module-toggle-error');
    expect(error).toHaveTextContent('The install cannot be enabled');
    expect(error).toHaveTextContent('PORT_UNAVAILABLE notify.send has no provider');
    expect(screen.getByTestId('module-status')).toHaveTextContent('disabled');
  });

  it('upgrade lists only higher versions', async () => {
    const view = setup({
      [`GET ${INSTALL}`]: () => jsonApi(200, { data: installResource({ version: '1.2.0' }) }),
      'GET /api/module-versions': () =>
        list(
          [
            versionResource({ version: '1.0.0' }, '0193f6d4-0000-7000-8000-00000000000a'),
            versionResource({ version: '1.2.0' }, VERSION_ID),
            versionResource({ version: '1.10.0' }, NEXT_VERSION_ID),
            versionResource({ moduleId: 'acc-other', version: '9.0.0' }, '0193f6d4-0000-7000-8000-00000000000b'),
          ],
          '/api/module-versions',
        ),
    });
    await view.user.click(await screen.findByTestId('module-upgrade'));
    const choice = await screen.findByTestId(`module-upgrade-${NEXT_VERSION_ID}`);
    expect(choice).toHaveTextContent('1.10.0');
    expect(screen.queryByTestId(`module-upgrade-${VERSION_ID}`)).toBeNull();
    expect(screen.queryByTestId('module-upgrade-0193f6d4-0000-7000-8000-00000000000a')).toBeNull();
    expect(screen.queryByTestId('module-upgrade-0193f6d4-0000-7000-8000-00000000000b')).toBeNull();
    const asked = view.requests.find((request) => request.path === '/api/module-versions');
    expect(asked?.query.get('filter[moduleId]')).toBe('acc-billing');
    await view.user.click(choice);
    await waitFor(() =>
      expect(view.router.state.location.pathname).toBe(`/setup/modules/${INSTALL_ID}/upgrade/${NEXT_VERSION_ID}`),
    );
  });

  it('pending re-reads until settled, bounded', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let reads = 0;
    let settleAfter = 3;
    const view = setup({
      [`GET ${INSTALL}`]: () => {
        reads += 1;
        const settled = reads > settleAfter;
        return jsonApi(200, {
          data: installResource({
            status: settled ? 'active' : 'pending',
            noticeSequence: 2,
            deliveredSequence: settled ? 2 : 1,
          }),
        });
      },
    });
    await waitFor(() => expect(screen.getByTestId('module-status')).toHaveTextContent('pending'));
    for (let i = 0; i < 4; i += 1) {
      await act(() => vi.advanceTimersByTimeAsync(SETTLE_POLL_MS));
    }
    await waitFor(() => expect(screen.getByTestId('module-status')).toHaveTextContent('active'));
    const settledAt = reads;
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_POLL_MS * 5));
    expect(reads, 'a settled install is not read again').toBe(settledAt);
    view.unmount();

    // An install that never settles is read for at most the limit.
    reads = 0;
    settleAfter = Number.POSITIVE_INFINITY;
    setup({
      [`GET ${INSTALL}`]: () => {
        reads += 1;
        return jsonApi(200, { data: installResource({ status: 'pending', noticeSequence: 2, deliveredSequence: 1 }) });
      },
    });
    await waitFor(() => expect(screen.getByTestId('module-status')).toHaveTextContent('pending'));
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_POLL_LIMIT_MS + SETTLE_POLL_MS * 2));
    const bounded = reads;
    expect(bounded).toBeLessThanOrEqual(SETTLE_POLL_LIMIT_MS / SETTLE_POLL_MS + 2);
    expect(bounded).toBeGreaterThan(5);
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_POLL_MS * 10));
    expect(reads, 'no read past the limit').toBe(bounded);
  });

  it('shows why an install failed, the health answer, and hides the controls from a reader', async () => {
    const failed = installResource({
      status: 'failed',
      lastError: {
        code: 'MODULE_NOTICE_REFUSED',
        detail: 'refused',
        at: '2026-11-13T00:00:00Z',
        meta: { status: 422 },
      },
      health: {
        state: 'degraded',
        consecutiveFailures: 3,
        lastFailure: { code: 'TIMEOUT', at: '2026-11-13T00:00:00Z' },
        since: null,
        retryAt: null,
      },
    });
    const view = setup({
      [`GET ${INSTALL}`]: () => jsonApi(200, { data: failed }),
      'POST /api/tenant-module-health-checks': () =>
        jsonApi(201, {
          data: {
            type: 'tenant-module-health-checks',
            id: '0193f6d4-0000-7000-8000-0000000000c1',
            attributes: { healthy: true, status: 200, code: null, durationMs: 12, health: {} },
          },
        }),
    });
    const error = await screen.findByTestId('module-last-error');
    expect(error).toHaveTextContent('The module refused the change (422)');
    expect(error).toHaveTextContent('TIMEOUT');
    expect(screen.getByTestId('module-health')).toHaveTextContent('degraded');
    expect(screen.getByTestId('module-enable')).toHaveTextContent('Retry');
    await view.user.click(screen.getByTestId('module-check-health'));
    expect(await screen.findByTestId('module-health-result')).toHaveTextContent('200');
    expect(screen.getByTestId('module-uninstall')).toBeVisible();
    view.unmount();
    setup({ [`GET ${INSTALL}`]: () => jsonApi(200, { data: installResource() }) }, MODULE_READER);
    await screen.findByTestId('module-status');
    expect(screen.queryByTestId('module-disable')).toBeNull();
    expect(screen.queryByTestId('module-check-health')).toBeNull();
  });
});
