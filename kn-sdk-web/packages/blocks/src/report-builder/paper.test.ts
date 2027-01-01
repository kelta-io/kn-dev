import { describe, expect, it, vi } from 'vitest';
import { checkedOf, FakeTimers, START, settle } from '../testing/reportBuilder.ts';
import { blocksOf, fitted, setLayout } from './layout.ts';
import { changeDataset } from './model.ts';
import { breakBefore, firstOf, PAPER_AFTER_MS, Paper, type PaperPort, setPaper, startsPage } from './paper.ts';
import type { Report } from './types.ts';

const pagesOf =
  (count: number): PaperPort['paper'] =>
  async (_, pages) => ({
    pageCount: count,
    maxPages: 100,
    pages: pages
      .filter((number) => number <= count)
      .map((number) => ({ number, width: 595, height: 842, image: 'data:image/png;base64,AAAA' })),
  });

function open(answer = pagesOf(7)) {
  const timers = new FakeTimers();
  const draw = vi.fn<PaperPort['paper']>(answer);
  const paper = new Paper({ paper: draw }, timers, () => undefined);
  return { timers, draw, paper };
}

const titled = (title: string): { title: string; definition: Report } => ({
  title: 'Orders',
  definition: changeDataset(START, 'orders', { title }),
});
const numbers = (paper: Paper) => paper.state.shown?.pages.map(({ number }) => number);

describe('how a report is printed (R1)', () => {
  it('holds only what was chosen', () => {
    const wide = setPaper(START, { orientation: 'landscape' });
    expect(wide.paper).toEqual({ orientation: 'landscape' });
    expect(setPaper(wide, { orientation: undefined })).toEqual(START);
    expect(setPaper(START, { size: undefined })).toBe(START);
  });

  it('starts a page with a block, and forgets it with the block', () => {
    const report = setLayout(START, blocksOf(START, checkedOf(START)));
    const [first] = report.layout?.nodes ?? [];
    const id = first?.id as string;
    const broken = breakBefore(report, id, true);
    expect(startsPage(broken, id)).toBe(true);
    expect(startsPage(fitted(broken), id)).toBe(true);
    expect(breakBefore(broken, id, false).paper).toBeUndefined();
    expect(fitted(setLayout(broken, [])).paper).toBeUndefined();
    expect(fitted(setLayout(broken, null)).paper).toBeUndefined();
  });
});

describe('the pages (R28)', () => {
  it('are drawn at once when the tab opens, and 600 ms after the last change', async () => {
    const { timers, draw, paper } = open();
    paper.want(titled('a'), true);
    await settle();
    expect(draw.mock.calls[0]?.[1]).toEqual([1, 2, 3]);
    expect(paper.state).toMatchObject({ current: true, drawing: false });
    paper.want(titled('a'), true);
    paper.want(titled('b'), true);
    await timers.pass(PAPER_AFTER_MS - 1);
    paper.want(titled('c'), true);
    await timers.pass(PAPER_AFTER_MS - 1);
    expect(draw).toHaveBeenCalledTimes(1);
    expect(paper.state).toMatchObject({ current: false, drawing: true });
    expect(numbers(paper)).toEqual([1, 2, 3]);
    await timers.pass(1);
    expect(draw).toHaveBeenCalledTimes(2);
    expect(draw.mock.calls[1]?.[0]).toEqual(titled('c'));
  });

  it('wait for the check, and a change stops those on their way', async () => {
    const { timers, draw, paper } = open(() => new Promise(() => undefined));
    paper.want(titled('a'), false);
    await settle();
    expect(draw).not.toHaveBeenCalled();
    paper.want(titled('a'), true);
    expect(draw).toHaveBeenCalledTimes(1);
    paper.want(titled('b'), true);
    expect(draw.mock.calls[0]?.[2].aborted).toBe(true);
    await timers.pass(PAPER_AFTER_MS);
    paper.want(null, true);
    expect(draw.mock.calls[1]?.[2].aborted).toBe(true);
    expect(paper.state.drawing).toBe(false);
  });

  it('are turned three at a time, and go back when the report became shorter', async () => {
    let count = 7;
    const { paper } = open((what, pages, signal) => pagesOf(count)(what, pages, signal));
    paper.want(titled('a'), true);
    await settle();
    paper.turn(7);
    await settle();
    expect(numbers(paper)).toEqual([7]);
    count = 4;
    paper.again();
    await settle();
    expect(numbers(paper)).toEqual([4]);
    expect(firstOf(6)).toBe(4);
  });

  it('say a failure, and come when asked again', async () => {
    const failure = new Error('no');
    const { draw, paper } = open();
    draw.mockRejectedValueOnce(failure);
    paper.want(titled('a'), true);
    await settle();
    expect(paper.state).toMatchObject({ failure, drawing: false });
    paper.again();
    await settle();
    expect(paper.state).toMatchObject({ failure: null, current: true });
  });
});
