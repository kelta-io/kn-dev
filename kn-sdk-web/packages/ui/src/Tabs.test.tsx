import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import { TabList, TabsPanel } from './overlays.tsx';

// Kn-dev spec ops/ui-ledger R13: `kn.tab-list` is underline tabs, a tab may carry a count.
function Tabs() {
  const [value, setValue] = useState('details');
  return (
    <TabList
      label="Record"
      value={value}
      onValueChange={setValue}
      tabs={[
        { value: 'details', label: 'Details', testId: 'tab-details' },
        { value: 'contacts', label: 'Contacts', testId: 'tab-contacts', count: 0 },
        { value: 'orders', label: 'Orders', testId: 'tab-orders', count: 12 },
      ]}
    >
      <TabsPanel value="details">Details panel</TabsPanel>
      <TabsPanel value="contacts">Contacts panel</TabsPanel>
      <TabsPanel value="orders">Orders panel</TabsPanel>
    </TabList>
  );
}

describe('Tabs (kn.tab-list)', () => {
  it('a zero count stays visible', () => {
    render(<Tabs />);
    expect(screen.getByTestId('tab-contacts')).toHaveTextContent('Contacts0');
    expect(screen.getByTestId('tab-orders')).toHaveTextContent('Orders12');
    expect(screen.getByTestId('tab-details')).toHaveTextContent(/^Details$/);
  });

  it('active tab is aria-selected and underlined', async () => {
    render(<Tabs />);
    const details = screen.getByRole('tab', { name: 'Details' });
    expect(details).toHaveAttribute('aria-selected', 'true');
    expect(details).toHaveAttribute('data-state', 'active');
    expect(details.className).toContain('data-[state=active]:border-primary');
    expect(details.className).toContain('border-b-2');
    expect(screen.getByRole('tablist', { name: 'Record' }).className).toContain('border-b');
    await userEvent.click(screen.getByTestId('tab-orders'));
    expect(screen.getByTestId('tab-orders')).toHaveAttribute('aria-selected', 'true');
    expect(details).toHaveAttribute('aria-selected', 'false');
    expect(screen.getByText('Orders panel')).toBeVisible();
  });
});
