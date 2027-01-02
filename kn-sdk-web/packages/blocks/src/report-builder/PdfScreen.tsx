/** The report as it is printed (kn-dev spec p11/05 R28): its pages as pictures, and how they are made. */
import { Field, NativeSelect } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { PagePreview } from '../design/PagePreview.tsx';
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
  const { shown } = store.state.paper;
  return (
    <PagePreview
      state={store.state.paper}
      turn={(first) => store.turnPage(first)}
      again={() => store.drawAgain()}
      atOnce={PAGES_AT_ONCE}
      testIds="kn-report-builder-pdf"
      wordsOf={wordsOfFailure}
    >
      {shown !== null && shown.pageCount > shown.maxPages ? (
        <p role="status" data-testid="kn-report-builder-pdf-long" className="m-0 text-sm text-warning">
          {t('blocks.reportBuilder.pdf.tooLong', { count: shown.pageCount, most: shown.maxPages })}
        </p>
      ) : null}
    </PagePreview>
  );
}
