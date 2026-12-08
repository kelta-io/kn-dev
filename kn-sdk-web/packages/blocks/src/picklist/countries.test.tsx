/** kn-dev spec p8/14 R28: Add countries fills a picklist's values from kn-protocol `ui/countries.json`. */
import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { AddCountriesButton, loadCountries, withCountries } from './countries.tsx';

describe('Add countries', () => {
  it('merges by value: values already there keep their place, label and icon', () => {
    const list = [
      { code: 'DE', name: 'Germany' },
      { code: 'FR', name: 'France' },
    ];
    const values = [
      { value: 'FR', label: 'La France', color: '#0055a4' },
      { value: 'other', label: 'Other' },
    ];
    expect(withCountries(values, list)).toEqual([
      { value: 'FR', label: 'La France', color: '#0055a4' },
      { value: 'other', label: 'Other' },
      { value: 'DE', label: 'Germany', icon: 'flag:de' },
    ]);
    expect(withCountries(withCountries(values, list), list)).toHaveLength(3);
  });

  it('reads every country of the list, one flag each', async () => {
    const list = await loadCountries();
    expect(list.length).toBeGreaterThan(240);
    expect(list.find((country) => country.code === 'DE')).toEqual({ code: 'DE', name: 'Germany' });
    expect(new Set(list.map((country) => country.code)).size).toBe(list.length);
  });

  it('the button adds them', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    renderBlock(<AddCountriesButton values={[{ value: 'DE', label: 'Deutschland' }]} onChange={onChange} />);
    await user.click(screen.getByTestId('picklist-add-countries'));
    await waitFor(() => expect(onChange).toHaveBeenCalledOnce());
    const values = onChange.mock.calls[0]?.[0] as { value: string; label: string; icon?: string }[];
    expect(values[0]).toEqual({ value: 'DE', label: 'Deutschland' });
    expect(values.filter((option) => option.value === 'DE')).toHaveLength(1);
    expect(values.find((option) => option.value === 'FR')).toEqual({ value: 'FR', label: 'France', icon: 'flag:fr' });
  });
});
