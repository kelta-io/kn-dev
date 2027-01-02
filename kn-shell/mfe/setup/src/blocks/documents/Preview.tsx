// The document template editor's live preview (kn-dev spec p6/12 C33): a sample record of the
// template's collection, found by the record search (spec p2/32), and the pictures of the working
// copy's pages from `POST /api/document-previews`, which the shared page preview asks for and turns
// (p8/45 R23). A `400` is the save validator's, shown at its blocks; each field's formatted text is
// handed back for the inspector's hover.
import { PagePreview, type Pictures, usePagePictures } from '@kn/blocks/design';
import { ApiError, search } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Input, NativeSelect, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useState } from 'react';
import { DOCUMENT_PREVIEWS } from '../../api.ts';
import { detailOf } from '../flows/model.ts';
import { Labeled } from './labels.tsx';
import { itemPointer, type JsonObject } from './model.ts';

export interface Problem {
  readonly pointer: string;
  readonly message: string;
}

interface PreviewAnswer extends Pictures {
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

/** The problems a refused preview names; none for another failure. */
export const refusedAt = (failure: unknown): readonly Problem[] =>
  failure instanceof ApiError && failure.status === 400 ? problemsOfError(failure) : [];

/** What a preview says of its failure: the problems show where they are, so it only points at them. */
export const previewWords =
  (t: ReturnType<typeof useT>) =>
  (failure: unknown): string =>
    refusedAt(failure).length > 0 ? t('setup.documents.previewInvalid') : detailOf(failure);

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

const what = (definition: JsonObject, record: string) => ({ definition, record });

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
  // One page at a time: an operator may allow a preview no more (`documents.preview.max-pages`).
  const drawn = usePagePictures({
    what: record === '' ? null : what(definition, record),
    atOnce: 1,
    draw: async (attributes: ReturnType<typeof what>, pages, signal) => {
      const response = await api.post<{ readonly data: { readonly attributes: PreviewAnswer } }>(
        `/api/${DOCUMENT_PREVIEWS}`,
        { data: { type: DOCUMENT_PREVIEWS, attributes: { ...attributes, pages } } },
        { signal },
      );
      return response.data.data.attributes;
    },
  });
  const { shown, failure } = drawn.state;
  // biome-ignore lint/correctness/useExhaustiveDependencies: an answer is handed on once.
  useEffect(() => {
    if (shown !== null) onValues(new Map(shown.values.map((value) => [itemPointer(value.pointer), value.text])));
  }, [shown]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: an answer is handed on once.
  useEffect(() => onProblems(refusedAt(failure)), [shown, failure]);

  return (
    <section
      className="flex flex-col gap-2"
      aria-label={t('setup.documents.preview')}
      data-testid="document-editor-preview"
    >
      <h3 className="font-semibold text-sm">{t('setup.documents.preview')}</h3>
      <SamplePicker collection={collection} record={record} onRecord={setRecord} testId="document-editor-sample" />
      {record === '' ? <p className="text-muted-fg text-sm">{t('setup.documents.pickSample')}</p> : null}
      <PagePreview {...drawn} atOnce={1} testIds="document-editor-preview" wordsOf={previewWords(t)}>
        {shown === null || shown.warnings.length === 0 ? null : (
          <ul className="text-warning text-xs" data-testid="document-editor-warnings">
            {shown.warnings.map((warning) => (
              <li key={warning.code}>{t(`setup.documents.warning.${warning.code}`, { count: warning.count })}</li>
            ))}
          </ul>
        )}
      </PagePreview>
    </section>
  );
}
