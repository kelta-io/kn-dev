// The preview (kn-dev spec p6/17 R38): core draws the pages that have boxes for a sample record,
// with sample text in the signer's boxes and `•` for a protected value. It is asked for with a
// button, since every request carries the PDF.
import { ApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Button, ErrorMessage, Skeleton, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { FORM_PREVIEWS } from '../../api.ts';
import { changedMembers, type JsonObject } from '../documents/model.ts';
import { PageImage, type PreviewPage, type Problem, problemsOfError, SamplePicker } from '../documents/Preview.tsx';
import { detailOf } from '../flows/model.ts';
import { boxesOf, definitionOf, objectsOf, textOf } from './model.ts';

/** The most pages one preview answers. */
const PAGES_MAX = 10;

interface Answer {
  readonly pages: readonly PreviewPage[];
  readonly overflow: readonly string[];
  readonly of: JsonObject;
}

export function FormPreview({
  item,
  collection,
  onProblems,
}: {
  readonly item: JsonObject;
  readonly collection: string;
  readonly onProblems: (problems: readonly Problem[]) => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const [record, setRecord] = useState('');
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const running = useRef<AbortController | null>(null);
  useEffect(() => () => running.current?.abort(), []);

  const render = async () => {
    running.current?.abort();
    const controller = new AbortController();
    running.current = controller;
    setBusy(true);
    setRefusal(null);
    const pages = [...new Set(boxesOf(item).map((box) => box.place.page))].sort((a, b) => a - b).slice(0, PAGES_MAX);
    try {
      const response = await api.post<{ readonly data: { readonly attributes: Omit<Answer, 'of'> } }>(
        `/api/${FORM_PREVIEWS}`,
        { data: { type: FORM_PREVIEWS, attributes: { definition: definitionOf(item), record, pages } } },
        { signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      setAnswer({ ...response.data.data.attributes, of: item });
      onProblems([]);
    } catch (error) {
      if (controller.signal.aborted) return;
      const problems = error instanceof ApiError && error.status === 400 ? problemsOfError(error) : [];
      onProblems(problems);
      setRefusal(problems.length > 0 ? t('setup.documents.previewInvalid') : detailOf(error));
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  };
  const labelOf = (name: string) =>
    textOf(objectsOf(item.fields).find((field) => field.name === name)?.label ?? null) || name;

  return (
    <section
      className="flex flex-col gap-2"
      aria-label={t('setup.documents.preview')}
      data-testid="form-editor-preview"
    >
      <h3 className="font-semibold text-sm">{t('setup.documents.preview')}</h3>
      <p className="text-muted-fg text-xs">{t('setup.forms.previewHint')}</p>
      <div className="flex flex-wrap items-end gap-2">
        <SamplePicker collection={collection} record={record} onRecord={setRecord} testId="form-editor-sample" />
        <Button
          variant="secondary"
          disabled={record === '' || busy}
          onClick={() => void render()}
          testId="form-editor-preview-run"
        >
          {t('setup.forms.showPreview')}
        </Button>
      </div>
      {busy && answer === null ? <Skeleton className="h-64 w-full" /> : null}
      {refusal === null ? null : <ErrorMessage detail={refusal} />}
      {answer === null ? null : (
        <>
          {Object.keys(changedMembers(item, answer.of)).length === 0 ? null : (
            <p role="status" className="text-warning text-xs">
              {t('setup.forms.previewStale')}
            </p>
          )}
          {answer.overflow.length === 0 ? null : (
            <p className="text-warning text-xs" data-testid="form-editor-overflow">
              {t('setup.forms.overflow', { fields: answer.overflow.map(labelOf).join(', ') })}
            </p>
          )}
          <div className={`flex flex-col gap-2 ${busy ? 'opacity-60' : ''}`}>
            {answer.pages.map((page) => (
              <PageImage key={page.number} page={page} testId="form-editor-preview-page" />
            ))}
          </div>
        </>
      )}
    </section>
  );
}
