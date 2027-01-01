/** The data sets of a report (kn-dev spec p11/04 R17). */
import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { fakePort, START } from '../testing/reportBuilder.ts';
import { renderPart } from '../testing/reportScreen.tsx';
import { DatasetMenu } from './DatasetMenu.tsx';
import type { Report } from './types.ts';

async function pick(name: string): Promise<void> {
  const user = userEvent.setup();
  await user.click(screen.getByRole('button', { name: 'Actions of this data set' }));
  await user.click(await screen.findByRole('menuitem', { name }));
}

describe('the data sets', () => {
  it('are copied, shown and removed, and the last one stays', async () => {
    const { store } = await renderPart(<DatasetMenu port={fakePort()} />);
    await pick('Copy it');
    expect(store.report?.datasets.map(({ title }) => title)).toEqual(['Orders', 'Orders (copy)']);
    expect(store.state.dataset).toBe(store.report?.datasets[1]?.key);
    await pick('Remove it');
    expect(store.report?.datasets).toHaveLength(1);
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Actions of this data set' }));
    expect(await screen.findByRole('menuitem', { name: 'Remove it' })).toHaveAttribute('aria-disabled', 'true');
  });

  it('are added from what there is', async () => {
    const { store } = await renderPart(<DatasetMenu port={fakePort()} />);
    await pick('Add a data set');
    await act(async () => {
      fireEvent.click((await screen.findAllByTestId('kn-report-builder-source'))[0] as HTMLElement);
    });
    await waitFor(() => expect(store.report?.datasets).toHaveLength(2));
  });

  it('become a list only after saying what is lost', async () => {
    const { store } = await renderPart(<DatasetMenu port={fakePort()} />);
    fireEvent.change(screen.getByTestId('kn-report-builder-kind'), { target: { value: 'records' } });
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('Rows, Columns, Values');
    expect(store.report).toEqual(START);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Switch' }));
    });
    expect(store.dataset).toMatchObject({ kind: 'records', filter: { all: [{ field: 'placedAt' }] } });
  });

  it('say what combining needs', async () => {
    const { store } = await renderPart(<DatasetMenu port={fakePort()} />);
    await pick('Combine data sets');
    expect(store.state.notice?.text).toBe('Combining needs two data sets that have rows and no columns.');
  });

  it('are combined on the rows that match', async () => {
    const plain = { ...START, datasets: [{ ...START.datasets[0], columns: undefined }] } as unknown as Report;
    const { store, pass } = await renderPart(<DatasetMenu port={fakePort()} />, plain);
    await pick('Copy it');
    await pass(400);
    await pick('Combine data sets');
    fireEvent.click(await screen.findByTestId('kn-report-builder-combine-create'));
    expect(store.report?.datasets[2]).toMatchObject({ kind: 'blend', on: [['region', 'region']] });
    expect(store.dataset).toMatchObject({ kind: 'blend' });
  });
});
