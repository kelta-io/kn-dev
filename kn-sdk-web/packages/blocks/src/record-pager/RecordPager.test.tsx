/**
 * `kn.record-pager` through the shared core (kn-dev spec p8/30 R11–R13): the keys work with focus in
 * the split view and nowhere else, not while typing and not with a modifier, and each step is said.
 */
import { fireEvent, screen, waitFor } from '@testing-library/react';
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
    component('outside', 'kn.button', {}, { slots: { children: [{ id: 't', kind: 'text', value: 'Outside' }] } }),
    component(
      'split',
      'kn.split-view',
      { selectionState: 'chosen' },
      {
        slots: {
          primary: [
            component('list', 'kn.record-list', { collection: 'tasks', routes: ROUTES, selectState: 'chosen' }),
          ],
          detail: [component('pager', 'kn.record-pager', { selectionState: 'chosen' })],
        },
      },
    ),
  ],
  state: { chosen: { schema: { type: ['string', 'null'], maxLength: 100 }, default: null } },
};

async function open() {
  return renderCoreView({
    definition: DEFINITION,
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

afterEach(() => {
  vi.restoreAllMocks();
});

describe('kn.record-pager', () => {
  it('keys only with focus in the pane, not in inputs, announces', async () => {
    const user = userEvent.setup();
    observedWidth(1000);
    const page = await open();
    await screen.findByTestId('data-table');
    await user.click(screen.getByText('Write the release notes'));
    const position = await screen.findByTestId('kn-record-pager-position');
    await waitFor(() => expect(position).toHaveTextContent(/^1 of /));

    const next = screen.getByTestId('kn-record-pager-next');
    expect(next).toHaveAttribute('aria-keyshortcuts', 'j');
    expect(screen.getByTestId('kn-record-pager-previous')).toHaveAttribute('aria-disabled', 'true');

    // Outside the split view, with a modifier and while typing: nothing.
    fireEvent.keyDown(screen.getByRole('button', { name: 'Outside' }), { key: 'j' });
    fireEvent.keyDown(next, { key: 'j', ctrlKey: true });
    const search = screen.getByTestId('search-input');
    fireEvent.keyDown(search, { key: 'j' });
    await page.settle();
    expect(position).toHaveTextContent(/^1 of /);

    fireEvent.keyDown(next, { key: 'j' });
    await waitFor(() => expect(position).toHaveTextContent(/^2 of /));
    expect(screen.getByRole('status')).toHaveTextContent(/^Record 2 of \d+: Review the access rules$/);
    fireEvent.keyDown(next, { key: 'k' });
    await waitFor(() => expect(position).toHaveTextContent(/^1 of /));
  });
});
