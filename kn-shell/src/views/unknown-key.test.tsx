// A module key in a view (kn-dev spec p4/16 C15): module code UI is retired, so a key whose owner is
// not first-party resolves like any unknown key, the view runtime's unknown-key status (spec p2/29),
// and nothing is fetched for it.
import { type AdmittedView, ViewRuntime } from '@kn/blocks/view-runtime';
import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { DraftViewBlocks } from '../pages/ViewPage.tsx';
import { renderWithShell } from '../testing/shell.tsx';

const LIMITS = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

const node = (id: string, type: string, props: object = {}) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots: {},
  events: {},
});

function view(nodes: readonly unknown[]): AdmittedView {
  return {
    name: 'tenant.sample',
    area: 'app',
    contentHash: 'a'.repeat(64),
    definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes } as never,
    limits: LIMITS as never,
    subjectId: 'subject',
    tenantId: 'tenant',
  };
}

describe('views/unknown-key', () => {
  it('a module key renders the unknown-key status', async () => {
    const admitted = view([
      node('heading', 'kn.page-header', { title: 'Sample view' }),
      node('card', 'acc-example.plan-card', { plan: 'Gold' }),
    ]);
    const shell = renderWithShell(
      <DraftViewBlocks view={admitted}>
        {(registry) => <ViewRuntime view={admitted} routeParams={{}} principalKey="tenant:user" registry={registry} />}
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
