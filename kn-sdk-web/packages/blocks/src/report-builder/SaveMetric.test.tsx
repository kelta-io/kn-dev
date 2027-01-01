/** "Save as metric" on a value of the builder (kn-dev spec p11/07 R14). */
import { ApiError } from '@kn/sdk';
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { expect, it, vi } from 'vitest';
import { BlocksProvider, useBlocks } from '../context.tsx';
import { checkedOf, ORDERS, START } from '../testing/reportBuilder.ts';
import { renderPart } from '../testing/reportScreen.tsx';
import { Inspector } from './Inspector.tsx';
import type { NewMetric } from './metric-from-value.ts';
import type { BuilderPort } from './port.ts';
import { Shelves } from './Shelves.tsx';
import type { Groups, Report } from './types.ts';

const COUNTED = {
  ...START,
  datasets: [
    {
      ...START.datasets[0],
      filter: {
        all: [
          { field: 'region', op: 'in', value: ['north', 'south'] },
          { field: 'quantity', op: 'gt', value: 2 },
        ],
      },
      values: [{ key: 'orders', fn: 'count', label: 'Big orders' }],
    },
  ],
} as unknown as Report;

const PARTS = (
  <>
    <Shelves />
    <Inspector onCalculate={() => undefined} />
  </>
);

/** The same parts for somebody who may not write the workspace's setup. */
const Without = (): ReactNode => (
  <BlocksProvider {...useBlocks()} permissions={{ systemPermissions: {}, objectPermissions: {}, fieldPermissions: {} }}>
    {PARTS}
  </BlocksProvider>
);

async function open(report: Report = COUNTED, change: Partial<BuilderPort> = {}, ui: ReactNode = PARTS) {
  const createMetric = vi.fn(async (_: NewMetric): Promise<void> => undefined);
  const part = await renderPart(ui, report, { createMetric, ...change });
  act(() => part.store.select({ kind: 'chip', place: { shelf: 'values', index: 0 } }));
  return { ...part, createMetric };
}

const item = (): HTMLElement => screen.getByRole('button', { name: 'Save as metric' });
const dialog = (): Promise<HTMLElement> => screen.findByRole('dialog');
const save = (): void => {
  fireEvent.click(screen.getByTestId('kn-report-builder-metric-save'));
};
const chip = (): HTMLElement =>
  within(screen.getByTestId('kn-report-builder-shelf-values')).getByTestId('kn-report-builder-chip');
const refused = (status: number, ...errors: readonly object[]): ApiError =>
  new ApiError({ kind: 'http', status, errors: errors as never });

it('the dialog says what the metric holds, and saves it under a name from its label', async () => {
  const { createMetric } = await open();
  fireEvent.click(item());
  expect(await dialog()).toHaveAccessibleName('Save as metric');
  const said = screen.getByTestId('kn-report-builder-metric-said');
  expect(said).toHaveTextContent('Number of records');
  expect(said).toHaveTextContent('Region');
  expect(said).toHaveTextContent('North, South');
  expect(said).toHaveTextContent('Quantity');
  expect(said).toHaveTextContent('Placed at');
  expect(screen.getByLabelText(/^Name/)).toHaveValue('big-orders');
  fireEvent.change(screen.getByTestId('kn-report-builder-metric-label'), { target: { value: 'Large orders' } });
  expect(screen.getByLabelText(/^Name/)).toHaveValue('large-orders');
  fireEvent.change(screen.getByLabelText('Description'), { target: { value: ' More than two. ' } });
  save();
  await screen.findByText('Metric saved');
  expect(createMetric).toHaveBeenCalledExactlyOnceWith({
    name: 'large-orders',
    displayName: 'Large orders',
    description: 'More than two.',
    collection: 'orders',
    measure: { kind: 'count' },
    filter: { region: { in: 'north,south' }, quantity: { gt: 2 } },
    timeField: 'placedAt',
    dimensions: [{ field: 'region' }],
    goodDirection: 'up',
    defaultRange: 'this-month',
    active: true,
  });
});

it('the period of a report begun from a source stays in it, and the metric is saved without', async () => {
  const user = userEvent.setup();
  const [orders] = START.datasets;
  const begun = { ...START, datasets: [{ ...orders, values: [{ key: 'n', fn: 'count' }] }] } as unknown as Report;
  const { store, createMetric } = await open(begun);
  await user.click(item());
  await dialog();
  const said = screen.getByTestId('kn-report-builder-metric-said');
  expect(said).toHaveTextContent('Placed atThe period stays in the report: the metric can be read for any period.');
  expect(said).toHaveTextContent('All records');
  await user.click(screen.getByTestId('kn-report-builder-metric-save'));
  await user.click(await screen.findByRole('button', { name: 'Use the metric' }));
  const [[sent] = []] = createMetric.mock.calls;
  expect(sent).toMatchObject({ timeField: 'placedAt' });
  expect(sent).not.toHaveProperty('filter');
  // Only the value changes: what the report shows is still filtered by its period.
  expect(store.dataset).toEqual({ ...begun.datasets[0], values: [{ key: 'n', metric: sent?.name }] });
});

