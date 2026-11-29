import { I18nProvider } from '@kn/ui';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { MESSAGES } from '../testing/render.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { PropertyList, PropertyListNode, properties } from './PropertyList.tsx';

afterEach(cleanup);

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.property-list');
  if (entry === undefined) throw new Error('kn.property-list is not compiled');
  return new Map([...base, ['kn.property-list', { ...entry, Component: PropertyListNode as never }]]);
}

describe('kn.property-list (kn-dev spec p4/16 G9)', () => {
  it('in a view, lists the core pairs by name, values as text', async () => {
    await renderCoreView({
      definition: {
        nodes: [
          component('attrs', 'kn.property-list', {
            title: 'Attributes',
            value: { 'http.method': 'GET', html: '<i>x</i>', status: 200 },
          }),
        ],
      },
      registry: registry(),
    });
    const list = screen.getByTestId('view-node-attrs-list');
    expect(list.getAttribute('aria-label')).toBe('Attributes');
    const items = screen.getAllByTestId('view-node-attrs-list-item');
    expect(items.map((item) => item.textContent)).toEqual(['html<i>x</i>', 'http.methodGET', 'status200']);
    expect(document.querySelector('i')).toBeNull();
  });

  it('in a view, shows the empty message with no pair', async () => {
    await renderCoreView({
      definition: { nodes: [component('attrs', 'kn.property-list', { value: null })] },
      registry: registry(),
    });
    expect(screen.getByTestId('view-node-attrs-list-empty').textContent).toBe('No values');
  });

  it('standalone, lists the pairs by name, values as text', () => {
    expect(properties({ b: 2, a: 'x', c: null, d: { e: true }, f: false })).toEqual([
      { name: 'a', value: 'x' },
      { name: 'b', value: '2' },
      { name: 'c', value: '' },
      { name: 'd', value: '{"e":true}' },
      { name: 'f', value: 'false' },
    ]);
    expect(properties([{ key: 'k', value: 1 }, { nope: 1 }])).toEqual([{ name: 'k', value: '1' }]);
    expect(properties(null)).toEqual([]);
    render(
      <I18nProvider messages={MESSAGES}>
        <PropertyList title="Attributes" value={{}} />
      </I18nProvider>,
    );
    expect(screen.getByTestId('property-list-empty').textContent).toBe('No values');
  });
});
