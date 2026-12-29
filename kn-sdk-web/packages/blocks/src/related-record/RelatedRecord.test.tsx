import { Dialog } from '@kn/ui';
import { act, cleanup, fireEvent, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import type { PeekModel, RelatedRecordModel } from './model.ts';
import { RelatedRecordNode } from './RelatedRecord.tsx';

const PEEK: PeekModel = {
  status: 'ready',
  title: 'Person',
  value: {
    text: 'Ada Lovelace',
    icon: 'user',
    link: { route: 'record', params: { collection: 'people', id: 'p1' } },
  },
  rows: [
    { field: 'email', label: 'Email', value: { text: 'ada@example.test', href: 'mailto:ada@example.test' } },
    { field: 'title', label: 'Title', value: { text: '—', empty: true } },
  ],
  open: { route: 'record', params: { collection: 'people', id: 'p1' } },
};

const node = (
  model: RelatedRecordModel,
  dispatch: (name: string, payload?: unknown) => void,
  field = 'person',
  testId = 'view-node-r',
) => (
  <RelatedRecordNode
    testId={testId}
    nodeId={testId}
    props={{ field }}
    model={model}
    slots={{}}
    slotIds={{}}
    on={{}}
    dispatch={dispatch}
    pending={false}
  />
);

/** A target the page does not hold: the core reads it when `peek` arrives (R14). */
const LOADING: PeekModel = {
  status: 'loading',
  title: 'Person',
  ...(PEEK.value === undefined ? {} : { value: PEEK.value }),
};

const CHIP: RelatedRecordModel = { status: 'ready', variant: 'chip', title: 'Person', peek: PEEK };

const advance = (ms: number) => act(() => vi.advanceTimersByTime(ms));
const hover = (element: Element) => fireEvent.pointerEnter(element, { pointerType: 'mouse' });
const leave = (element: Element) => fireEvent.pointerLeave(element, { pointerType: 'mouse' });

describe('kn.related-record', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('a card draws one field twice, each with its own label (p8/40 R24)', () => {
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});
    const rows = [
      { field: 'region', label: 'Region', value: { text: 'North' } },
      { field: 'region', label: 'Where', value: { text: 'North' } },
      { field: 'formula:2', label: 'Both', value: { text: 'Grace / North' } },
    ];
    renderBlock(node({ ...CHIP, variant: 'card', peek: { ...PEEK, rows } }, vi.fn()));
    const terms = within(screen.getByTestId('related-record-card-rows')).getAllByRole('term');
    expect(terms.map((term) => term.textContent)).toEqual(['Region', 'Where', 'Both']);
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });

  it('a card draws the title, the value with its icon, each row and Open', () => {
    const dispatch = vi.fn();
    renderBlock(node({ ...CHIP, variant: 'card' }, dispatch));
    const card = screen.getByTestId('related-record-card');
    expect(card).toHaveTextContent('Person');
    expect(card).toHaveTextContent('Ada Lovelace');
    expect(card).toHaveTextContent('Email');
    expect(card).toHaveTextContent('ada@example.test');
    expect(card).toHaveTextContent('Title');
    const open = screen.getByRole('link', { name: 'Open' });
    expect(open).toHaveAttribute('href', '/record/people/p1');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(dispatch).not.toHaveBeenCalled();
  });

  it('draws nothing for a hidden field and no record, and a skeleton while it loads', () => {
    const dispatch = vi.fn();
    for (const status of ['hidden', 'noRecord'] as const) {
      renderBlock(node({ status }, dispatch));
      expect(screen.queryByTestId('related-record')).toBeNull();
      expect(screen.queryByTestId('related-record-loading')).toBeNull();
      cleanup();
    }
    renderBlock(node({ status: 'loading' }, dispatch));
    expect(screen.getByTestId('related-record-loading')).toBeInTheDocument();
  });

  it('unavailable and empty states draw their text and no link', () => {
    const dispatch = vi.fn();
    const unavailable: PeekModel = {
      status: 'unavailable',
      title: 'Person',
      value: { text: '', unavailable: 'Record unavailable' },
    };
    renderBlock(node({ ...CHIP, variant: 'card', peek: unavailable }, dispatch));
    expect(screen.getByTestId('related-record-card')).toHaveTextContent('Record unavailable');
    expect(screen.queryByRole('link')).toBeNull();
    cleanup();
    renderBlock(node({ ...CHIP, variant: 'card', peek: { status: 'empty', title: 'Person' } }, dispatch));
    expect(screen.getByTestId('related-record-card')).toHaveTextContent('None');
    expect(screen.queryByRole('link')).toBeNull();
    cleanup();
    // A chip with nothing to peek is the plain state: no popover, ever.
    renderBlock(node({ ...CHIP, peek: { status: 'empty', title: 'Person' } }, dispatch));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByTestId('related-record-chip')).toBeNull();
  });

  it('hover delay, focus opens, escape, one open, tap follows link', async () => {
    const dispatch = vi.fn();
    const { navigate } = renderBlock(node(CHIP, dispatch));
    const link = screen.getByRole('link', { name: /Ada Lovelace/ });

    // Hover opens after 400 ms, not before; the core is asked for the read once.
    hover(screen.getByTestId('related-record-chip'));
    advance(399);
    expect(screen.queryByRole('dialog')).toBeNull();
    advance(1);
    const dialog = screen.getByRole('dialog', { name: 'Ada Lovelace' });
    expect(dialog).toHaveTextContent('ada@example.test');
    // The page holds the record: nothing to ask the core for.
    expect(dispatch).not.toHaveBeenCalled();
    expect(link).toHaveAttribute('aria-describedby', dialog.id);

    // It stays while the pointer is over the card, and closes 150 ms after both have left.
    leave(screen.getByTestId('related-record-chip'));
    hover(dialog);
    advance(500);
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    leave(dialog);
    advance(149);
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    advance(1);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(dispatch).not.toHaveBeenCalled();
    expect(link).not.toHaveAttribute('aria-describedby');

    // Focus opens at once; Escape closes it and focus stays on the chip.
    dispatch.mockClear();
    act(() => link.focus());
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    fireEvent.keyDown(link, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(link).toHaveFocus();

    // A tap with no hover opens nothing, and a click follows the link.
    fireEvent.pointerEnter(screen.getByTestId('related-record-chip'), { pointerType: 'touch' });
    advance(1000);
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.click(link);
    expect(navigate).toHaveBeenCalledWith('record', { collection: 'people', id: 'p1' });
  });

  it('a loading peek asks the core for the read on open and cancels it on close', () => {
    const dispatch = vi.fn();
    renderBlock(node({ ...CHIP, peek: LOADING }, dispatch));
    const chip = screen.getByTestId('related-record-chip');
    hover(chip);
    advance(399);
    expect(dispatch).not.toHaveBeenCalled();
    advance(1);
    expect(dispatch.mock.calls).toEqual([['peek', { field: 'person' }]]);
    expect(screen.getByTestId('related-record-card-loading')).toBeInTheDocument();
    leave(chip);
    advance(150);
    expect(dispatch.mock.calls).toEqual([
      ['peek', { field: 'person' }],
      ['peekClose', { field: 'person' }],
    ]);
  });

  it('Tab from the chip reaches the card and Shift+Tab returns', () => {
    renderBlock(node(CHIP, vi.fn()));
    const link = screen.getByRole('link', { name: /Ada Lovelace/ });
    act(() => link.focus());
    const dialog = screen.getByRole('dialog');
    fireEvent.keyDown(link, { key: 'Tab' });
    const first = within(dialog).getAllByRole('link')[0] as HTMLElement;
    expect(first).toHaveFocus();
    advance(1000);
    // Focus inside the card holds it open.
    expect(dialog).toBeInTheDocument();
    fireEvent.keyDown(first, { key: 'Tab', shiftKey: true });
    expect(link).toHaveFocus();
  });

  it('only one peek is open: opening a second closes the first', () => {
    const first = vi.fn();
    const second = vi.fn();
    renderBlock(
      <>
        {node({ ...CHIP, peek: LOADING }, first, 'person', 'view-node-a')}
        {node({ ...CHIP, peek: { ...LOADING, title: 'Owner' } }, second, 'owner', 'view-node-b')}
      </>,
    );
    const [one, two] = screen.getAllByTestId('related-record-chip');
    hover(one as Element);
    advance(400);
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
    hover(two as Element);
    advance(400);
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
    expect(first).toHaveBeenLastCalledWith('peekClose', { field: 'person' });
    expect(second).toHaveBeenCalledWith('peek', { field: 'owner' });
  });

  it('a loading peek shows a skeleton and Escape closes before a drawer under it', () => {
    const onDrawer = vi.fn();
    const dispatch = vi.fn();
    renderBlock(
      <Dialog open presentation="drawer" title="Order 1" onOpenChange={onDrawer}>
        {node({ ...CHIP, peek: LOADING }, dispatch)}
      </Dialog>,
    );
    const link = screen.getByRole('link', { name: /Ada Lovelace/ });
    act(() => link.focus());
    expect(screen.getByRole('dialog', { name: 'Ada Lovelace' })).toBeInTheDocument();
    expect(screen.getByTestId('related-record-card-loading')).toBeInTheDocument();
    fireEvent.keyDown(link, { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: 'Ada Lovelace' })).toBeNull();
    expect(onDrawer).not.toHaveBeenCalled();
    // With nothing of the peek open, the next Escape is the drawer's.
    fireEvent.keyDown(link, { key: 'Escape' });
    expect(onDrawer).toHaveBeenCalledWith(false);
  });
});
