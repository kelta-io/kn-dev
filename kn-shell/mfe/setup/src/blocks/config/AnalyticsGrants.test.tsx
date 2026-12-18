import { screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { AnalyticsGrants } from './AnalyticsGrants.tsx';

const PATH = '/api/admin/analytics-grants';

describe('kn.analytics-grants', () => {
  it('shows the state and scope of a recorded platform grant', async () => {
    renderBlock(
      AnalyticsGrants,
      {},
      {
        api: {
          [`GET ${PATH}`]: () =>
            list(
              [
                {
                  type: 'analytics-grants',
                  id: 'fixture',
                  attributes: {
                    tenant: 'example-tenant',
                    role: 'report_reader',
                    declarations: ['orders'],
                    orgNode: null,
                    expiresAt: null,
                    state: 'GRANTED',
                  },
                },
              ],
              PATH,
            ),
        },
      },
    );
    const table = await screen.findByRole('table', { name: 'Analytics grants' });
    for (const text of ['example-tenant', 'report_reader', 'orders', 'All nodes', 'No expiry', 'GRANTED']) {
      expect(within(table).getByText(text)).toBeVisible();
    }
  });

  it('shows the platform API refusal without rendering the grants table', async () => {
    renderBlock(AnalyticsGrants, {}, { api: { [`GET ${PATH}`]: () => apiError(403, 'FORBIDDEN') } });
    expect(await screen.findByText('Could not load analytics grants')).toBeVisible();
    expect(screen.queryByRole('table')).toBeNull();
  });
});
