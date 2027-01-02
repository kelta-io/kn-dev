// A mail as it would be sent, beside its editor (kn-dev spec p8/45 R36-R38), and the only file of
// the setup bundle that takes a preview's HTML. That HTML passed no sanitizer: it goes into
// `HtmlDocument`'s frame, which runs and loads nothing, and its pictures load only when the author
// asks. The sample values are the author's to change and are never saved.
import { type FormSchema, HtmlDocument, JsonSchemaForm } from '@kn/blocks';
import { ApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Button, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { MESSAGE_TEMPLATE_PREVIEWS } from '../../api.ts';
import { isObject, type JsonObject } from '../documents/model.ts';
import { type Problem, problemsOfError } from '../documents/Preview.tsx';
import { detailOf } from '../flows/model.ts';
import { previewed, propertiesOf, remoteImages, valuesFor } from './mail.ts';

export const PREVIEW_AFTER_MS = 600;

interface Drawn {
  readonly subject: string;
  readonly html: string;
  readonly text: string | null;
  /** The values it was made with, samples included. */
  readonly values: JsonObject;
  /** The templates the blocks make; null for a mail written as HTML. */
  readonly source: { readonly html: string; readonly text: string } | null;
}

type Api = ReturnType<typeof useApi>;

/** One preview of `template`, unsaved as it may be. */
export async function drawMail(
  api: Api,
  template: JsonObject,
  values: JsonObject,
  signal?: AbortSignal,
): Promise<Drawn> {
  const answer = await api.post<{ readonly data: { readonly attributes: Drawn } }>(
    `/api/${MESSAGE_TEMPLATE_PREVIEWS}`,
    {
      data: {
        type: MESSAGE_TEMPLATE_PREVIEWS,
        attributes: { template, values: valuesFor(template.variables, values) },
      },
    },
    signal === undefined ? {} : { signal },
  );
  return answer.data.data.attributes;
}

/** The problems a refused preview names, at the template's own members; a value's stay under `/values`. */
export const mailProblems = (error: unknown): readonly Problem[] =>
  problemsOfError(error).map((problem) => ({
    ...problem,
    pointer: problem.pointer.startsWith('/template/') ? problem.pointer.slice('/template'.length) : problem.pointer,
  }));

const refusedAt = (error: unknown): readonly Problem[] =>
  error instanceof ApiError && (error.status === 400 || error.status === 422) ? mailProblems(error) : [];

/** The preview of `item`, asked again once the author stops typing; the last one stays meanwhile. */
export function useMailPreview(item: JsonObject, values: JsonObject) {
  const api = useApi();
  const asked = useMemo(() => JSON.stringify({ template: previewed(item), values }), [item, values]);
  const [settled, setSettled] = useState(asked);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(asked), PREVIEW_AFTER_MS);
    return () => clearTimeout(timer);
  }, [asked]);
  const { template, values: given } = JSON.parse(settled) as { template: JsonObject | null; values: JsonObject };
  const answer = useQuery({
    queryKey: ['mail-editor', 'preview', settled],
    enabled: template !== null,
    queryFn: ({ signal }) => drawMail(api, template ?? {}, given, signal),
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
  });
  // The last mail drawn stays while the next is asked for, and when that is refused.
  const [drawn, setDrawn] = useState<Drawn | null>(null);
  if (answer.data !== undefined && answer.data !== drawn) setDrawn(answer.data);
  const problems = useMemo(() => refusedAt(answer.error), [answer.error]);
  return { drawn, failure: answer.error, problems, empty: previewed(item) === null };
}

export type MailPreviewState = ReturnType<typeof useMailPreview>;

const WIDTHS = { phone: 375, desktop: 680 } as const;
const PARTS = ['html', 'text'] as const;

function Choice<T extends string>({
  label,
  options,
  value,
  words,
  onChange,
  testId,
}: {
  readonly label: string;
  readonly options: readonly T[];
  readonly value: T;
  readonly words: (option: T) => string;
  readonly onChange: (option: T) => void;
  readonly testId: string;
}): ReactNode {
  return (
    <fieldset className="flex gap-1">
      <legend className="sr-only">{label}</legend>
      {options.map((option) => (
        <Button
          key={option}
          variant={option === value ? 'secondary' : 'ghost'}
          size="sm"
          aria-pressed={option === value}
          onClick={() => onChange(option)}
          testId={`${testId}-${option}`}
        >
          {words(option)}
        </Button>
      ))}
    </fieldset>
  );
}

