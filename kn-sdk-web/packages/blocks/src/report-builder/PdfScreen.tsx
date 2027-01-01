/** The report as it is printed (kn-dev spec p11/05 R28): its pages as pictures, and how they are made. */
import { Button, cn, Field, Icon, LiveRegion, NativeSelect, Skeleton } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { useBuilder, useBuilderT } from './context.tsx';
import { Outline, useStage } from './Outline.tsx';
import { ORIENTATIONS, PAGES_AT_ONCE, PAPER_SIZES, setPaper } from './paper.ts';
import { Problems, wordsOfFailure } from './Result.tsx';

export function PdfScreen(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const stage = useStage();
  const id = useId();
  const paper = store.report?.paper;
  return (
    <div data-testid="kn-report-builder-pdf-screen" className="flex min-h-0 items-start gap-4">
      <div className="flex w-60 shrink-0 flex-col gap-4">
        <Field id={`${id}-size`} label={t('blocks.reportBuilder.pdf.size')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="kn-report-builder-pdf-size"
              value={paper?.size ?? ''}
              onChange={({ target }) =>
                store.edit((report) => setPaper(report, { size: target.value === '' ? undefined : target.value }))
              }
            >
              <option value="">{t('blocks.reportBuilder.pdf.workspaceSize')}</option>
              {PAPER_SIZES.map((size) => (
                <option key={size} value={size}>
                  {t(`blocks.reportBuilder.pdf.size.${size}`)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id={`${id}-orientation`} label={t('blocks.reportBuilder.pdf.orientation')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="kn-report-builder-pdf-orientation"
              value={paper?.orientation ?? 'portrait'}
              onChange={({ target }) =>
                store.edit((report) =>
                  setPaper(report, { orientation: target.value === 'portrait' ? undefined : target.value }),
                )
              }
            >
              {ORIENTATIONS.map((one) => (
                <option key={one} value={one}>
                  {t(`blocks.reportBuilder.pdf.${one}`)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Outline stage={stage} />
        <p className="m-0 text-muted-fg text-xs">{t('blocks.reportBuilder.pdf.breakHint')}</p>
      </div>
      <div className="flex min-w-0 flex-1 flex-col gap-3">
        <Problems />
        <Pages />
      </div>
    </div>
  );
}

function Pages(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { shown, first, drawing, current, failure } = store.state.paper;
  const count = shown?.pageCount ?? 0;
  const last = Math.min(first + PAGES_AT_ONCE - 1, count);
  const where = count === 0 ? '' : t('blocks.reportBuilder.pdf.pages', { first, last, count });
  const say = drawing ? t('blocks.reportBuilder.pdf.drawing') : where;
  return (
    <>
      <div className="flex min-h-8 flex-wrap items-center gap-2">
        {count <= PAGES_AT_ONCE ? null : (
          <>
            <Button
              size="icon"
              variant="ghost"
              testId="kn-report-builder-pdf-back"
              aria-label={t('blocks.reportBuilder.pdf.back')}
              disabled={first <= 1}
              onClick={() => store.turnPage(first - PAGES_AT_ONCE)}
            >
              <Icon name="chevron-left" />
            </Button>
            <Button
              size="icon"
              variant="ghost"
              testId="kn-report-builder-pdf-next"
              aria-label={t('blocks.reportBuilder.pdf.next')}
              disabled={last >= count}
              onClick={() => store.turnPage(first + PAGES_AT_ONCE)}
            >
              <Icon name="chevron-right" />
            </Button>
          </>
        )}
        <span data-testid="kn-report-builder-pdf-where" className="text-muted-fg text-sm">
          {say}
        </span>
        <LiveRegion message={say} />
      </div>
      {shown !== null && count > shown.maxPages ? (
        <p role="status" data-testid="kn-report-builder-pdf-long" className="m-0 text-sm text-warning">
          {t('blocks.reportBuilder.pdf.tooLong', { count, most: shown.maxPages })}
        </p>
      ) : null}
      {failure === null ? null : (
        <div role="alert" className="flex flex-wrap items-center gap-3 text-danger text-sm">
          <span>{wordsOfFailure(failure) ?? t('blocks.reportBuilder.pdf.failed')}</span>
          <Button size="sm" variant="secondary" testId="kn-report-builder-pdf-again" onClick={() => store.drawAgain()}>
            {t('blocks.reportBuilder.retry')}
          </Button>
        </div>
      )}
      {shown === null ? (
        failure === null ? (
          <Skeleton className="h-[40rem] w-full max-w-3xl" />
        ) : null
      ) : (
        <ol
          data-testid="kn-report-builder-pdf-pages"
          aria-busy={drawing}
          className={cn(
            'm-0 flex list-none flex-col items-center gap-6 rounded-md bg-muted p-6',
            !current && 'opacity-60',
          )}
        >
          {shown.pages.map(({ number, width, height, image }) => (
            <li key={number} className="w-full max-w-3xl">
              <img
                src={image}
                width={width}
                height={height}
                alt={t('blocks.reportBuilder.pdf.page', { number, count })}
                className="h-auto w-full bg-white shadow-e2"
              />
            </li>
          ))}
        </ol>
      )}
    </>
  );
}
