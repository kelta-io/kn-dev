// The inline editor, the format editor and the condition builder of the document template editor
// (kn-dev spec p6/12 C4, C32). Each edits the stored tree in place: an inline list is the
// template's `inlines` (text runs with marks, fields, page number, page count, generation time,
// line breaks, checkboxes, leaders), a condition is the template's `condition` (`all`, `any`, `not` and comparisons).
import { Button, Icon, Input, NativeSelect, useT } from '@kn/ui';
import { type ComponentType, createContext, type ReactNode, useContext } from 'react';
import { FieldPath, type PathOption, PathSelect } from './fields.tsx';
import { Labeled } from './labels.tsx';
import {
  FORMAT_STYLES,
  isObject,
  type Json,
  type JsonObject,
  MARKS,
  newInline,
  OPERATORS,
  type Path,
  pointerOf,
  within,
} from './model.ts';
import { DOCUMENT_PROFILE, has, mayStand, type Profile } from './profiles.ts';

export interface NodeFormProps {
  /** The block or the inline. */
  readonly node: JsonObject;
  readonly path: Path;
}

/** What every editor part reads: the tree's updater, problems and the preview's field texts. */
export interface EditorContextValue {
  readonly profile: Profile;
  /** The forms of the profile's own blocks and inlines, and of those that differ from a document's. */
  readonly forms: Readonly<Record<string, ComponentType<NodeFormProps>>>;
  readonly update: (path: Path, value: Json | undefined) => void;
  /** The save's or preview's problems: item pointer and message. */
  readonly problems: readonly { readonly pointer: string; readonly message: string }[];
  /** The preview's formatted text of each field inline, by item pointer. */
  readonly values: ReadonlyMap<string, string>;
}

export const EditorContext = createContext<EditorContextValue>({
  profile: DOCUMENT_PROFILE,
  forms: {},
  update: () => undefined,
  problems: [],
  values: new Map(),
});

export const useEditor = (): EditorContextValue => useContext(EditorContext);

/** The problems at `path` or inside it, shown where the block is. */
export function ProblemsAt({ path, exact = false }: { readonly path: Path; readonly exact?: boolean }): ReactNode {
  const { problems } = useEditor();
  const at = pointerOf(path);
  const here = problems.filter((problem) => (exact ? problem.pointer === at : within(problem.pointer, path)));
  if (here.length === 0) return null;
  return (
    <ul role="alert" className="text-danger text-xs" data-testid="document-editor-problem">
      {here.map((problem) => (
        <li key={`${problem.pointer}:${problem.message}`}>{problem.message}</li>
      ))}
    </ul>
  );
}

/** A number input whose empty value removes the member. */
export function NumberInput({
  label,
  value,
  onChange,
  min,
  max,
  step,
}: {
  readonly label: string;
  readonly value: Json | undefined;
  readonly onChange: (value: number | undefined) => void;
  readonly min?: number;
  readonly max?: number;
  readonly step?: number;
}): ReactNode {
  return (
    <Labeled label={label}>
      <Input
        type="number"
        value={typeof value === 'number' ? String(value) : ''}
        min={min}
        max={max}
        step={step ?? 'any'}
        onChange={(event) => {
          const raw = event.target.value;
          onChange(raw === '' || Number.isNaN(Number(raw)) ? undefined : Number(raw));
        }}
      />
    </Labeled>
  );
}

const marksOf = (inline: JsonObject): readonly string[] =>
  Array.isArray(inline.marks) ? (inline.marks as readonly string[]) : [];

function Marks({ inline, path }: { readonly inline: JsonObject; readonly path: Path }): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const marks = marksOf(inline);
  return (
    <div className="flex gap-1">
      {MARKS.map((mark) => {
        const on = marks.includes(mark);
        return (
          <Button
            key={mark}
            variant={on ? 'secondary' : 'ghost'}
            size="sm"
            aria-pressed={on}
            onClick={() => {
              const next = on ? marks.filter((m) => m !== mark) : [...marks, mark];
              update([...path, 'marks'], next.length === 0 ? undefined : next);
            }}
          >
            {t(`setup.documents.mark.${mark}`)}
          </Button>
        );
      })}
    </div>
  );
}

