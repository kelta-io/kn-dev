/** The settings of what is selected (kn-dev spec p11/04 R13, R14, R16). */
import { act, fireEvent, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderPart } from '../testing/reportScreen.tsx';
import { edgesOf, Inspector } from './Inspector.tsx';
import type { ChipPlace } from './model.ts';
import type { BuilderStore } from './store.ts';
import type { Condition, Groups } from './types.ts';

const groups = (store: BuilderStore): Groups => store.dataset as Groups;
const choose = (testId: string, value: string): void => {
  fireEvent.change(screen.getByTestId(testId), { target: { value } });
};
const tick = (testId: string): void => {
  fireEvent.click(screen.getByTestId(testId));
};

async function open(shelf: ChipPlace['shelf'], index = 0) {
  const onCalculate = vi.fn();
  const part = await renderPart(<Inspector onCalculate={onCalculate} />);
  act(() => part.store.select({ kind: 'chip', place: { shelf, index } }));
  return { ...part, onCalculate };
}

describe("a value's settings", () => {
  it('set its function, its label and its order, one step each', async () => {
    const { store } = await open('values');
    choose('kn-report-builder-function', 'avg');
    expect(groups(store).values[0]).toMatchObject({ fn: 'avg' });
    choose('kn-report-builder-label', 'Mean');
    expect(groups(store).values[0]).toMatchObject({ label: 'Mean' });
    choose('kn-report-builder-order', 'desc');
    expect(groups(store).sort).toEqual([{ by: 'amount', dir: 'desc' }]);
    act(() => store.undo());
    expect(groups(store).sort).toBeUndefined();
    expect(groups(store).values[0]).toMatchObject({ label: 'Mean' });
  });

  it('a percentile begins at 90 and takes 1 to 99', async () => {
    const { store } = await open('values');
    choose('kn-report-builder-function', 'percentile');
    expect(groups(store).values[0]).toMatchObject({ fn: 'percentile', p: 90 });
    const p = screen.getByLabelText('Percentile', { selector: 'input' });
    fireEvent.change(p, { target: { value: '120' } });
    expect(groups(store).values[0]).toMatchObject({ p: 90 });
    fireEvent.change(p, { target: { value: '95' } });
    expect(groups(store).values[0]).toMatchObject({ p: 95 });
  });

  it('also show adds a value beside it, and unchecking says what goes', async () => {
    const { store } = await open('values');
    tick('kn-report-builder-also-shareOfTotal');
    expect(groups(store).values).toHaveLength(2);
    expect(groups(store).values[0]).toMatchObject({ key: 'amount' });
    tick('kn-report-builder-also-shareOfTotal');
    expect(groups(store).values).toHaveLength(1);
    expect(store.state.said.text).toContain('removed');
  });

  it('takes conditions of its own', async () => {
    const { store } = await open('values');
    fireEvent.click(screen.getByText('Count only some records'));
    const own = within(screen.getByTestId('kn-report-builder-own-filter'));
    fireEvent.click(own.getByRole('combobox'));
    fireEvent.click(await screen.findByRole('option', { name: 'Paid' }));
    expect(groups(store).values[0]).toMatchObject({ filter: { all: [{ field: 'paid', op: 'eq', value: true }] } });
    expect(groups(store).filter).toEqual({
      all: [{ field: 'placedAt', op: 'within', value: { preset: 'this-year' } }],
    });
  });
});

describe("a key's settings", () => {
  it('cut a date by a step', async () => {
    const { store } = await open('columns');
    choose('kn-report-builder-step', 'quarter');
    expect(groups(store).columns?.[0]).toMatchObject({ bucket: 'quarter' });
    choose('kn-report-builder-step', 'every');
    expect(groups(store).columns?.[0]).not.toHaveProperty('bucket');
  });

  it('keep the first rows, and put the rest in Other', async () => {
    const { store } = await open('rows');
    choose('kn-report-builder-keep', '10');
    expect(groups(store).limit).toEqual({ rows: 10 });
    tick('kn-report-builder-other');
    expect(groups(store).limit).toEqual({ rows: 10, other: true });
    choose('kn-report-builder-keep', 'own');
    choose('kn-report-builder-keep-number', '');
    expect(groups(store).limit).toEqual({ rows: 10, other: true });
    choose('kn-report-builder-keep-number', '12');
    expect(groups(store).limit).toEqual({ rows: 12, other: true });
    choose('kn-report-builder-keep', '');
    expect(groups(store).limit).toBeUndefined();
  });

  it('reads edges as people write them', () => {
    expect(edgesOf('100, 500;1000')).toEqual([100, 500, 1000]);
    expect(edgesOf('-5 0')).toEqual([-5, 0]);
    expect(edgesOf('')).toEqual([]);
    expect(edgesOf('5, 1')).toBeNull();
    expect(edgesOf('ten')).toBeNull();
  });
});

describe('the data set', () => {
  it('has its totals when nothing is selected', async () => {
    const { store } = await renderPart(<Inspector onCalculate={() => undefined} />);
    tick('kn-report-builder-total-rows');
    expect(groups(store).totals).toEqual(['columns']);
  });
});

describe('the filters', () => {
  const conditionOf = (store: BuilderStore, at: number): Condition =>
    (groups(store).filter as unknown as { all: Condition[] }).all[at] as Condition;

  async function filters() {
    const part = await renderPart(<Inspector onCalculate={() => undefined} />);
    act(() => part.store.select({ kind: 'filters' }));
    return part;
  }
  const add = async (name: string): Promise<void> => {
    fireEvent.click(screen.getByRole('combobox', { name: 'Add a condition' }));
    fireEvent.click(await screen.findByRole('option', { name }));
  };

  it('write a day that moves with today, before it too', async () => {
    const { store } = await filters();
    choose('kn-report-builder-operator', 'gte');
    expect(conditionOf(store, 0)).toMatchObject({ op: 'gte', value: { $today: 'P0D' } });
    const days = screen.getByTestId('kn-report-builder-value');
    fireEvent.change(days, { target: { value: '' } });
    expect(conditionOf(store, 0).value).toEqual({ $today: 'P0D' });
    fireEvent.change(days, { target: { value: '-7' } });
    expect(conditionOf(store, 0).value).toEqual({ $today: '-P7D' });
  });

  it('join conditions by all or any, in groups', async () => {
    const { store } = await filters();
    await add('Region');
    choose('kn-report-builder-filter-mode', 'any');
    expect(groups(store).filter).toHaveProperty('any');
    fireEvent.click(screen.getByTestId('kn-report-builder-filter-add-group'));
    expect(screen.getAllByTestId('kn-report-builder-condition')).toHaveLength(3);
  });

  it('ask the reader, who finds the present value, and stop asking', async () => {
    const { store } = await filters();
    fireEvent.click(screen.getByTestId('kn-report-builder-ask-reader'));
    expect(store.report?.parameters).toHaveLength(1);
    expect(store.report?.parameters?.[0]).toMatchObject({ type: 'dateRange', default: { preset: 'this-year' } });
    expect(screen.getByTestId('kn-report-builder-controls')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('kn-report-builder-ask-reader'));
    expect(store.report?.parameters ?? []).toHaveLength(0);
    expect(conditionOf(store, 0).value).toEqual({ preset: 'this-year' });
  });
});
