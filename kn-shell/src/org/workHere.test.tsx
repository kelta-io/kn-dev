// "Work here" (kn-dev spec p9/13 R19, R23).
import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { type ReactNode, useState } from 'react';
import { describe, expect, it } from 'vitest';
import { jsonApi, renderWithShell } from '../testing/shell.tsx';
import { useWorkHere, WORK_HERE, workHereUnbound } from './workHere.tsx';

const PERMISSIONS = { systemPermissions: {}, objectPermissions: {}, fieldPermissions: {} };

const resource = (type: string, id: string): JsonApiResource =>
  ({ type, id, attributes: {}, links: {} }) as unknown as JsonApiResource;

/** The caller's live assignments: `[id, node, profile]`. */
function assignments(rows: readonly (readonly [string, string, string])[]) {
  return () =>
    jsonApi(200, {
      data: rows.map(([id, node, profile]) => ({
        type: 'org-assignments',
        id,
        relationships: {
          orgNode: { data: { type: 'org-nodes', id: node } },
          profile: { data: { type: 'profiles', id: profile } },
        },
      })),
      included: [
        ...['n1', 'n2', 'n3'].map((id) => ({ type: 'org-nodes', id, attributes: { name: `Node ${id}` } })),
        ...['p-admin', 'p-user'].map((id) => ({ type: 'profiles', id, attributes: { name: `Profile ${id}` } })),
      ],
    });
}

/** The action as a record page holds it: its menu entry when visible, its dialog when chosen. */
function Probe({ collection, node }: { readonly collection: string; readonly node: string }): ReactNode {
  const action = useWorkHere({ [WORK_HERE]: workHereUnbound })[WORK_HERE];
  const [open, setOpen] = useState(false);
  const record = resource(collection, node);
  if (action === undefined) {
    return null;
  }
  const shown = action.visible?.({ collection, record, permissions: PERMISSIONS }) !== false;
  return (
    <>
      <span data-testid="probe-ready" />
      {shown ? <button type="button" data-testid="work-here" onClick={() => setOpen(true)} /> : null}
      {open ? <action.Dialog collection={collection} record={record} close={() => setOpen(false)} /> : null}
    </>
  );
}

const HELD = assignments([
  ['a1', 'n1', 'p-admin'],
  ['a2', 'n2', 'p-user'],
]);

function renderProbe(collection: string, node: string, api = HELD) {
  return renderWithShell(<Probe collection={collection} node={node} />, {
    orgAssignmentId: 'a1',
    api: { 'GET /api/me/org-assignments': api },
  });
}

describe('shell.org.work-here', () => {
  it('work here shows only for a held assignment elsewhere', async () => {
    // Before it is bound to the caller's assignments, it shows nowhere.
    expect(
      workHereUnbound.visible?.({
        collection: 'org-nodes',
        record: resource('org-nodes', 'n2'),
        permissions: PERMISSIONS,
      }),
    ).toBe(false);

    // A node where the caller holds one that is not the active one: one assignment switches at once.
    const elsewhere = renderProbe('org-nodes', 'n2');
    await elsewhere.user.click(await screen.findByTestId('work-here'));
    await waitFor(() => expect(elsewhere.switchAssignment).toHaveBeenCalledWith('a2'));
    expect(elsewhere.switchAssignment).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('assignment-dialog')).toBeNull();
    // The id sent is one the list served (R23), read with its node and profile.
    const read = elsewhere.requests.find((request) => request.path === '/api/me/org-assignments');
    expect(read?.query.get('include')).toBe('orgNode,profile');
    elsewhere.unmount();

    // Where the only one is the active one, where the caller holds none, and on another collection.
    for (const [collection, node] of [
      ['org-nodes', 'n1'],
      ['org-nodes', 'n3'],
      ['users', 'n2'],
    ] as const) {
      const view = renderProbe(collection, node);
      await waitFor(() => expect(view.requests.some((r) => r.path === '/api/me/org-assignments')).toBe(true));
      await screen.findByTestId('probe-ready');
      // Let the answer land before judging.
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(screen.queryByTestId('work-here')).toBeNull();
      view.unmount();
    }
  });

  it('several assignments ask which profile', async () => {
    const view = renderProbe(
      'org-nodes',
      'n2',
      assignments([
        ['a1', 'n1', 'p-admin'],
        ['a2', 'n2', 'p-user'],
        ['a3', 'n2', 'p-admin'],
      ]),
    );
    await view.user.click(await screen.findByTestId('work-here'));
    const dialog = await screen.findByTestId('assignment-dialog');
    expect(dialog).toHaveTextContent('Work here as');
    expect(screen.getByTestId('assignment-row-a2')).toHaveTextContent('Node n2 · Profile p-user');
    expect(screen.getByTestId('assignment-row-a3')).toHaveTextContent('Node n2 · Profile p-admin');
    expect(screen.queryByTestId('assignment-row-a1')).toBeNull();
    expect(view.switchAssignment).not.toHaveBeenCalled();
    await view.user.click(screen.getByTestId('assignment-row-a3'));
    await waitFor(() => expect(view.switchAssignment).toHaveBeenCalledWith('a3'));
    expect(view.switchAssignment).toHaveBeenCalledTimes(1);
  });
});
