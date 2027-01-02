/**
 * The pictures of pages the server draws (kn-dev spec p8/45 R23), for the report's PDF tab and the
 * PDF and form templates' previews: turned a few at a time, faded while the next are made.
 */
import { Button, cn, Icon, LiveRegion, Skeleton, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { type PagePicture, PagePictures, type Pictures, type PicturesState, pngUri } from './pages.ts';
import { canonical } from './session.ts';

export interface DrawnPages<A extends Pictures> {
  readonly state: PicturesState<A>;
  readonly turn: (first: number) => void;
  readonly again: () => void;
}

const TIMERS = {
  set: (run: () => void, ms: number): unknown => setTimeout(run, ms),
  clear: (handle: unknown): void => clearTimeout(handle as number),
};

/** The pictures of `what`, for a screen that holds no store of its own; `null` draws nothing. */
export function usePagePictures<W, A extends Pictures>({
  what,
  draw,
  atOnce,
  numbers = null,
  when = 'pause',
}: {
  readonly what: W | null;
  readonly draw: (what: W, pages: readonly number[], signal: AbortSignal) => Promise<A>;
  /** The pages one request draws. */
  readonly atOnce: number;
  /** The pages to turn through; all of them by default. */
  readonly numbers?: readonly number[] | null;
  readonly when?: 'open' | 'pause' | 'asked';
}): DrawnPages<A> {
  const latest = useRef(draw);
  latest.current = draw;
  const [, changed] = useState(0);
  const [pages] = useState(
    () =>
      new PagePictures<W, A>({
        draw: (...wanted) => latest.current(...wanted),
        timers: TIMERS,
        changed: () => changed((count) => count + 1),
        atOnce,
        when,
      }),
  );
  const key = canonical([what, numbers]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `key` stands for the content of both.
  useEffect(() => pages.want(what, true, numbers), [pages, key]);
  useEffect(() => () => pages.close(), [pages]);
  return { state: pages.state, turn: (first) => pages.turn(first), again: () => pages.again() };
}

/** One picture, or nothing when it is not a PNG of the renderer's. */
export function PageImage({
  page,
  testId,
  className = 'h-auto w-full bg-white shadow-e2',
}: {
  readonly page: PagePicture;
  readonly testId: string;
  readonly className?: string;
}): ReactNode {
  const t = useT();
  const uri = pngUri(page.image);
  return uri === undefined ? null : (
    <img
      src={uri}
      width={page.width}
      height={page.height}
      alt={t('blocks.pages.page', { number: page.number })}
      className={className}
      draggable={false}
      data-testid={testId}
    />
  );
}

export interface PagePreviewProps<A extends Pictures> extends DrawnPages<A> {
  readonly atOnce: number;
  readonly numbers?: readonly number[] | null;
  /** The start of each part's test id: `<testIds>-pages`, `-page`, `-back`, `-next`, `-where`, `-again`. */
  readonly testIds: string;
  /** What to say of a failure; the default says only that there is one. */
  readonly wordsOf?: (failure: unknown) => string | undefined;
  /** What the screen says of the answer, above the pictures. */
  readonly children?: ReactNode;
}

export function PagePreview<A extends Pictures>({
  state,
  turn,
  again,
  atOnce,
  numbers = null,
  testIds,
  wordsOf,
  children,
}: PagePreviewProps<A>): ReactNode {
  const t = useT();
  const { shown, first, drawing, current, failure } = state;
  const count = shown === null ? 0 : (numbers?.length ?? shown.pageCount);
  const last = Math.min(first + atOnce - 1, count);
  const turns = count > atOnce;
  const where =
    count === 0 || (numbers !== null && !turns)
      ? ''
      : first === last
        ? t('blocks.pages.one', { number: first, count })
        : t('blocks.pages.some', { first, last, count });
  const say = drawing ? t('blocks.pages.drawing') : where;
  return (
    <div className="flex min-w-0 flex-col gap-3">
      <div className={cn('flex flex-wrap items-center gap-2', say !== '' && 'min-h-8')}>
        {turns ? (
          <>
            <Button
              size="icon"
              variant="ghost"
              testId={`${testIds}-back`}
              aria-label={t('blocks.pages.back')}
              disabled={first <= 1}
              onClick={() => turn(Math.max(1, first - atOnce))}
            >
              <Icon name="chevron-left" />
            </Button>
            <Button
              size="icon"
              variant="ghost"
              testId={`${testIds}-next`}
              aria-label={t('blocks.pages.next')}
              disabled={last >= count}
              onClick={() => turn(first + atOnce)}
            >
              <Icon name="chevron-right" />
            </Button>
          </>
        ) : null}
        <span data-testid={`${testIds}-where`} className="text-muted-fg text-sm">
          {say}
        </span>
        <LiveRegion message={say} />
      </div>
      {children}
      {failure === null ? null : (
        <div role="alert" className="flex flex-wrap items-center gap-3 text-danger text-sm">
          <span>{wordsOf?.(failure) ?? t('blocks.pages.failed')}</span>
          <Button size="sm" variant="secondary" testId={`${testIds}-again`} onClick={again}>
            {t('blocks.pages.again')}
          </Button>
        </div>
      )}
      {shown === null ? (
        drawing ? (
          <Skeleton className="h-[40rem] w-full max-w-3xl" />
        ) : null
      ) : (
        <ol
          data-testid={`${testIds}-pages`}
          aria-busy={drawing}
          className={cn(
            'm-0 flex list-none flex-col items-center gap-6 rounded-md bg-muted p-6',
            !current && 'opacity-60',
          )}
        >
          {shown.pages.map((page) => (
            <li key={page.number} className="w-full max-w-3xl">
              <PageImage page={page} testId={`${testIds}-page`} />
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
