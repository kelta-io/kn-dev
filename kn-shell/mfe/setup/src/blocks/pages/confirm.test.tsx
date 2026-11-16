import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { jsonApi } from '../../../../../src/testing/shell.tsx';
import { renderPart } from '../../testing.tsx';
import { CollectionDeleteDialog } from './collections/actions.tsx';
import { PrivilegedConfirm } from './confirm.tsx';

const COLLECTION: JsonApiResource = {
  type: 'collections',
  id: '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a',
  attributes: { name: 'orders', displayName: 'Orders <b>now</b>' },
  links: { self: '/acme-co/api/collections/0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a' },
};

describe('R19: confirmations name their target', () => {
  it('confirm_dialog_shows_the_server_display_value', async () => {
    const remove = vi.fn(() => jsonApi(204));
    renderPart(<CollectionDeleteDialog collection="collections" record={COLLECTION} close={vi.fn()} />, {
      api: { [`DELETE /api/collections/${COLLECTION.id}`]: remove },
    });
    const dialog = await screen.findByRole('alertdialog');
    // The server's value, as text on its own line: never markup, never inside a message.
    const target = within(dialog).getByTestId('confirm-dialog-target');
    expect(target).toHaveTextContent('Orders <b>now</b> (orders)');
    expect(target.querySelector('b')).toBeNull();
    expect(remove).not.toHaveBeenCalled();
  });

  it('a failed action stays in the dialog, its target still named', async () => {
    const runs: boolean[] = [];
    const { user } = renderPart(
      <PrivilegedConfirm
        open
        onOpenChange={vi.fn()}
        title="Delete"
        description="Delete it?"
        target="orders"
        onConfirm={async (force) => {
          runs.push(force);
          if (!force) {
            throw new Error('refused');
          }
        }}
      />,
    );
    await user.click(await screen.findByTestId('confirm-dialog-confirm'));
    await waitFor(() => expect(runs).toEqual([false]));
    expect(screen.getByTestId('confirm-dialog-target')).toHaveTextContent('orders');
  });
});
