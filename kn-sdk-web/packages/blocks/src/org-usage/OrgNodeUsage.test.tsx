/** `kn.org-node-usage`'s web renderer over the core's model (kn-dev spec p9/13 R10–R12). */
import type { RenderModelOrgNodeUsage, RenderModelOrgNodeUsageEntry } from '@kn/protocol';
import { fireEvent, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { OrgNodeUsageNode } from './OrgNodeUsage.tsx';

function nodeProps(model: RenderModelOrgNodeUsage): ViewComponentProps<RenderModelOrgNodeUsage> {
  return {
    testId: 'view-node-n',
    nodeId: 'n',
    props: {},
    model,
    slots: {},
    slotIds: {},
    on: {},
    dispatch: vi.fn(),
    pending: false,
  };
}

const seats = {
  meter: 'seats',
  label: 'Seats',
  used: 9,
  direct: 2,
  limit: 10,
  limitSource: 'entitlement' as const,
  period: false,
  usedText: '9',
  directText: '2',
  limitText: 'of 10',
  periodText: null,
};

const entry = (over: Partial<RenderModelOrgNodeUsageEntry> = {}): RenderModelOrgNodeUsageEntry => ({
  id: 'n1',
  name: 'Northwind',
  nodeType: 'REGION',
  status: 'ACTIVE',
  // The core's level: here it says `ok` while the numbers are past the warn ratio, so a renderer
  // that computed its own would show `near`.
  health: 'ok',
  healthMeter: null,
  open: null,
  meters: [seats],
  ...over,
});

describe('OrgNodeUsage', () => {
  it('draws the served level and computes nothing', () => {
    const props = nodeProps({
      status: 'ready',
      mode: 'children',
      compact: false,
      label: 'Below',
      unavailable: null,
      columns: [{ meter: 'seats', label: 'Seats' }],
      rows: [entry(), entry({ id: 'n2', name: 'Southwind', health: 'full', healthMeter: 'seats', meters: [null] })],
      emptyText: null,
      page: { number: 1, totalPages: 2, previous: false, next: true },
    });
    renderBlock(<OrgNodeUsageNode {...props} />);
    const rows = screen.getAllByTestId('kn-org-usage-row');
    expect(rows).toHaveLength(2);
    const first = within(rows[0] as HTMLElement).getByTestId('kn-org-usage-badge');
    expect(first.dataset.health).toBe('ok');
    expect(first.textContent).toBe('OK');
    const second = within(rows[1] as HTMLElement).getByTestId('kn-org-usage-badge');
    expect(second.dataset.health).toBe('full');
    expect(second.dataset.meter).toBe('seats');
    // The served texts as served; a node with no such meter draws no cell.
    expect(within(rows[0] as HTMLElement).getByTestId('kn-org-usage-meter').textContent).toBe('9 of 10');
    expect(within(rows[1] as HTMLElement).queryByTestId('kn-org-usage-meter')).toBeNull();
    fireEvent.click(screen.getByTestId('kn-org-usage-next'));
    expect(props.dispatch).toHaveBeenCalledWith('page', { number: 2 });
    expect((screen.getByTestId('kn-org-usage-previous') as HTMLButtonElement).disabled).toBe(true);
  });

  it('an offboarding node shows its level', () => {
    renderBlock(
      <OrgNodeUsageNode
        {...nodeProps({
          status: 'ready',
          mode: 'node',
          compact: false,
          label: 'Usage',
          unavailable: null,
          columns: [{ meter: 'seats', label: 'Seats' }],
          node: entry({ status: 'SUSPENDED', health: 'offboarding' }),
        })}
      />,
    );
    const badge = screen.getByTestId('kn-org-usage-badge');
    expect(badge.dataset.health).toBe('offboarding');
    expect(badge.textContent).toBe('Offboarding');
    expect(screen.getByTestId('kn-org-usage-meter').dataset.meter).toBe('seats');
  });

  it('compact draws the badge alone; a refused read says so; an error retries', () => {
    const { unmount } = renderBlock(
      <OrgNodeUsageNode
        {...nodeProps({
          status: 'ready',
          mode: 'node',
          compact: true,
          label: 'Usage',
          unavailable: null,
          columns: [{ meter: 'seats', label: 'Seats' }],
          node: entry({ health: 'near', healthMeter: 'seats' }),
        })}
      />,
    );
    expect(screen.getByTestId('kn-org-usage-badge').dataset.health).toBe('near');
    expect(screen.queryByTestId('kn-org-usage-meter')).toBeNull();
    unmount();
    const refused = renderBlock(
      <OrgNodeUsageNode
        {...nodeProps({
          status: 'ready',
          mode: 'node',
          compact: false,
          label: 'Usage',
          unavailable: 'Usage is not available to you here',
          columns: [],
          node: entry({ status: 'SUSPENDED', health: 'suspended', meters: [] }),
        })}
      />,
    );
    expect(screen.getByTestId('kn-org-usage-unavailable').textContent).toBe('Usage is not available to you here');
    expect(screen.getByTestId('kn-org-usage-badge').dataset.health).toBe('suspended');
    refused.unmount();
    const props = nodeProps({
      status: 'error',
      mode: 'node',
      compact: false,
      label: 'Usage',
      errorText: 'The usage could not be read',
      retryLabel: 'Retry',
    });
    renderBlock(<OrgNodeUsageNode {...props} />);
    fireEvent.click(within(screen.getByTestId('kn-org-usage-error')).getByRole('button'));
    expect(props.dispatch).toHaveBeenCalledWith('$retry');
  });
});
