// kn-dev spec p8/43 R22: the open tab of a setup screen is in the address, as a record page's is.
import { act, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { renderBlock } from '../../testing.tsx';
import { SetupTabs } from './SetupTabs.tsx';

const PROPS = {
  label: 'Connectors',
  tabs: [
    { label: 'Connectors', value: 'connectors' },
    { label: 'Request log', value: 'requests' },
  ],
};
const SLOTS = { tab1: <p>the connectors</p>, tab2: <p>the requests</p> };
const show = async (address: string) => {
  const view = renderBlock(SetupTabs, PROPS, { slots: SLOTS });
  await act(() => view.router.navigate(address));
  return view;
};

describe('kn.setup-tabs', () => {
  it('opens the tab the address names, and writes the one chosen beside what is there', async () => {
    const { user, router } = await show('/?tab=requests&sort=name');
    expect(await screen.findByRole('tab', { name: 'Request log' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('the requests')).toBeVisible();
    await user.click(screen.getByRole('tab', { name: 'Connectors' }));
    expect(screen.getByText('the connectors')).toBeVisible();
    expect(router.state.location.search).toBe('?tab=connectors&sort=name');
  });

  it('an unknown tab opens the first', async () => {
    await show('/?tab=no-such-tab');
    expect(await screen.findByRole('tab', { name: 'Connectors' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('the connectors')).toBeVisible();
  });
});
