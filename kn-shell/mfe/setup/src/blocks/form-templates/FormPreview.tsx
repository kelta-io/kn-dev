// The preview (kn-dev spec p6/17 R38): core draws the pages that have boxes for a sample record,
// with sample text in the signer's boxes and `•` for a protected value. It is asked for with a
// button, since every request carries the PDF; its pictures are the shared page preview's (p8/45
// R23). A form designed as a layout (p6/18 R25) carries none, so its preview follows the edits.
import { PagePreview, type Pictures, usePagePictures } from '@kn/blocks/design';
import { useApi } from '@kn/sdk/react';
import { Button, useT } from '@kn/ui';
import { type ReactNode, useEffect, useState } from 'react';
import { FORM_PREVIEWS } from '../../api.ts';
import type { JsonObject } from '../documents/model.ts';
import { type Problem, previewWords, refusedAt, SamplePicker } from '../documents/Preview.tsx';
import { boxesOf, definitionOf, objectsOf, textOf } from './model.ts';

type Translate = ReturnType<typeof useT>;
type Api = ReturnType<typeof useApi>;

async function drawForm(api: Api, attributes: JsonObject, pages: readonly number[], signal: AbortSignal) {
  const response = await api.post<{ readonly data: { readonly attributes: Answer } }>(
    `/api/${FORM_PREVIEWS}`,
    { data: { type: FORM_PREVIEWS, attributes: { ...attributes, pages } } },
    { signal },
  );
  return response.data.data.attributes;
}

/** The fields whose sample text did not fit their box. */
function Overflow({
  item,
  shown,
  t,
}: {
  readonly item: JsonObject;
  readonly shown: Answer | null;
  readonly t: Translate;
}) {
  if (shown === null || shown.overflow.length === 0) return null;
  const labelOf = (name: string) =>
    textOf(objectsOf(item.fields).find((field) => field.name === name)?.label ?? null) || name;
  return (
    <p className="text-warning text-xs" data-testid="form-editor-overflow">
      {t('setup.forms.overflow', { fields: shown.overflow.map(labelOf).join(', ') })}
    </p>
  );
}

/** The most pages one preview answers. */
const PAGES_MAX = 10;

interface Answer extends Pictures {
  readonly overflow: readonly string[];
  /** Of a saved layout: whether people still get this drawing (p6/18 R20). */
  readonly drawingCurrent?: boolean;
}

const what = (definition: JsonObject, record: string): JsonObject => ({ definition, record });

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
  const numbers = [...new Set(boxesOf(item).map((box) => box.place.page))].sort((a, b) => a - b);
  const drawn = usePagePictures({
    what: record === '' ? null : what(definitionOf(item), record),
    numbers,
    atOnce: PAGES_MAX,
    when: 'asked',
    draw: (attributes: JsonObject, pages, signal) => drawForm(api, attributes, pages, signal),
  });
  const { shown, drawing, current, failure } = drawn.state;
  // biome-ignore lint/correctness/useExhaustiveDependencies: an answer is handed on once.
  useEffect(() => onProblems(refusedAt(failure)), [shown, failure]);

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
          disabled={record === '' || drawing}
          onClick={drawn.again}
          testId="form-editor-preview-run"
        >
          {t('setup.forms.showPreview')}
        </Button>
      </div>
      <PagePreview
        {...drawn}
        atOnce={PAGES_MAX}
        numbers={numbers}
        testIds="form-editor-preview"
        wordsOf={previewWords(t)}
      >
        {shown === null || current || drawing ? null : (
          <p role="status" className="text-warning text-xs">
            {t('setup.forms.previewStale')}
          </p>
        )}
        <Overflow item={item} shown={shown} t={t} />
      </PagePreview>
    </section>
  );
}

/** The preview of a form designed as a layout: the saved one when nothing changed, else the draft. */
export function LayoutPreview({
  item,
  collection,
  dirty,
  onProblems,
  onRedraw,
}: {
  readonly item: JsonObject;
  readonly collection: string;
  readonly dirty: boolean;
  readonly onProblems: (problems: readonly Problem[]) => void;
  readonly onRedraw: () => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const [record, setRecord] = useState('');
  const asked = dirty ? { definition: definitionOf(item) } : { template: textOf(item.key) };
  const drawn = usePagePictures({
    what: record === '' ? null : { ...asked, record },
    atOnce: 1,
    draw: (attributes: JsonObject, pages, signal) => drawForm(api, attributes, pages, signal),
  });
  const { shown, failure } = drawn.state;
  // biome-ignore lint/correctness/useExhaustiveDependencies: an answer is handed on once.
  useEffect(() => onProblems(refusedAt(failure)), [shown, failure]);
  return (
    <section
      className="flex flex-col gap-2"
      aria-label={t('setup.documents.preview')}
      data-testid="form-editor-preview"
    >
      <h3 className="font-semibold text-sm">{t('setup.documents.preview')}</h3>
      <SamplePicker collection={collection} record={record} onRecord={setRecord} testId="form-editor-sample" />
      {record === '' ? <p className="text-muted-fg text-sm">{t('setup.documents.pickSample')}</p> : null}
      <PagePreview {...drawn} atOnce={1} testIds="form-editor-preview" wordsOf={previewWords(t)}>
        {shown?.drawingCurrent === false && !dirty ? (
          <div
            role="status"
            className="flex flex-wrap items-center gap-2 rounded border border-warning p-2 text-sm"
            data-testid="form-editor-drawing-old"
          >
            <span className="grow">{t('setup.forms.drawingOld')}</span>
            <Button variant="secondary" size="sm" onClick={onRedraw} testId="form-editor-redraw">
              {t('setup.forms.redraw')}
            </Button>
          </div>
        ) : null}
        <Overflow item={item} shown={shown} t={t} />
      </PagePreview>
    </section>
  );
}
