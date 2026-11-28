import { I18nProvider } from '@kn/ui';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { MESSAGES } from '../testing/render.tsx';
import { PropertyList, properties } from './PropertyList.tsx';

afterEach(cleanup);

describe('kn.property-list (kn-dev spec p4/16 G9)', () => {
  it('lists the pairs by name, values as text', () => {
    expect(properties({ b: 2, a: 'x', c: null, d: { e: true }, f: false })).toEqual([
      { name: 'a', value: 'x' },
      { name: 'b', value: '2' },
      { name: 'c', value: '' },
      { name: 'd', value: '{"e":true}' },
      { name: 'f', value: 'false' },
    ]);
    expect(properties([{ key: 'k', value: 1 }, { nope: 1 }])).toEqual([{ name: 'k', value: '1' }]);
    expect(properties(null)).toEqual([]);
    expect(properties('text')).toEqual([]);

    render(
      <I18nProvider messages={MESSAGES}>
        <PropertyList title="Attributes" value={{ 'http.method': 'GET', html: '<i>x</i>' }} />
      </I18nProvider>,
    );
    const items = screen.getAllByTestId('property-list-item');
    expect(items.map((item) => item.textContent)).toEqual(['html<i>x</i>', 'http.methodGET']);
    expect(document.querySelector('i')).toBeNull();
  });

  it('shows the empty message with no pair', () => {
    render(
      <I18nProvider messages={MESSAGES}>
        <PropertyList value={{}} />
      </I18nProvider>,
    );
    expect(screen.getByTestId('property-list-empty').textContent).toBe('No values');
  });
});
