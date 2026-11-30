/** The web renderers of kn-dev spec p2/44 over the core's models (R13, R28, R30). */
import type { RenderModelStagePath, RenderModelTabs } from '@kn/protocol';
import { fireEvent, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { StagePathNode } from '../stage-path/StagePath.tsx';
import { renderBlock } from '../testing/render.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { TabsNode } from './Tabs.tsx';

/** A `ResizeObserver` that reports one width, so a control lays out at that size class. */
function widthOf(width: number): void {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      readonly #callback: ResizeObserverCallback;
      constructor(callback: ResizeObserverCallback) {
        this.#callback = callback;
      }
      observe(): void {
        this.#callback([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver);
      }
      disconnect(): void {}
      unobserve(): void {}
    },
  );
}

function nodeProps<Model>(model: Model, props: Record<string, unknown> = {}): ViewComponentProps<Model> {
  return {
    testId: 'view-node-n',
    nodeId: 'n',
    props,
    model,
    slots: {},
    slotIds: {},
    on: {},
    dispatch: vi.fn(),
    pending: false,
  };
}

const tabsModel = (count: number): RenderModelTabs => ({
  selectLabel: 'Section',
  selected: 't0',
  tabs: Array.from({ length: count }, (_, index) => ({
    key: `t${index}`,
    label: `Tab ${index}`,
    node: `tab${index}`,
    selected: index === 0,
    badge: null,
    icon: null,
  })),
});

const stageModel = (over: Partial<Extract<RenderModelStagePath, { status: 'ready' }>> = {}): RenderModelStagePath => ({
  status: 'ready',
  label: 'Stage',
  steps: [
    { key: 'new', label: 'New', status: 'complete' },
    { key: 'open', label: 'Open', status: 'current' },
    { key: 'won', label: 'Won', status: 'upcoming' },
  ],
  currentIndex: 1,
  selected: null,
  editable: true,
  busy: false,
  moveLabel: null,
  guidance: null,
  errors: null,
  announcement: null,
  stepOf: 'Open · Step 2 of 3',
  statusTexts: { complete: 'completed', current: 'current', upcoming: 'not started', terminal: 'closed' },
  ...over,
});

beforeEach(() => vi.unstubAllGlobals());
afterEach(() => vi.unstubAllGlobals());

describe('kn.tabs (kn-dev spec p2/44)', () => {
  it('past five tabs at compact the list is a select', () => {
    widthOf(400);
    const props = nodeProps(tabsModel(6));
    renderBlock(<TabsNode {...props} />);
    const select = screen.getByRole('combobox');
    expect(screen.queryByRole('tab')).toBeNull();
    fireEvent.change(select, { target: { value: 't3' } });
    expect(props.dispatch).toHaveBeenCalledWith('select', { key: 't3' });
  });

  it('five tabs at compact, or six at expanded, stay a tab list', () => {
    widthOf(400);
    const { unmount } = renderBlock(<TabsNode {...nodeProps(tabsModel(5))} />);
    expect(screen.getAllByRole('tab')).toHaveLength(5);
    unmount();
    widthOf(900);
    renderBlock(<TabsNode {...nodeProps(tabsModel(6))} />);
    expect(screen.getAllByRole('tab')).toHaveLength(6);
    expect(screen.queryByRole('combobox')).toBeNull();
  });
});

describe('kn.stage-path (kn-dev spec p2/44)', () => {
  it('422 errors show under the path', () => {
    renderBlock(<StagePathNode {...nodeProps(stageModel({ errors: ['Stage needs an owner'] }))} />);
    expect(within(screen.getByTestId('kn-stage-path')).getByText('Stage needs an owner')).toBeTruthy();
  });

  it('a step click chooses it and the move button moves', () => {
    const props = nodeProps(stageModel({ selected: 'won', moveLabel: 'Move to Won' }));
    renderBlock(<StagePathNode {...props} />);
    const won = screen.getAllByTestId('kn-stage-path-step').find((step) => step.dataset.key === 'won');
    fireEvent.click(won as HTMLElement);
    expect(props.dispatch).toHaveBeenCalledWith('choose', { key: 'won' });
    fireEvent.click(screen.getByTestId('kn-stage-path-move'));
    expect(props.dispatch).toHaveBeenCalledWith('move');
  });

  it('the current step has aria-current and its status as text', () => {
    renderBlock(<StagePathNode {...nodeProps(stageModel())} />);
    const current = screen.getAllByRole('listitem').find((item) => item.getAttribute('aria-current') === 'step');
    expect(current?.textContent).toContain('current');
  });

  it('compact shows the current step and a list to choose from', () => {
    widthOf(400);
    renderBlock(<StagePathNode {...nodeProps(stageModel())} />);
    expect(screen.getByText('Open · Step 2 of 3')).toBeTruthy();
    expect(screen.queryAllByTestId('kn-stage-path-step')).toHaveLength(0);
    fireEvent.click(screen.getByRole('button', { expanded: false }));
    expect(screen.getAllByTestId('kn-stage-path-step')).toHaveLength(3);
  });

  it('a failed read shows the error with a retry', () => {
    const props = nodeProps<RenderModelStagePath>({
      status: 'error',
      label: 'Stage',
      errorText: 'The stages could not be read',
      retryLabel: 'Retry',
    });
    renderBlock(<StagePathNode {...props} />);
    expect(screen.getByTestId('kn-stage-path-error')).toBeTruthy();
  });
});
