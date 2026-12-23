/**
 * `kn.split-view` through the shared core (kn-dev spec p2/45 R37–R40): a record list that writes
 * the selection (`selectState`, R38) beside a record detail bound to it. The core keeps the detail
 * unmounted (and unread) with nothing chosen, keeps the divider's percent and writes it to the
 * user's `ui.layout.split`; the renderer picks one pane at compact and turns the browser's Back
 * into `back`.
 */

import type { Host } from '@kn/ui-core';
import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { type BlocksNavigation, BlocksProvider } from '../context.tsx';
import { NO_FILES } from '../files.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { ALL_ALLOWED, FIELD_TYPES, PEOPLE, PEOPLE_RECORDS, TASK_RECORDS, TASKS } from '../testing/fixtures.ts';
import { FALLBACKS, ROUTES } from '../testing/harness.tsx';
import { MESSAGES } from '../testing/render.tsx';
import { observedWidth } from '../testing/resize.ts';

const NAVIGATION: BlocksNavigation = {
  href: (name) => `/${name}`,
  navigate: () => {},
  openExternal: () => {},
};

const ALLOWED = { canCreate: true, canRead: true, canEdit: true, canDelete: true };
const MANIFEST = {
  messages: Object.fromEntries(Object.entries(MESSAGES).filter(([, value]) => typeof value === 'string')),
  principal: { id: 'u1', permissions: { objectPermissions: { tasks: ALLOWED, people: ALLOWED } } },
};

const DEFINITION = {
  nodes: [
    component(
      'split',
      'kn.split-view',
      { selectionState: 'chosen', primaryLabel: 'Tasks', detailLabel: 'Task', emptyTitle: 'Choose a task' },
      {
        slots: {
          primary: [
            component('list', 'kn.record-list', { collection: 'tasks', routes: ROUTES, selectState: 'chosen' }),
          ],
          detail: [component('detail', 'kn.record-detail', { collection: 'tasks', id: { $state: 'chosen' } })],
        },
      },
    ),
  ],
  state: { chosen: { schema: { type: ['string', 'null'], maxLength: 100 }, default: null } },
};

async function open(definition: Record<string, unknown> = DEFINITION, host?: Partial<Host>) {
  return renderCoreView({
    definition,
    ...(host === undefined ? {} : { host }),
    server: {
      collections: [
        { schema: TASKS, records: TASK_RECORDS },
        { schema: PEOPLE, records: PEOPLE_RECORDS },
      ],
      fieldTypes: FIELD_TYPES,
    },
    manifest: MANIFEST,
    wrap: (children: ReactNode) => (
      <BlocksProvider navigation={NAVIGATION} permissions={ALL_ALLOWED} fallbacks={FALLBACKS} files={NO_FILES}>
        {children}
      </BlocksProvider>
    ),
  });
}

/** jsdom has no layout: the split view's own width, as its `ResizeObserver` reports it. */
function width(value: number): void {
  vi.restoreAllMocks();
  observedWidth(value);
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    width: value,
    height: 800,
    top: 0,
    left: 0,
    right: value,
    bottom: 800,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  } as DOMRect);
}

const RECORD = /^\/api\/tasks\/[^/]+$/;

afterEach(() => {
  vi.restoreAllMocks();
});

describe('kn.split-view', () => {
  it('the divider stores the ratio per user and the host back clears the selection', async () => {
    const user = userEvent.setup();
    width(1000);
    const wide = await open();
    const empty = await screen.findByTestId('kn-split-view-empty');
    expect(within(screen.getByTestId('kn-split-view-detail')).getByText('Choose a task')).toBe(
      within(empty).getByText('Choose a task'),
    );
    await screen.findByTestId('data-table');
    // R38: nothing chosen, nothing read.
    expect(wide.server.requests.filter((request) => RECORD.test(request.path))).toHaveLength(0);
    const divider = screen.getByRole('separator');
    expect(divider).toHaveAttribute('aria-valuenow', '35');
    expect(divider).toHaveAttribute('aria-valuemin', '20');
    expect(divider).toHaveAttribute('aria-valuemax', '60');
    fireEvent.keyDown(divider, { key: 'ArrowRight' });
    await waitFor(() => expect(screen.getByRole('separator')).toHaveAttribute('aria-valuenow', '40'));
    await wide.settle();
    const writes = wide.server.requests.filter(
      (request) => request.path.startsWith('/api/me/setting-values') && request.method !== 'GET',
    );
    expect(writes).toHaveLength(1);
    expect(writes[0]?.body).toMatchObject({
      data: { attributes: { key: 'ui.layout.split', value: { 'acme.page/split': 0.4 } } },
    });
    fireEvent.keyDown(screen.getByRole('separator'), { key: 'End' });
    await waitFor(() => expect(screen.getByRole('separator')).toHaveAttribute('aria-valuenow', '60'));
    // R38: choosing a row writes its id, and the detail reads it.
    await user.click(screen.getByText('Write the release notes'));
    await waitFor(() => expect(screen.getByTestId('row-0')).toHaveAttribute('aria-selected', 'true'));
    await waitFor(() =>
      expect(wide.server.requests.filter((request) => RECORD.test(request.path)).length).toBeGreaterThan(0),
    );
    expect(screen.getByTestId('kn-split-view-primary')).toBeInTheDocument();
    cleanup();

    // Compact: one pane at a time, and the browser's Back clears the selection.
    width(390);
    const before = window.history.length;
    await open();
    await screen.findByTestId('data-table');
    expect(screen.queryByRole('separator')).not.toBeInTheDocument();
    expect(screen.queryByTestId('kn-split-view-detail')).not.toBeInTheDocument();
    await user.click(screen.getByText('Write the release notes'));
    await screen.findByTestId('kn-split-view-back');
    expect(screen.queryByTestId('kn-split-view-primary')).not.toBeInTheDocument();
    expect(window.history.length).toBe(before + 1);
    await act(async () => {
      window.history.back();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    await screen.findByTestId('kn-split-view-primary');
    expect(screen.queryByTestId('kn-split-view-detail')).not.toBeInTheDocument();
    expect(screen.queryByTestId('row-0')).not.toHaveAttribute('aria-selected', 'true');
  });

  // Kn-dev spec p8/30 R14a: the browser's Back over unsaved work keeps the history entry.
  it('browser back with unsaved work keeps the entry', async () => {
    const user = userEvent.setup();
    width(390);
    const form = component('form', 'kn.record-form', {
      collection: 'tasks',
      id: { $state: 'chosen' },
      routes: ROUTES,
    });
    const split = DEFINITION.nodes[0] as { slots: Record<string, unknown[]> };
    // Keep: the question is answered "no".
    const confirm = vi.fn(() => Promise.resolve(false));
    const view = await open(
      { ...DEFINITION, nodes: [{ ...split, slots: { ...split.slots, detail: [form] } }] },
      { confirm },
    );
    await screen.findByTestId('data-table');
    await user.click(screen.getByText('Write the release notes'));
    const title = await screen.findByDisplayValue('Write the release notes');
    await user.type(title, '!');
    await view.settle();
    const length = window.history.length;
    await act(async () => {
      window.history.back();
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    await view.settle();
    // The question is asked, the pane and the edit stay, and the entry is back.
    expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ testId: 'unsaved' }), expect.anything());
    expect(screen.getByDisplayValue('Write the release notes!')).toBeInTheDocument();
    expect(window.history.length).toBe(length);
    expect((window.history.state as Record<string, unknown> | null)?.knSplitView).toBe('split');
  });
});
