// `kn.dashboard-tile` (kn-dev spec p2/45 R41, R44): the tile's name and its heading.
import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { DashboardTileNode } from './Dashboard.tsx';

const tile = (props: Record<string, unknown>) => (
  <DashboardTileNode
    testId="view-node-open"
    nodeId="open"
    props={props}
    model={{ title: typeof props.title === 'string' ? props.title : 'Open tickets' }}
    slots={{ child: <h4>Open tickets</h4> }}
    slotIds={{ child: ['stat'] }}
    on={{}}
    dispatch={() => undefined}
    pending={false}
  />
);

describe('a dashboard tile', () => {
  it('draws its own title as a heading', () => {
    render(tile({ title: 'This week' }));
    expect(screen.getByRole('region', { name: 'This week' })).toBeVisible();
    expect(screen.getByRole('heading', { level: 3, name: 'This week' })).toBeVisible();
  });

  it("is named by its child's title without drawing it a second time", () => {
    render(tile({}));
    expect(screen.getByRole('region', { name: 'Open tickets' })).toBeVisible();
    expect(screen.getAllByText('Open tickets')).toHaveLength(1);
  });
});
