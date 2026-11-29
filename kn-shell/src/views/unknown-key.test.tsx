// A module key in a view (kn-dev spec p4/16 C15): module code UI is retired, so a key whose owner is
// not first-party resolves like any unknown key, the view runtime's unknown-key status (spec p2/29),
// and nothing is fetched for it.
import { CoreView } from '@kn/blocks/view-runtime';
import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { DraftViewBlocks } from '../pages/ViewPage.tsx';
import { renderWithShell } from '../testing/shell.tsx';

const node = (id: string, type: string, props: object = {}) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots: {},
  events: {},
});

describe('views/unknown-key', () => {
  it('a module key renders the unknown-key status', async () => {
    const nodes = [
      node('heading', 'kn.page-header', { title: 'Sample view' }),
      node('card', 'acc-example.plan-card', { plan: 'Gold' }),
    ];
    const definition = { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes };
    const shell = renderWithShell(
      <DraftViewBlocks area="app">
        {(registry) => <CoreView target={{ definition, name: 'tenant.sample' }} registry={registry} />}
      </DraftViewBlocks>,
    );
    expect(await screen.findByText('Sample view')).toBeInTheDocument();
    // The node's status is the runtime's, as for any key this build does not have; its siblings render.
    expect(screen.getByTestId('view-node-card-unsupported')).toBeInTheDocument();
    expect(screen.queryByTestId('view-node-card-module-unavailable')).toBeNull();
    expect(screen.queryByTestId('view-node-card-module-retry')).toBeNull();
    // No request leaves for module code.
    expect(shell.requests.some((request) => request.path.startsWith('/ui/modules/'))).toBe(false);
  });
});
