// The internal rules of spec p2/35 (R18, R23, R9), which a browser cannot pin down: what a save
// carries, what repaints on a selection, and which validation answer counts.
import type { ViewUpgrader } from '@kn/blocks/view-runtime';
import type { ApiClient, ViewDefinition } from '@kn/sdk';
import { I18nProvider } from '@kn/ui';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { Profiler, type ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { SETUP_MESSAGES } from '../../messages.ts';
import { Canvas } from './Canvas.tsx';
import { BuilderContext } from './context.tsx';
import type { ComponentNode } from './model.ts';
import { BuilderStore, type Descriptor, VALIDATION_DEBOUNCE_MS } from './store.ts';
import { UPGRADERS, UpgradeDialog } from './Upgrade.tsx';

const section = (id: string, type = 'kn.section', componentVersion = '1.0.0'): ComponentNode => ({
  kind: 'component',
  id,
  type,
  componentVersion,
  props: { title: id },
  slots: {},
  events: {},
});

const definitionOf = (nodes: readonly ComponentNode[]): ViewDefinition =>
  ({ schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes }) as unknown as ViewDefinition;

const SECTION: Descriptor = {
  key: 'kn.section',
  displayName: 'Section',
  category: 'layout',
  version: '1.0.0',
  placements: ['view'],
  propsSchema: { type: 'object', properties: {} },
  slots: [],
  events: [],
};

interface Answer {
  readonly resolve: (diagnostics: readonly unknown[]) => void;
  readonly reject: () => void;
}

/** Timers run by hand, and every validation answered by hand, so tests set the order. */
function harness(definition: ViewDefinition) {
  const pending: (() => void)[] = [];
  const answers: Answer[] = [];
  const attributes = {
    name: 'accounts',
    displayName: 'Accounts',
    area: 'app',
    published: false,
    definition,
  };
  const patches: { body: unknown; options: unknown }[] = [];
  const api = {
    // The SDK client refuses a query in the path; the fake refuses it the same way.
    get: async (path: string, options?: { query?: Record<string, string> }) => {
      if (path.includes('?')) {
        throw new Error('Refused: pass the query through options.query, never in the path');
      }
      return path === '/api/components'
        ? { data: { data: [{ id: 'c', attributes: SECTION }] }, etag: null }
        : options?.query?.['filter[name][eq]'] === 'accounts'
          ? { data: { data: [{ id: 'v1', attributes }] }, etag: null }
          : { data: { data: { id: 'v1', attributes } }, etag: '"1"' };
    },
    post: (_: string) =>
      new Promise((resolve, reject) => {
        answers.push({
          resolve: (diagnostics) => resolve({ data: { data: { attributes: { diagnostics } } } }),
          reject: () => reject(new Error('down')),
        });
      }),
    patch: async (_: string, body: { data: { attributes: Record<string, unknown> } }, options: unknown) => {
      patches.push({ body, options });
      return { data: { data: { id: 'v1', attributes: { ...attributes, ...body.data.attributes } } }, etag: '"2"' };
    },
  } as unknown as ApiClient;
  const store = new BuilderStore(api, 'accounts', {
    setTimeout: (run) => pending.push(run),
    clearTimeout: () => {},
    now: () => 0,
  });
  return {
    store,
    answers,
    patches,
    /** Runs the debounce timers, as the browser would after `VALIDATION_DEBOUNCE_MS`. */
    tick: () => {
      for (const run of pending.splice(0)) {
        run();
      }
    },
  };
}

const shown = (store: BuilderStore, children: ReactNode) =>
  render(
    <I18nProvider messages={SETUP_MESSAGES}>
      <BuilderContext.Provider value={store}>{children}</BuilderContext.Provider>
    </I18nProvider>,
  );

afterEach(() => {
  UPGRADERS.current = [];
  vi.restoreAllMocks();
});

describe('the view builder', () => {
  it('builder_keeps_unknown_nodes', async () => {
    // R18: a node the catalog lacks shows a placeholder, and a save writes it back unchanged
    const unknown = section('gone', 'kn.retired', '3.2.1');
    const { store, patches } = harness(definitionOf([unknown, section('kept')]));
    await store.load();
    shown(store, <Canvas />);
    expect(screen.getByTestId('builder-unknown-gone').textContent).toContain('kn.retired');
    act(() => store.edit((old) => ({ ...old, description: 'edited' }) as ViewDefinition));
    await act(() => store.save());
    const saved = patches[0]?.body as { data: { attributes: { definition: ViewDefinition } } };
    expect(saved.data.attributes.definition.nodes[0]).toEqual(unknown);
  });

  it('builder_upgrade_uses_preview_and_patch', async () => {
    // R18: nothing upgrades on load; the preview shows first; applying is the normal PATCH
    const upgrader: ViewUpgrader = {
      from: { key: 'kn.section', major: 0 },
      to: { key: 'kn.section', version: '1.0.0' },
      upgrade: (node) => ({ ...node.props, upgraded: true }),
    };
    UPGRADERS.current = [upgrader];
    const { store, patches } = harness(definitionOf([section('old', 'kn.section', '0.9.0')]));
    await store.load();
    shown(
      store,
      <>
        <Canvas />
        <UpgradeDialog />
      </>,
    );
    expect(patches).toEqual([]);
    expect(store.dirty()).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: 'Upgrade' }));
    expect(screen.getByTestId('builder-upgrade-definition').textContent).toContain('"upgraded": true');
    expect(store.dirty()).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: 'Apply' }));
    expect(store.dirty()).toBe(true);
    await act(() => store.save());
    expect(patches).toHaveLength(1);
    expect(patches[0]?.options).toEqual({ ifMatch: '"1"' });
    const saved = patches[0]?.body as { data: { attributes: { definition: { nodes: ComponentNode[] } } } };
    expect(saved.data.attributes.definition.nodes[0]).toMatchObject({
      componentVersion: '1.0.0',
      props: { upgraded: true },
    });
  });

  it('builder_500_nodes_stay_responsive', async () => {
    // R23: a selection repaints the two nodes it changes, inside one 16 ms frame
    const nodes = Array.from({ length: 500 }, (_, index) => section(`n${index}`));
    const { store } = harness(definitionOf(nodes));
    await store.load();
    const commits: number[] = [];
    shown(
      store,
      <Profiler id="canvas" onRender={(_, __, actual) => commits.push(actual)}>
        <Canvas />
      </Profiler>,
    );
    commits.length = 0;
    for (let index = 0; index < 21; index += 1) {
      act(() => store.select(`n${index * 20}`));
    }
    const median = [...commits].sort((a, b) => a - b)[Math.floor(commits.length / 2)];
    expect(commits.length).toBeGreaterThan(0);
    expect(median).toBeLessThan(16);
  });

  it('builder_stale_validation_is_ignored', async () => {
    // R9: only the newest answer counts, whatever order the answers arrive in
    const { store, answers, tick } = harness(definitionOf([section('a')]));
    await store.load();
    tick();
    store.edit((old) => ({ ...old, description: 'first' }) as ViewDefinition);
    tick();
    store.edit((old) => ({ ...old, description: 'second' }) as ViewDefinition);
    tick();
    expect(answers).toHaveLength(3);
    expect(store.publishable()).toBe(false);
    answers[2]?.resolve([]);
    await vi.waitFor(() => expect(store.get().check).toBe('checked'));
    answers[1]?.resolve([{ severity: 'error', code: 'OLD', pointer: '/nodes/0', message: 'old' }]);
    answers[0]?.reject();
    await new Promise((resolve) => setTimeout(resolve, VALIDATION_DEBOUNCE_MS / 100));
    expect(store.get().diagnostics).toEqual([]);
    expect(store.get().check).toBe('checked');
    expect(store.publishable()).toBe(true);
  });
});