export function MailPreview({
  state,
  variables,
  values,
  onValues,
}: {
  readonly state: MailPreviewState;
  readonly variables: JsonObject | undefined;
  /** What the author gave in place of a sample. */
  readonly values: JsonObject;
  readonly onValues: (values: JsonObject) => void;
}): ReactNode {
  const t = useT();
  const [width, setWidth] = useState<keyof typeof WIDTHS>('desktop');
  const [part, setPart] = useState<(typeof PARTS)[number]>('html');
  const { drawn, failure, problems, empty } = state;
  const shown = useMemo(
    () => ({ ...valuesFor(variables, drawn?.values ?? {}), ...valuesFor(variables, values) }),
    [variables, drawn, values],
  );
  const wrong = Object.fromEntries(
    problems.flatMap(({ pointer, message }) =>
      pointer.startsWith('/values/') ? [[pointer.slice('/values'.length), message]] : [],
    ),
  );
  return (
    <section
      className="flex flex-col gap-3"
      aria-label={t('setup.documents.preview')}
      data-testid="mail-editor-preview"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-semibold text-sm">{t('setup.documents.preview')}</h3>
        <Choice
          label={t('setup.mail.part')}
          options={PARTS}
          value={part}
          words={(option) => t(`setup.mail.part.${option}`)}
          onChange={setPart}
          testId="mail-editor-part"
        />
        {part === 'html' ? (
          <Choice
            label={t('setup.mail.width')}
            options={['phone', 'desktop']}
            value={width}
            words={(option) => t(`setup.mail.width.${option}`)}
            onChange={setWidth}
            testId="mail-editor-width"
          />
        ) : null}
      </div>
      {empty ? <p className="text-muted-fg text-sm">{t('setup.mail.nothingYet')}</p> : null}
      {failure === null || empty ? null : (
        <p role="status" className="text-danger text-sm" data-testid="mail-editor-preview-failed">
          {problems.length > 0 ? t('setup.mail.previewInvalid') : detailOf(failure)}
        </p>
      )}
      {drawn === null || empty ? null : (
        <>
          <p className="text-sm" data-testid="mail-editor-preview-subject">
            <span className="text-muted-fg">{t('setup.mail.subject')}</span> <strong>{drawn.subject}</strong>
          </p>
          {part === 'html' ? (
            <div className="overflow-x-auto">
              <div style={{ width: WIDTHS[width] }} data-testid="mail-editor-preview-page" data-width={width}>
                <HtmlDocument
                  content={drawn.html}
                  blockedImages={remoteImages(drawn.html)}
                  height={560}
                  title={t('setup.documents.preview')}
                  testId="mail-editor-preview-html"
                />
              </div>
            </div>
          ) : (
            <pre
              className="whitespace-pre-wrap rounded-md border border-border p-3 text-sm"
              data-testid="mail-editor-preview-text"
            >
              {drawn.text ?? t('setup.mail.noText')}
            </pre>
          )}
        </>
      )}
      {Object.keys(propertiesOf(variables)).length === 0 ? null : (
        <details data-testid="mail-editor-samples">
          <summary className="cursor-pointer text-sm">{t('setup.mail.samples')}</summary>
          <p className="my-2 text-muted-fg text-xs">{t('setup.mail.samplesHint')}</p>
          <JsonSchemaForm
            schema={variables as unknown as FormSchema}
            value={shown}
            onChange={(next) => {
              const samples = drawn?.values ?? {};
              onValues(
                Object.fromEntries(
                  Object.entries(next).filter(
                    ([name, value]) => value !== undefined && (name in values || !isSame(value, samples[name])),
                  ),
                ) as JsonObject,
              );
            }}
            errors={wrong}
            idPrefix="mail-sample"
          />
        </details>
      )}
    </section>
  );
}

const isSame = (a: unknown, b: unknown): boolean =>
  a === b || ((isObject(a as never) || Array.isArray(a)) && JSON.stringify(a) === JSON.stringify(b));
