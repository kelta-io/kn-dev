// Spec p2/35 R29–R31: the stage's marks sit on the node they mark. The runtime wraps every node in
// a `display: contents` element, whose own rectangle is empty at the window's corner; jsdom has no
// layout, so each test gives the drawn elements their boxes.
import { drawnBox, StageSurface } from '@kn/blocks/design';
import type { ApiClient, ViewDefinition } from '@kn/sdk';
import { I18nProvider, useT } from '@kn/ui';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { type ReactNode, useMemo } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { SETUP_MESSAGES } from '../../i18n.ts';
import { BuilderContext, useBuilderStore } from './context.tsx';
import { stageHost } from './edits.ts';
import { BuilderStore } from './store.ts';

const definition = {
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: ['first', 'second', 'nothing'].map((id) => ({
    kind: 'component',
    id,
    type: 'kn.page-header',
    componentVersion: '1.0.0',
    props: { title: id },
    slots: {},
    events: {},
  })),
} as unknown as ViewDefinition;

const attributes = { name: 'accounts', area: 'app', published: false, definition };
const api = {
  get: async (path: string) =>
    path === '/api/components'
      ? { data: { data: [] }, etag: null }
      : path === '/api/ui-views'
        ? { data: { data: [{ id: 'v1', attributes }] }, etag: null }
        : { data: { data: { id: 'v1', attributes } }, etag: '"1"' },
  post: () => new Promise(() => {}),
} as unknown as ApiClient;

/** The boxes in window coordinates: the stage starts under the page's header. */
const BOXES: Readonly<Record<string, readonly [number, number, number, number]>> = {
  stage: [24, 209, 896, 400],
  first: [50, 235, 844, 37],
  secondA: [50, 300, 200, 40],
  secondB: [50, 345, 300, 20],
};

function Stage(): ReactNode {
  const store = useBuilderStore();
  const t = useT();
  const host = useMemo(() => stageHost(store, t), [store, t]);
  return (
    <StageSurface host={host} className="stage">
      <div data-testid="view-node-first">
        <header data-box="first">First</header>
      </div>
      <div data-testid="view-node-second">
        <span>
          <p data-box="secondA">A</p>
        </span>
        <p data-box="secondB">B</p>
      </div>
      <div data-testid="view-node-nothing" />
    </StageSurface>
  );
}

async function shown(): Promise<BuilderStore> {
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    return new DOMRect(
      ...(BOXES[this.hasAttribute('data-designing') ? 'stage' : (this.getAttribute('data-box') ?? '')] ?? []),
    );
  });
  const store = new BuilderStore(api, 'accounts', { setTimeout: () => 0, clearTimeout: () => {}, now: () => 0 });
  await act(() => store.load());
  render(
    <I18nProvider messages={SETUP_MESSAGES}>
      <BuilderContext.Provider value={store}>
        <Stage />
      </BuilderContext.Provider>
    </I18nProvider>,
  );
  return store;
}

describe('the stage overlay', () => {
  it('puts the toolbar on the first block, inside the stage and not over the page header', async () => {
    const store = await shown();
    act(() => store.select('first'));
    // 26px under the stage's top: no room above the block, so the toolbar is just inside it.
    expect(screen.getByTestId('builder-node-toolbar')).toHaveStyle({ left: '26px', top: '30px' });
  });

  it('puts the toolbar above a block that has room', async () => {
    const store = await shown();
    act(() => store.select('second'));
    expect(screen.getByTestId('builder-node-toolbar')).toHaveStyle({ left: '26px', top: '57px' });
  });

  it('keeps the toolbar in the stage for a block that draws nothing', async () => {
    const store = await shown();
    act(() => store.select('nothing'));
    expect(screen.getByTestId('builder-node-toolbar')).toHaveStyle({ left: '0px', top: '4px' });
  });

  it('outlines the hovered block around everything it draws', async () => {
    await shown();
    fireEvent.pointerMove(screen.getByText('B'));
    expect(screen.getByTestId('builder-hover')).toHaveStyle({
      left: '26px',
      top: '91px',
      width: '300px',
      height: '65px',
    });
  });

  it('measures a wrapper that draws only text, and nothing for an empty one', async () => {
    await shown();
    const text = document.createElement('span');
    text.textContent = 'Only text';
    vi.spyOn(Range.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(5, 6, 70, 8));
    expect(drawnBox(text)).toEqual({ left: 5, top: 6, right: 75, bottom: 14 });
    expect(drawnBox(document.createElement('span'))).toBeNull();
  });
});