/** A field's or the generation time's `format`. */
export function FormatEditor({ path, format }: { readonly path: Path; readonly format: Json | undefined }): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const value = isObject(format) ? format : undefined;
  const style = typeof value?.style === 'string' ? value.style : '';
  const set = (member: string, next: Json | undefined) => update([...path, member], next);
  return (
    <div className="flex flex-wrap gap-2">
      <Labeled label={t('setup.documents.format')}>
        <NativeSelect
          value={style}
          onChange={(event) => {
            const next = event.target.value;
            update(
              path,
              next === ''
                ? undefined
                : next === 'boolean'
                  ? { style: next, true: t('setup.documents.yes'), false: t('setup.documents.no') }
                  : { style: next },
            );
          }}
        >
          <option value="">{t('setup.documents.formatDefault')}</option>
          {FORMAT_STYLES.map((option) => (
            <option key={option} value={option}>
              {t(`setup.documents.format.${option}`)}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
      {style === 'date' || style === 'datetime' || style === 'time' ? (
        <Labeled label={t('setup.documents.length')}>
          <NativeSelect
            value={typeof value?.length === 'string' ? value.length : ''}
            onChange={(event) => set('length', event.target.value === '' ? undefined : event.target.value)}
          >
            <option value="">{t('setup.documents.formatDefault')}</option>
            {['short', 'medium', 'long', 'full'].map((length) => (
              <option key={length} value={length}>
                {t(`setup.documents.length.${length}`)}
              </option>
            ))}
          </NativeSelect>
        </Labeled>
      ) : null}
      {style === 'currency' ? (
        <Labeled label={t('setup.documents.currency')}>
          <Input
            value={typeof value?.currency === 'string' ? value.currency : ''}
            maxLength={3}
            onChange={(event) =>
              set('currency', event.target.value === '' ? undefined : event.target.value.toUpperCase())
            }
          />
        </Labeled>
      ) : null}
      {style === 'decimal' || style === 'percent' ? (
        <>
          <NumberInput
            label={t('setup.documents.minFraction')}
            value={value?.minFractionDigits}
            min={0}
            max={10}
            step={1}
            onChange={(next) => set('minFractionDigits', next)}
          />
          <NumberInput
            label={t('setup.documents.maxFraction')}
            value={value?.maxFractionDigits}
            min={0}
            max={10}
            step={1}
            onChange={(next) => set('maxFractionDigits', next)}
          />
        </>
      ) : null}
      {style === 'boolean' ? (
        <>
          <Labeled label={t('setup.documents.trueText')}>
            <Input value={String(value?.true ?? '')} onChange={(event) => set('true', event.target.value)} />
          </Labeled>
          <Labeled label={t('setup.documents.falseText')}>
            <Input value={String(value?.false ?? '')} onChange={(event) => set('false', event.target.value)} />
          </Labeled>
        </>
      ) : null}
    </div>
  );
}

/** One inline list: each inline with its controls, and a button per inline type to add one. */
export function InlinesEditor({
  label,
  path,
  value,
  collection = '',
  types,
}: {
  readonly label: string;
  readonly path: Path;
  readonly value: Json | undefined;
  /** The collection whose fields are offered. */
  readonly collection?: string;
  /** The inlines the list takes; the profile's by default. */
  readonly types?: readonly string[];
}): ReactNode {
  const t = useT();
  const { update, values, profile, forms } = useEditor();
  const offered = types ?? profile.inlines.filter((type) => mayStand(profile, type, path));
  const list = Array.isArray(value) ? (value as readonly Json[]) : [];
  const replace = (next: readonly Json[]) => update(path, next);
  return (
    <fieldset className="flex flex-col gap-2 rounded border border-border p-2" data-testid="document-editor-inlines">
      <legend className="px-1 text-muted-fg text-xs">{label}</legend>
      {list.map((inline, index) => {
        const at = [...path, index];
        if (!isObject(inline)) return null;
        const type = String(inline.type);
        const preview = values.get(pointerOf(at));
        const Own = forms[type];
        return (
          <div key={index} className="flex flex-col gap-1 border-border border-b pb-2">
            <div className="flex items-center justify-between gap-2 text-xs">
              <span className="font-medium" title={preview}>
                {t(`setup.documents.inline.${type}`)}
                {preview === undefined ? null : <span className="ms-2 text-muted-fg">{preview}</span>}
              </span>
              <span className="flex gap-1">
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t('setup.documents.moveUp')}
                  disabled={index === 0}
                  onClick={() => {
                    const next = [...list];
                    next.splice(index - 1, 0, ...next.splice(index, 1));
                    replace(next);
                  }}
                >
                  <Icon name="arrow-up" />
                </Button>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t('setup.documents.remove')}
                  onClick={() => replace(list.filter((_, i) => i !== index))}
                >
                  <Icon name="x" />
                </Button>
              </span>
            </div>
            {Own === undefined ? null : <Own node={inline} path={at} />}
            {type === 'text' ? (
              <>
                <Input
                  aria-label={t('setup.documents.text')}
                  value={String(inline.text ?? '')}
                  onChange={(event) => update([...at, 'text'], event.target.value)}
                />
                <Marks inline={inline} path={at} />
                {has(profile, 'text', 'size') ? (
                  <NumberInput
                    label={t('setup.documents.textSize')}
                    value={inline.size}
                    min={4}
                    max={72}
                    onChange={(next) => update([...at, 'size'], next)}
                  />
                ) : null}
              </>
            ) : null}
            {type === 'field' ? (
              <>
                <FieldPath
                  label={t('setup.documents.field')}
                  value={String(inline.path ?? '')}
                  collection={collection}
                  onChange={(next) => update([...at, 'path'], next)}
                />
                <FormatEditor path={[...at, 'format']} format={inline.format} />
                <Marks inline={inline} path={at} />
                <NumberInput
                  label={t('setup.documents.textSize')}
                  value={inline.size}
                  min={4}
                  max={72}
                  onChange={(next) => update([...at, 'size'], next)}
                />
              </>
            ) : null}
            {type === 'checkbox' ? (
              <>
                <ConditionEditor path={[...at, 'when']} value={inline.when} collection={collection} />
                <NumberInput
                  label={t('setup.documents.boxSize')}
                  value={inline.size}
                  min={4}
                  max={40}
                  onChange={(next) => update([...at, 'size'], next)}
                />
              </>
            ) : null}
            {type === 'generatedAt' ? <FormatEditor path={[...at, 'format']} format={inline.format} /> : null}
            <ProblemsAt path={at} />
          </div>
        );
      })}
      <div className="flex flex-wrap gap-1">
        {offered.map((type) => (
          <Button key={type} variant="ghost" size="sm" onClick={() => replace([...list, newInline(type, profile)])}>
            <Icon name="plus" />
            {t(`setup.documents.inline.${type}`)}
          </Button>
        ))}
      </div>
    </fieldset>
  );
}

