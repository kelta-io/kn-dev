/** The builder's PDF screen (kn-dev spec p11/05 R1, R28). */
import { act, fireEvent, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { PAGES_AFTER_MS } from '../design/pages.ts';
import { fakePort, START } from '../testing/reportBuilder.ts';
import { renderPart } from '../testing/reportScreen.tsx';
import { PdfScreen } from './PdfScreen.tsx';

async function open(change: Parameters<typeof renderPart>[2] = {}) {
  const paper = vi.fn(change.paper ?? fakePort().paper);
  const part = await renderPart(<PdfScreen />, START, { ...change, paper });
  await act(async () => part.store.go('pdf'));
  await part.pass(0);
  return { ...part, paper };
}

describe('the PDF screen', () => {
  it('shows the pages as pictures and turns them', async () => {
    const { paper, pass } = await open();
    const pages = screen.getByTestId('kn-report-builder-pdf-pages');
    expect(within(pages).getAllByRole('img')).toHaveLength(3);
    expect(screen.getByTestId<HTMLButtonElement>('kn-report-builder-pdf-back').disabled).toBe(true);
    fireEvent.click(screen.getByTestId('kn-report-builder-pdf-next'));
    await pass(0);
    fireEvent.click(screen.getByTestId('kn-report-builder-pdf-next'));
    await pass(0);
    expect(paper.mock.calls.at(-1)?.[1]).toEqual([7, 8, 9]);
    expect(within(pages).getAllByRole('img')).toHaveLength(1);
    expect(screen.getByTestId<HTMLButtonElement>('kn-report-builder-pdf-next').disabled).toBe(true);
  });

  it('chooses the paper, which the pages follow', async () => {
    const { store, paper, pass } = await open();
    fireEvent.change(screen.getByTestId('kn-report-builder-pdf-size'), { target: { value: 'A3' } });
    fireEvent.change(screen.getByTestId('kn-report-builder-pdf-orientation'), { target: { value: 'landscape' } });
    expect(store.report?.paper).toEqual({ size: 'A3', orientation: 'landscape' });
    expect(paper).toHaveBeenCalledTimes(1);
    await pass(PAGES_AFTER_MS);
    expect(paper).toHaveBeenCalledTimes(2);
    expect(paper.mock.calls[1]?.[0].definition.paper).toEqual({ size: 'A3', orientation: 'landscape' });
    fireEvent.change(screen.getByTestId('kn-report-builder-pdf-size'), { target: { value: '' } });
    fireEvent.change(screen.getByTestId('kn-report-builder-pdf-orientation'), { target: { value: 'portrait' } });
    expect(store.report?.paper).toBeUndefined();
  });

  it('starts a block on a new page from the outline', async () => {
    const { store } = await open({
      check: async (definition) => {
        const checked = await fakePort().check(definition, new AbortController().signal);
        const [block] = checked.blocks?.orders ?? [];
        return { ...checked, blocks: { orders: [block, { ...block, id: 'second' }] } } as typeof checked;
      },
    });
    const user = userEvent.setup();
    const menus = screen.getAllByRole('button', { name: /outline\.menu|Actions|More/ });
    await user.click(menus.at(-1) as HTMLElement);
    await user.click(screen.getByTestId('kn-report-builder-outline-break'));
    expect(store.report?.paper?.breakBefore).toEqual(['second']);
    expect(store.automatic).toBe(false);
    expect(screen.getAllByTestId('kn-report-builder-break')).toHaveLength(1);
    await user.click(screen.getAllByRole('button', { name: /outline\.menu|Actions|More/ }).at(-1) as HTMLElement);
    await user.click(screen.getByTestId('kn-report-builder-outline-break'));
    expect(store.report?.paper).toBeUndefined();
  });

  it('says when a report has too many pages for a PDF, and when it could not be drawn', async () => {
    const { store, paper, pass } = await open({
      paper: async () => ({ pageCount: 140, maxPages: 100, pages: [] }),
    });
    expect(screen.getByTestId('kn-report-builder-pdf-long')).toBeTruthy();
    paper.mockRejectedValueOnce({ detail: 'Too many at once' });
    act(() => store.drawAgain());
    await pass(0);
    expect(screen.getByRole('alert').textContent).toContain('Too many at once');
    paper.mockImplementation(fakePort().paper);
    fireEvent.click(screen.getByTestId('kn-report-builder-pdf-again'));
    await pass(0);
    expect(screen.queryByRole('alert')).toBeNull();
  });
});
