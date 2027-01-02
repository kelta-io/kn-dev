import { act, fireEvent, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { FakeTimers, settle } from '../testing/reportBuilder.ts';
import { PagePreview, usePagePictures } from './PagePreview.tsx';
import { firstOf, PAGES_AFTER_MS, PagePictures, type Pictures, type PicturesOptions, pngUri } from './pages.ts';

type Draw = PicturesOptions<string, Pictures>['draw'];
const PNG = 'data:image/png;base64,AAAA';

const pagesOf =
  (count: number, image = PNG): Draw =>
  async (_, pages) => ({
    pageCount: count,
    pages: pages.filter((number) => number <= count).map((number) => ({ number, width: 595, height: 842, image })),
  });

function open(answer: Draw = pagesOf(7), when: 'open' | 'pause' | 'asked' = 'pause') {
  const timers = new FakeTimers();
  const draw = vi.fn<Draw>(answer);
  const pages = new PagePictures<string>({ draw, timers, changed: () => undefined, atOnce: 3, when });
  return { timers, draw, pages };
}
const numbers = (pages: PagePictures<string>) => pages.state.shown?.pages.map(({ number }) => number);

describe('the pictures of pages (p8/45 R23)', () => {
  it('come 600 ms after the last change, in order, the last ones staying until then', async () => {
    const { timers, draw, pages } = open(pagesOf(7), 'open');
    pages.want('a');
    await settle();
    expect(draw.mock.calls[0]?.[1]).toEqual([1, 2, 3]);
    expect(pages.state).toMatchObject({ current: true, drawing: false });
    pages.want('a');
    pages.want('b');
    await timers.pass(PAGES_AFTER_MS - 1);
    pages.want('c');
    await timers.pass(PAGES_AFTER_MS - 1);
    expect(draw).toHaveBeenCalledTimes(1);
    expect(pages.state).toMatchObject({ current: false, drawing: true });
    expect(numbers(pages)).toEqual([1, 2, 3]);
    await timers.pass(1);
    expect(draw.mock.calls.map(([what]) => what)).toEqual(['a', 'c']);
  });

  it('wait for a pause from the start unless told otherwise', async () => {
    const { timers, draw, pages } = open();
    pages.want('a');
    await settle();
    expect(draw).not.toHaveBeenCalled();
    await timers.pass(PAGES_AFTER_MS);
    expect(draw).toHaveBeenCalledTimes(1);
  });

  it('wait until the thing is ready, and a change aborts the request on its way', async () => {
    const answers: ((value: Pictures) => void)[] = [];
    const { timers, draw, pages } = open(() => new Promise((resolve) => answers.push(resolve)), 'open');
    pages.want('a', false);
    await settle();
    expect(draw).not.toHaveBeenCalled();
    pages.want('a', true);
    pages.want('b', true);
    expect(draw.mock.calls[0]?.[2].aborted).toBe(true);
    await timers.pass(PAGES_AFTER_MS);
    answers[1]?.({ pageCount: 2, pages: [] });
    await settle();
    // The older answer arriving late changes nothing.
    answers[0]?.({ pageCount: 9, pages: [] });
    await settle();
    expect(pages.state.shown?.pageCount).toBe(2);
    pages.want('c', true);
    await timers.pass(PAGES_AFTER_MS);
    pages.want(null);
    expect(draw.mock.calls[2]?.[2].aborted).toBe(true);
    expect(pages.state.drawing).toBe(false);
  });

  it('are turned a few at a time, and go back when there are fewer', async () => {
    let count = 7;
    const { pages } = open((...asked) => pagesOf(count)(...asked), 'open');
    pages.want('a');
    await settle();
    pages.turn(7);
    await settle();
    expect(numbers(pages)).toEqual([7]);
    count = 4;
    pages.again();
    await settle();
    expect(numbers(pages)).toEqual([4]);
    expect(firstOf(6, 3)).toBe(4);
  });

  it('are drawn only when asked for, of the pages named, and then are no longer current', async () => {
    const { timers, draw, pages } = open(pagesOf(9), 'asked');
    pages.want('a', true, [2, 5, 6, 9]);
    await timers.pass(PAGES_AFTER_MS);
    expect(draw).not.toHaveBeenCalled();
    pages.again();
    await settle();
    expect(numbers(pages)).toEqual([2, 5, 6]);
    pages.turn(4);
    await settle();
    expect(numbers(pages)).toEqual([9]);
    expect(pages.state.current).toBe(true);
    pages.want('b', true, [2]);
    expect(pages.state).toMatchObject({ current: false, drawing: false });
    pages.again();
    await settle();
    expect(numbers(pages)).toEqual([2]);
  });

  it('say a failure, and come when asked again', async () => {
    const failure = new Error('no');
    const { draw, pages } = open(pagesOf(1), 'open');
    draw.mockRejectedValueOnce(failure);
    pages.want('a');
    await settle();
    expect(pages.state).toMatchObject({ failure, drawing: false });
    pages.again();
    await settle();
    expect(pages.state).toMatchObject({ failure: null, current: true });
  });

  it('are a PNG data URI or nothing', () => {
    expect(pngUri(PNG)).toBe(PNG);
    for (const other of [
      'https://example.test/a.png',
      'data:image/svg+xml;base64,AAAA',
      'data:text/html;base64,AAAA',
      `${PNG}" onload="x`,
      '',
    ])
      expect(pngUri(other)).toBeUndefined();
  });
});

function Screen({ what, draw }: { readonly what: string; readonly draw: Draw }) {
  const drawn = usePagePictures({ what, draw, atOnce: 1 });
  return <PagePreview {...drawn} atOnce={1} testIds="p" wordsOf={(failure) => (failure as Error).message} />;
}

describe('the preview on the screen', () => {
  afterEach(() => vi.useRealTimers());
  const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

  it('shows the pictures, turns them and says where the reader is', async () => {
    vi.useFakeTimers();
    renderBlock(<Screen what="a" draw={pagesOf(2)} />);
    await pass(PAGES_AFTER_MS);
    expect(screen.getByTestId('p-page')).toHaveAttribute('src', PNG);
    expect(screen.getByTestId('p-where')).toHaveTextContent('Page 1 of 2');
    expect(screen.getByTestId('p-back')).toBeDisabled();
    fireEvent.click(screen.getByTestId('p-next'));
    await pass(0);
    expect(screen.getByRole('img', { name: 'Page 2' })).toBeVisible();
    expect(screen.getByTestId('p-next')).toBeDisabled();
  });

  it('shows no picture whose address is not a PNG data URI', async () => {
    vi.useFakeTimers();
    renderBlock(<Screen what="a" draw={pagesOf(1, 'https://example.test/a.png')} />);
    await pass(PAGES_AFTER_MS);
    expect(screen.getByTestId('p-pages')).toBeInTheDocument();
    expect(screen.queryByRole('img')).toBeNull();
  });

  it('says why there are none, and asks again', async () => {
    vi.useFakeTimers();
    const draw = vi.fn<Draw>(pagesOf(1)).mockRejectedValueOnce(new Error('Too many at once'));
    renderBlock(<Screen what="a" draw={draw} />);
    await pass(PAGES_AFTER_MS);
    expect(screen.getByRole('alert')).toHaveTextContent('Too many at once');
    fireEvent.click(screen.getByTestId('p-again'));
    await pass(0);
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByTestId('p-page')).toBeVisible();
  });
});