const CONDITION_KINDS = ['compare', 'all', 'any', 'not'] as const;

function kindOf(condition: JsonObject): (typeof CONDITION_KINDS)[number] {
  if ('all' in condition) return 'all';
  if ('any' in condition) return 'any';
  if ('not' in condition) return 'not';
  return 'compare';
}

const blankComparison = (): JsonObject => ({ path: '', op: 'isNotNull' });

/** A comparison's typed-in value: a number or boolean when it reads as one, else the text. */
export function operand(text: string): Json {
  if (text === 'true') return true;
  if (text === 'false') return false;
  if (text.trim() !== '' && !Number.isNaN(Number(text))) return Number(text);
  return text;
}

const shown = (value: Json | undefined): string =>
  Array.isArray(value)
    ? (value as readonly Json[]).map((v) => String(v)).join(', ')
    : value === undefined
      ? ''
      : String(value);

/** The condition builder: a comparison, or `all`, `any` and `not` over conditions. */
export function ConditionEditor({
  path,
  value,
  collection = '',
  options,
}: {
  readonly path: Path;
  readonly value: Json | undefined;
  /** The collection whose fields are offered. */
  readonly collection?: string;
  /** What the condition reads in place of a collection's fields: a form template's own answers. */
  readonly options?: readonly PathOption[] | undefined;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const condition = isObject(value) ? value : blankComparison();
  const kind = kindOf(condition);
  return (
    <div className="flex flex-col gap-2 rounded border border-border p-2" data-testid="document-editor-condition">
      <Labeled label={t('setup.documents.conditionKind')}>
        <NativeSelect
          value={kind}
          onChange={(event) => {
            const next = event.target.value;
            update(
              path,
              next === 'compare'
                ? blankComparison()
                : next === 'not'
                  ? { not: condition }
                  : { [next]: kind === 'all' || kind === 'any' ? (condition[kind] as Json) : [condition] },
            );
          }}
        >
          {CONDITION_KINDS.map((option) => (
            <option key={option} value={option}>
              {t(`setup.documents.condition.${option}`)}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
      {kind === 'compare' ? (
        <div className="flex flex-wrap gap-2">
          {options === undefined ? (
            <FieldPath
              label={t('setup.documents.field')}
              value={String(condition.path ?? '')}
              collection={collection}
              onChange={(next) => update([...path, 'path'], next)}
            />
          ) : (
            <PathSelect
              label={t('setup.documents.field')}
              value={String(condition.path ?? '')}
              options={options}
              onChange={(next) => update([...path, 'path'], next)}
            />
          )}
          <Labeled label={t('setup.documents.operator')}>
            <NativeSelect
              value={String(condition.op ?? 'eq')}
              onChange={(event) => {
                const op = event.target.value;
                update(
                  path,
                  op === 'isNull' || op === 'isNotNull'
                    ? { path: condition.path ?? '', op }
                    : { ...condition, op, value: condition.value ?? (op === 'in' ? [] : '') },
                );
              }}
            >
              {OPERATORS.map((op) => (
                <option key={op} value={op}>
                  {t(`setup.documents.op.${op}`)}
                </option>
              ))}
            </NativeSelect>
          </Labeled>
          {condition.op === 'isNull' || condition.op === 'isNotNull' ? null : (
            <Labeled label={t('setup.documents.value')}>
              <Input
                value={shown(condition.value)}
                onChange={(event) =>
                  update(
                    [...path, 'value'],
                    condition.op === 'in'
                      ? event.target.value
                          .split(',')
                          .map((part) => part.trim())
                          .filter((part) => part !== '')
                          .map(operand)
                      : operand(event.target.value),
                  )
                }
              />
            </Labeled>
          )}
        </div>
      ) : kind === 'not' ? (
        <ConditionEditor path={[...path, 'not']} value={condition.not} collection={collection} options={options} />
      ) : (
        <>
          {((condition[kind] as readonly Json[] | undefined) ?? []).map((child, index) => (
            <div key={index} className="flex gap-1">
              <div className="grow">
                <ConditionEditor
                  path={[...path, kind, index]}
                  value={child}
                  collection={collection}
                  options={options}
                />
              </div>
              <Button
                variant="ghost"
                size="icon"
                aria-label={t('setup.documents.remove')}
                disabled={((condition[kind] as readonly Json[]) ?? []).length <= 1}
                onClick={() =>
                  update(
                    [...path, kind],
                    ((condition[kind] as readonly Json[]) ?? []).filter((_, i) => i !== index),
                  )
                }
              >
                <Icon name="x" />
              </Button>
            </div>
          ))}
          <Button
            variant="ghost"
            size="sm"
            onClick={() =>
              update([...path, kind], [...((condition[kind] as readonly Json[]) ?? []), blankComparison()])
            }
          >
            <Icon name="plus" />
            {t('setup.documents.addCondition')}
          </Button>
        </>
      )}
      <ProblemsAt path={path} exact />
    </div>
  );
}

const SOURCES = ['tenant', 'generator', 'field', 'fixed'] as const;

/** Where the template's locale or time zone comes from. */
export function PlaceSource({
  member,
  item,
  update,
  collection,
}: {
  readonly member: 'locale' | 'timeZone';
  readonly item: JsonObject;
  readonly update: (path: Path, value: Json | undefined) => void;
  /** The collection whose fields are offered. */
  readonly collection: string;
}): ReactNode {
  const t = useT();
  const value = isObject(item[member]) ? (item[member] as JsonObject) : {};
  const source = typeof value.source === 'string' ? value.source : '';
  return (
    <div className="flex flex-wrap gap-2">
      <Labeled label={t(`setup.documents.${member}`)}>
        <NativeSelect
          value={source}
          onChange={(event) => {
            const next = event.target.value;
            update(
              [member],
              next === ''
                ? undefined
                : next === 'field'
                  ? { source: next, field: '' }
                  : next === 'fixed'
                    ? { source: next, value: '' }
                    : { source: next },
            );
          }}
        >
          <option value="">{t('setup.documents.formatDefault')}</option>
          {SOURCES.map((option) => (
            <option key={option} value={option}>
              {t(`setup.documents.source.${option}`)}
            </option>
          ))}
        </NativeSelect>
      </Labeled>
      {source === 'field' ? (
        <FieldPath
          label={t('setup.documents.field')}
          value={String(value.field ?? '')}
          collection={collection}
          onChange={(next) => update([member, 'field'], next)}
        />
      ) : null}
      {source === 'fixed' ? (
        <Labeled label={t('setup.documents.value')}>
          <Input
            value={String(value.value ?? '')}
            onChange={(event) => update([member, 'value'], event.target.value)}
          />
        </Labeled>
      ) : null}
    </div>
  );
}
