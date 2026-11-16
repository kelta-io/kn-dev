// The view builder's notice (kn-dev spec p4/14 C17): beside an isolated block's props, and not
// beside a compiled or same-origin module block's.
import type { ApiClient, ViewDefinition } from '@kn/sdk';
import { I18nProvider } from '@kn/ui';
import { act, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { SETUP_MESSAGES } from '../../i18n.ts';
import { BuilderContext } from './context.tsx';
import { Inspector } from './Inspector.tsx';
import { BuilderStore, type Descriptor } from './store.ts';

const descriptor = (key: string): Descriptor => ({
  key,
  displayName: key,
  category: 'module',
  version: '1.0.0',
  placements: ['view'],
  propsSchema: { type: 'object', properties: { label: { type: 'string', 'x-kn-bindable': true } } },
  slots: [],
  events: [],
});

const node = (id: string, type: string) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props: {},
  slots: {},
  events: {},
});

const DEFINITION = {
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [node('compiled', 'kn.section'), node('same', 'acc-example.plan-card'), node('framed', 'acc-frame.chart')],
} as unknown as ViewDefinition;

const MANIFEST = {
  data: { type: 'ui-manifests', id: 'm', attributes: {}, relationships: {} },
  included: [
    { type: 'ui-module-bundles', id: 'b', attributes: { exposes: { 'acc-example.plan-card': {} } } },
    { type: 'ui-isolated-modules', id: 'i', attributes: { exposes: { 'acc-frame.chart': {} } } },
  ],
};

function store(manifest: unknown = MANIFEST) {
  const attributes = {
    name: 'accounts',
    displayName: 'Accounts',
    area: 'app',
    published: false,
    definition: DEFINITION,
  };
  const api = {
    get: async (path: string, options?: { query?: Record<string, string> }) => {
      if (path === '/api/components') {
        return {
          data: {
            data: ['kn.section', 'acc-example.plan-card', 'acc-frame.chart'].map((key) => ({
              id: key,
              attributes: descriptor(key),
            })),
          },
          etag: null,
        };
      }
      if (path === '/api/ui/manifest') {
        if (manifest === null) {
          throw new Error('down');
        }
        return { data: manifest, etag: null };
      }
      return options?.query?.['filter[name][eq]'] === 'accounts'
        ? { data: { data: [{ id: 'v1', attributes }] }, etag: null }
        : { data: { data: { id: 'v1', attributes } }, etag: '"1"' };
    },
    post: () => new Promise(() => undefined),
  } as unknown as ApiClient;
  return new BuilderStore(api, 'accounts', { setTimeout: () => 0, clearTimeout: () => undefined, now: () => 0 });
}

async function inspect(builder: BuilderStore, id: string) {
  act(() => builder.select(id));
}

describe('IsolatedBindingNotice', () => {
  it("shows beside an isolated block's props, not beside a compiled or same-origin one", async () => {
    const builder = store();
    await builder.load();
    render(
      <I18nProvider messages={SETUP_MESSAGES}>
        <BuilderContext.Provider value={builder}>
          <Inspector />
        </BuilderContext.Provider>
      </I18nProvider>,
    );
    await inspect(builder, 'framed');
    expect(screen.getByTestId('builder-isolated-binding-framed')).toHaveTextContent(
      "This block's module can receive what you bind into it",
    );
    await inspect(builder, 'same');
    expect(screen.queryByTestId('builder-isolated-binding-same')).toBeNull();
    await inspect(builder, 'compiled');
    expect(screen.queryByTestId('builder-isolated-binding-compiled')).toBeNull();
  });

  it('a manifest that cannot be read marks nothing, and the builder still opens', async () => {
    const builder = store(null);
    await builder.load();
    expect(builder.get().phase).toBe('ready');
    expect(builder.get().isolatedKeys).toEqual([]);
  });
});
