// How a value prints (kn-dev spec p8/45 R16-R18): the platform's one format editor, cut to what
// paper takes, and the two words of a yes-or-no value, which are no format.
import { formatKindsFor, type ValueFormat } from '@kn/blocks';
import { FormatControls, usePathField } from '@kn/blocks/design';
import { Input, useLocale, useT } from '@kn/ui';
import { type ReactNode, useEffect, useId, useRef } from 'react';
import { ProblemsAt, useEditor } from './editors.tsx';
import { Labeled } from './labels.tsx';
import { isObject, type Json, type JsonObject, type Path, pointerOf } from './model.ts';

type Kinds = ReturnType<typeof formatKindsFor>;

/** What a value is to the renderer (kn-core `core_documents::templates::kind_of`). */
export type PaperValue = 'number' | 'money' | 'date' | 'datetime' | 'boolean' | 'text';

const PAPER_VALUES: Readonly<Record<string, PaperValue>> = {
  INTEGER: 'number',
  LONG: 'number',
  DOUBLE: 'number',
  PERCENT: 'number',
  ROLLUP_SUMMARY: 'number',
  NUMBER: 'number',
  MONEY: 'money',
  DATE: 'date',
  DATETIME: 'datetime',
  BOOLEAN: 'boolean',
};

/** `type` as the renderer takes it; a formula is what it returns. */
export const paperValue = (type: string, returnType?: string): PaperValue =>
  PAPER_VALUES[type === 'FORMULA' ? (returnType ?? '') : type] ?? 'text';

/** The format kinds each value offers; none for a boolean, which has labels, and for text. */
export const PAPER_KINDS: Readonly<Record<PaperValue, Kinds>> = {
  number: formatKindsFor('DOUBLE'),
  money: formatKindsFor('MONEY'),
  date: formatKindsFor('DATE'),
  datetime: formatKindsFor('DATETIME'),
  boolean: [],
  text: [],
};

/** Paper is read at any time, so it has no age (R16). */
const NOT_ON_PAPER = ['age'] as const;

const isFormat = (format: Json | undefined): format is JsonObject =>
  isObject(format) && typeof format.kind === 'string';

/** A value's `format`, by the kinds its type takes; nothing for a type that takes none. */
export function FormatEditor({
  path,
  format,
  kinds,
}: {
  readonly path: Path;
  readonly format: Json | undefined;
  readonly kinds: Kinds;
}): ReactNode {
  const id = useId();
  const locale = useLocale();
  const t = useT();
  const { update, problems } = useEditor();
  const value = isFormat(format) ? (format as unknown as ValueFormat) : undefined;
  // A stored kind stays shown, whatever the type offers today.
  const offered = value === undefined || kinds.includes(value.kind) ? kinds : [...kinds, value.kind];
  if (offered.length === 0) return null;
  const at = `${pointerOf(path)}/`;
  const problem = problems.find(({ pointer }) => pointer.startsWith(at));
  return (
    <FormatControls
      id={id}
      testId="document-editor-format"
      kinds={offered}
      money={false}
      format={value}
      locale={locale ?? 'en'}
      disabled={false}
      problem={problem === undefined ? null : problem.pointer.slice(at.length - 1)}
      blank={t('setup.documents.formatDefault')}
      omit={NOT_ON_PAPER}
      onChange={(next) => update(path, next as unknown as Json | undefined)}
    />
  );
}

/** The two words of a yes-or-no value (R18). */
export function LabelsEditor({ path, labels }: { readonly path: Path; readonly labels: Json | undefined }): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const words = isObject(labels) ? labels : {};
  const word = (member: 'true' | 'false', label: string): ReactNode => (
    <Labeled label={label}>
      <Input
        value={typeof words[member] === 'string' ? words[member] : ''}
        maxLength={100}
        onChange={(event) => update(path, { true: '', false: '', ...words, [member]: event.target.value })}
      />
    </Labeled>
  );
  return (
    <div className="grid grid-cols-2 gap-2" data-testid="document-editor-labels">
      {word('true', t('setup.documents.trueText'))}
      {word('false', t('setup.documents.falseText'))}
      <ProblemsAt path={path} />
    </div>
  );
}

/**
 * How the value at a field path prints: its format, or the two words of a yes-or-no value. When the
 * author picks another field, what the new one does not take goes and a yes-or-no value gets its
 * words; a stored template is never changed by being opened.
 */
export function PathFormat({
  node,
  path,
  collection,
  source,
  wordsOnly = false,
}: {
  readonly node: JsonObject;
  /** Where the node with the `format` and `labels` is. */
  readonly path: Path;
  readonly collection: string;
  /** The field path the value is read from. */
  readonly source: string;
  /** The node takes no format: a form's text field. */
  readonly wordsOnly?: boolean;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const field = usePathField(collection, source);
  const value = field === undefined || field === null ? undefined : paperValue(field.type, field.returnType);
  const settled = useRef(source);
  useEffect(() => {
    if (settled.current === source || value === undefined) return;
    settled.current = source;
    const { format, labels, ...rest } = node;
    const keeps = isFormat(format) && PAPER_KINDS[value].some((kind) => kind === format.kind);
    const words = labels ?? { true: t('setup.documents.yes'), false: t('setup.documents.no') };
    if ((format === undefined || keeps) && (labels === undefined) === (value !== 'boolean')) return;
    update(path, {
      ...rest,
      ...(keeps && format !== undefined ? { format } : {}),
      ...(value === 'boolean' ? { labels: words } : {}),
    });
  });
  if (value === 'boolean' || (value === undefined && node.labels !== undefined))
    return <LabelsEditor path={[...path, 'labels']} labels={node.labels} />;
  if (wordsOnly) return null;
  return (
    <FormatEditor
      path={[...path, 'format']}
      format={node.format}
      kinds={value === undefined ? [] : PAPER_KINDS[value]}
    />
  );
}
