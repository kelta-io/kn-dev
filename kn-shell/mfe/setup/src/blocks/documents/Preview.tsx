// The document template editor's live preview (kn-dev spec p6/12 C33): a sample record of the
// template's collection, found by the record search (spec p2/32); 600 ms after the last edit the
// working copy goes to `POST /api/document-previews`, one at a time: a newer preview aborts the
// older request, and the server aborts the older render. The pages are the renderer's own images;
// a `400` is the save validator's, shown at its blocks; each field's formatted text is handed back
// for the inspector's hover.
import { ApiError, search } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { ErrorMessage, Input, NativeSelect, Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useState } from 'react';
import { DOCUMENT_PREVIEWS } from '../../api.ts';
import { detailOf } from '../flows/model.ts';
import { Labeled } from './labels.tsx';
import { canonical, itemPointer, type JsonObject } from './model.ts';

/** The wait after the last edit before a preview is asked for (C33). */
export const PREVIEW_DELAY_MS = 600;

export interface Problem {
  readonly pointer: string;
  readonly message: string;
}

export interface PreviewPage {
  readonly number: number;
  readonly width: number;
  readonly height: number;
  readonly image: string;
}

interface PreviewAnswer {
  readonly pageCount: number;
  readonly pages: readonly PreviewPage[];
  readonly values: readonly { readonly pointer: string; readonly text: string }[];
  readonly warnings: readonly { readonly code: string; readonly count: number }[];
}

/** A refusal's errors as problems at their item pointers (the API's prefixes dropped). */
export function problemsOfError(error: unknown): readonly Problem[] {
  if (!(error instanceof ApiError)) return [];
  return error.errors.map((entry) => ({
    pointer: itemPointer(entry.source?.pointer ?? ''),
    message: entry.detail ?? entry.title ?? entry.code ?? '',
  }));
}

const SEARCH_MIN = 2;

const PNG_DATA_URI = /^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/;

/** A page image as the renderer sent it: a PNG data URI, else nothing (never another URL). */
export function pngDataUri(value: string): string | undefined {
  return PNG_DATA_URI.test(value) ? value : undefined;
}

/** One page image, or nothing when it is not a PNG of the renderer's. */
export function PageImage({
  page,
  testId,
  className = 'h-auto w-full border border-border',
}: {
  readonly page: PreviewPage;
  readonly testId: string;
  readonly className?: string;
}): ReactNode {
  const t = useT();
  if (pngDataUri(page.image) === undefined) return null;
  return (
    <img
      src={pngDataUri(page.image)}
      width={page.width}
      height={page.height}
      alt={t('setup.documents.pageImage', { number: page.number })}
      className={className}
      draggable={false}
      data-testid={testId}
    />
  );
}

/** The sample record of a preview: a search, and a select of its hits in `collection`. */
export function SamplePicker({
  collection,
  record,
  onRecord,
  testId,
}: {
  readonly collection: string;
  readonly record: string;
  readonly onRecord: (id: string) => void;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const [text, setText] = useState('');
  const hits = useQuery({
    queryKey: ['document-editor', 'sample', collection, text],
    enabled: text.trim().length >= SEARCH_MIN,
    queryFn: async ({ signal }) =>
      (await search(api, text.trim(), { pageSize: 20, signal })).filter((hit) => hit.type === collection),
  });
  return (
    <div className="flex flex-wrap gap-2">
      <Labeled label={t('setup.documents.sampleSearch')}>
        <Input value={text} onChange={(event) => setText(event.target.value)} testId={`${testId}-search`} />
      </Labeled>
      <Labeled label={t('setup.documents.sample')}>
        <NativeSelect value={record} onChange={(event) => onRecord(event.target.value)} testId={testId}>
          <option value="">{t('setup.documents.choose')}</option>
          {record !== '' && !(hits.data ?? []).some((hit) => hit.id === record) ? (
            <option value={record}>{record}</option>
          ) : null}
          {(hits.data ?? []).map((hit) => (
            <option key={hit.id} value={hit.id}>
              {hit.meta?.label ?? hit.id}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
    </div>
  );
}

export function Preview({
  definition,
  collection,
  onProblems,
  onValues,
}: {
  readonly definition: JsonObject;
  readonly collection: string;
  readonly onProblems: (problems: readonly Problem[]) => void;
  readonly onValues: (values: ReadonlyMap<string, string>) => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const [record, setRecord] = useState('');
  const [answer, setAnswer] = useState<PreviewAnswer | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const key = canonical(definition);

  // biome-ignore lint/correctness/useExhaustiveDependencies: `key` stands for the definition's content.
  useEffect(() => {
    if (record === '') return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      setBusy(true);
      api
        .post<{ readonly data: { readonly attributes: PreviewAnswer } }>(
          `/api/${DOCUMENT_PREVIEWS}`,
          { data: { type: DOCUMENT_PREVIEWS, attributes: { definition, record } } },
          { signal: controller.signal },
        )
        .then((response) => {
          if (controller.signal.aborted) return;
          const attributes = response.data.data.attributes;
          setAnswer(attributes);
          setRefusal(null);
          onProblems([]);
          onValues(new Map(attributes.values.map((value) => [itemPointer(value.pointer), value.text])));
        })
        .catch((error: unknown) => {
          if (controller.signal.aborted) return;
          const problems = error instanceof ApiError && error.status === 400 ? problemsOfError(error) : [];
          onProblems(problems);
          setRefusal(problems.length > 0 ? t('setup.documents.previewInvalid') : detailOf(error));
        })
        .finally(() => {
          if (!controller.signal.aborted) setBusy(false);
        });
    }, PREVIEW_DELAY_MS);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [api, key, record]);

  return (
    <section
      className="flex flex-col gap-2"
      aria-label={t('setup.documents.preview')}
      data-testid="document-editor-preview"
    >
      <h3 className="font-semibold text-sm">{t('setup.documents.preview')}</h3>
      <SamplePicker collection={collection} record={record} onRecord={setRecord} testId="document-editor-sample" />
      {record === '' ? <p className="text-muted-fg text-sm">{t('setup.documents.pickSample')}</p> : null}
      {busy && answer === null ? <Skeleton className="h-64 w-full" /> : null}
      {refusal === null ? null : <ErrorMessage detail={refusal} />}
      {answer === null ? null : (
        <>
          <p className="text-muted-fg text-xs" aria-live="polite" data-testid="document-editor-page-count">
            {t('setup.documents.pageCount', { count: answer.pageCount })}
          </p>
          {answer.warnings.length === 0 ? null : (
            <ul className="text-warning text-xs" data-testid="document-editor-warnings">
              {answer.warnings.map((warning) => (
                <li key={warning.code}>{t(`setup.documents.warning.${warning.code}`, { count: warning.count })}</li>
              ))}
            </ul>
          )}
          <div className={`flex flex-col gap-2 ${busy ? 'opacity-60' : ''}`}>
            {answer.pages.map((page) => (
              <PageImage key={page.number} page={page} testId="document-editor-preview-page" />
            ))}
          </div>
        </>
      )}
    </section>
  );
}
