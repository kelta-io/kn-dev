/** A block's settings, and the page's when no block is selected (kn-dev spec p11/04 R22, R26, R29). */
import { act, fireEvent, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { renderPart } from '../testing/reportScreen.tsx';
import { BlockInspector } from './BlockInspector.tsx';
import { blockAt } from './layout.ts';
import { choicesOf } from './Start.tsx';
import { ReportStage, type StageWords } from './stage.ts';
import type { Block } from './types.ts';

const words: StageWords = {
  text: (key) => key,
  name: (type) => type,
  newText: () => 'New text',
  newTab: (n) => `Tab ${n}`,
  cannot: (type) => `no ${type}`,
  title: () => 'Orders',
};

/** Opens the settings of one new block of `type`. */
async function settingsOf(type: string): Promise<{ props: () => Block['props'] }> {
  const { store } = await renderPart(<BlockInspector />);
  const made = new ReportStage(store, words).make(type);
  if (made === null) throw new Error(`no ${type}`);
  act(() => {
    store.arrange((blocks) => [made as unknown as Block, ...blocks]);
    store.choose(made.id);
  });
  return { props: () => blockAt(store.blocks, made.id)?.props ?? {} };
}

describe('the settings of a block', () => {
  it('name a figure, and never leave it without a name', async () => {
    const { props } = await settingsOf('kn.stat');
    const title = screen.getByTestId('kn-report-builder-block-title');
    fireEvent.change(title, { target: { value: 'Sold' } });
    expect(props().label).toBe('Sold');
    fireEvent.change(title, { target: { value: '' } });
    expect(props().label).toBe('Sold');
  });

  it('shade a pivot, and take the shade away again', async () => {
    const { props } = await settingsOf('kn.pivot');
    const shading = screen.getByTestId('kn-report-builder-shading');
    fireEvent.change(shading, { target: { value: 'size' } });
    expect(props().shading).toBe('size');
    fireEvent.change(shading, { target: { value: 'none' } });
    expect(props().shading).toBeUndefined();
  });
});

describe('what a report may be about', () => {
  const sources = [
    { name: 'orders', label: 'Orders', metrics: [{ name: 'sold', label: 'Sold', description: 'What was paid' }] },
    { name: 'people', label: 'People', description: 'Who buys', metrics: [] },
  ] as never;

  it('is every collection, then every metric with the collection it is of', () => {
    expect(choicesOf(sources, '').map(({ id }) => id)).toEqual(['orders', 'people', 'orders/sold']);
    expect(choicesOf(sources, '')[2]).toMatchObject({ collection: 'orders', metric: 'sold', of: 'Orders' });
  });

  it('is found by its label or what is said of it, in any case', () => {
    expect(choicesOf(sources, ' PAID ').map(({ id }) => id)).toEqual(['orders/sold']);
    expect(choicesOf(sources, 'buys').map(({ id }) => id)).toEqual(['people']);
    expect(choicesOf(sources, 'zzz')).toEqual([]);
  });
});