it('only for a holder of CUSTOMIZE_APPLICATION', async () => {
  await open(COUNTED, {}, <Without />);
  expect(screen.getByTestId('kn-report-builder-remove-chip')).toBeInTheDocument();
  expect(screen.queryByTestId('kn-report-builder-save-metric')).toBeNull();
});

it('is off and says why', async () => {
  const first = await open(START);
  expect(item()).toBeDisabled();
  expect(item()).toHaveAccessibleDescription(/can't measure an amount of money/);
  first.unmount();
  const { pass } = await open(COUNTED, {
    check: async (definition) =>
      checkedOf(definition, {
        valid: false,
        problems: [
          { code: 'REPORT_FIELD_UNKNOWN', severity: 'error', pointer: '/datasets/0/values/0/fn', detail: 'Wrong.' },
        ] as never,
      }),
  });
  await pass(1000);
  expect(item()).toBeDisabled();
  expect(item()).toHaveAccessibleDescription('Fix the problems of this data set first.');
});

it('a name that is taken is said at the name, and another one saves', async () => {
  const createMetric = vi
    .fn<(metric: NewMetric) => Promise<void>>()
    .mockRejectedValueOnce(
      refused(409, { code: 'UNIQUE_VIOLATION', detail: 'Taken.', source: { pointer: '/data/attributes/name' } }),
    )
    .mockResolvedValue(undefined);
  await open(COUNTED, { createMetric });
  fireEvent.click(item());
  await dialog();
  save();
  const name = screen.getByTestId('kn-report-builder-metric-name');
  await waitFor(() => expect(name).toHaveAccessibleDescription(/Another metric has this name/));
  expect(name).toBeInvalid();
  fireEvent.change(name, { target: { value: 'Big Orders' } });
  expect(name).toHaveAccessibleDescription(/Use small letters/);
  expect(screen.getByTestId('kn-report-builder-metric-save')).toBeDisabled();
  fireEvent.change(name, { target: { value: 'orders-above-two' } });
  expect(name).toBeValid();
  save();
  await screen.findByText('Metric saved');
  expect(createMetric.mock.calls[1]?.[0].name).toBe('orders-above-two');
});

it("the server's words stand at their field, and the rest below", async () => {
  const createMetric = vi
    .fn<(metric: NewMetric) => Promise<void>>()
    .mockRejectedValueOnce(
      refused(
        422,
        { code: 'VALIDATION', detail: 'Too plain.', source: { pointer: '/data/attributes/displayName' } },
        { code: 'METRIC_INVALID', detail: 'No such field.', source: { pointer: '/data/attributes/measure/field' } },
      ),
    )
    .mockRejectedValueOnce(new ApiError({ kind: 'network' }));
  await open(COUNTED, { createMetric });
  fireEvent.click(item());
  await dialog();
  save();
  await waitFor(() =>
    expect(screen.getByTestId('kn-report-builder-metric-label')).toHaveAccessibleDescription(/Too plain/),
  );
  expect(screen.getByTestId('kn-report-builder-metric-failed')).toHaveTextContent('No such field.');
  save();
  await waitFor(() =>
    expect(screen.getByTestId('kn-report-builder-metric-failed')).toHaveTextContent("The metric wasn't saved."),
  );
});

it('use the metric puts it in place of the value, in one step, and the focus is on the value again', async () => {
  const user = userEvent.setup();
  const added = { name: 'big-orders', label: 'Orders above two', dimensions: [] };
  const saved: NewMetric[] = [];
  const { store } = await open(COUNTED, {
    createMetric: async (metric) => void saved.push(metric),
    card: async () => ({ ...ORDERS, metrics: [...ORDERS.metrics, ...saved.map(() => added)] }),
  });
  const before = store.report;
  await user.click(item());
  await dialog();
  await user.click(screen.getByTestId('kn-report-builder-metric-save'));
  const use = await screen.findByRole('button', { name: 'Use the metric' });
  await waitFor(() => expect(use).toHaveFocus());
  expect(store.report).toBe(before);
  // The card is read again, so the sources list it at once.
  expect(store.catalog()?.card.metrics.at(-1)).toBe(added);
  await user.click(use);
  expect((store.dataset as Groups).values).toEqual([{ key: 'orders', metric: 'big-orders' }]);
  await waitFor(() => expect(chip()).toHaveFocus());
  expect(item()).toBeDisabled();
  expect(item()).toHaveAccessibleDescription('This already comes from a metric.');
  act(() => store.undo());
  expect(store.report).toEqual(before);
});

it('keep as it is leaves the report alone', async () => {
  const user = userEvent.setup();
  const { store } = await open();
  const before = store.report;
  await user.click(item());
  await dialog();
  await user.click(screen.getByTestId('kn-report-builder-metric-save'));
  await user.click(await screen.findByRole('button', { name: 'Keep as it is' }));
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(store.report).toBe(before);
  await waitFor(() => expect(chip()).toHaveFocus());
});
