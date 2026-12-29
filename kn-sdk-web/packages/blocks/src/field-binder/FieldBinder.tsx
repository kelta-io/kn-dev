/**
 * `kn.field-binder` (kn-dev spec p8/40): the one control for a prop or setting that names a field.
 * Closed it is a chip, or a row per field of a list; it opens the search box and tree of
 * `FieldPicker`, and for a prop that stores a value object (R16) the full editor. What the
 * collection does not know stays as it is stored (R8). Its parent owns the value.
 */
import type { CollectionSchemaField } from '@kn/sdk';
import { Button, cn, Icon, Menu, Skeleton, useT } from '@kn/ui';
import { lazy, type ReactNode, Suspense, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { useRenderers } from '../hooks.ts';
import { BinderPopover } from './BinderPopover.tsx';
import { type FieldEntry, isFormulaEntry, pathOfEntry, rawText } from './entry.ts';
import { type Accept, type Definitions, type FieldSet, resolvePath, segmentsLabel, targetOf } from './model.ts';
import { type FieldSample, sampleText } from './sample.ts';
import { typeIcon, usePathDefinitions, useSampleWords } from './useFields.ts';

const FieldPicker = lazy(async () => ({ default: (await import('./FieldPicker.tsx')).FieldPicker }));
const ValueEditor = lazy(async () => ({ default: (await import('./ValueEditor.tsx')).ValueEditor }));

export interface FieldBinderProps {
  /** The collection whose fields are offered; absent while it is not known (`fillFirst`). */
  readonly collection?: string | undefined;
  /** Offer the fields of the collection this reference field of `collection` points at instead. */
  readonly through?: string | undefined;
  /** The title of the prop to fill first, shown while there is no collection. */
  readonly fillFirst?: string | undefined;
  /** What the surface stores: a name or path, a value object, or with `multiple` a list of them. */
  readonly value?: unknown;
  readonly onChange?: ((value: unknown) => void) | undefined;
  readonly multiple?: boolean | undefined;
  readonly maxItems?: number | undefined;
  readonly uniqueItems?: boolean | undefined;
  /** How many to-one relationships a path may follow (default 0). */
  readonly hops?: number | undefined;
  /** The `field-types` keys that fit. */
  readonly types?: readonly string[] | undefined;
  /** Only to-one references fit. */
  readonly reference?: boolean | undefined;
  /** The surface stores a label, a format and a calculated value too (R16). */
  readonly takesValues?: boolean | undefined;
  /** False hides the stored names, for people who do not edit setup (R35). */
  readonly names?: boolean | undefined;
  /** The offered fields in place of the served definition (code only: a draft collection). */
  readonly fields?: readonly CollectionSchemaField[] | undefined;
  /** A surface's own limit: a message key why a field does not fit, else null (code only). */
  readonly refuse?: Accept['refuse'];
  /** A record the surface already holds, for the sample values (code only). */
  readonly sample?: FieldSample | undefined;
  /** The control's id and what describes it, from its `Field`. */
  readonly id?: string | undefined;
  readonly label?: string | undefined;
  readonly 'aria-describedby'?: string | undefined;
  readonly 'aria-invalid'?: boolean | undefined;
  readonly 'aria-required'?: boolean | undefined;
  readonly disabled?: boolean | undefined;
  readonly testId?: string | undefined;
}

/** The dialog open over the control: an entry's index, or null for a new one. */
interface Editing {
  readonly index: number | null;
  readonly mode: 'field' | 'formula';
}

export function FieldBinder({
  collection,
  through,
  fillFirst,
  value,
  onChange,
  multiple = false,
  maxItems,
  uniqueItems = false,
  hops = 0,
  types,
  reference,
  takesValues = false,
  names = true,
  fields,
  refuse,
  sample,
  id,
  label,
  disabled = false,
  testId = 'field-binder',
  ...aria
}: FieldBinderProps): ReactNode {
  const t = useT();
  const fallbackId = useId();
  const controlId = id ?? fallbackId;
  const { permissions } = useBlocks();
  const { rendererOf } = useRenderers();
  const words = useSampleWords();
  const entries = useMemo<readonly unknown[]>(
    () =>
      multiple
        ? Array.isArray(value)
          ? value
          : []
        : value === undefined || value === null || value === ''
          ? []
          : [value],
    [multiple, value],
  );
  const own = useMemo<FieldSet | undefined>(
    () => (fields === undefined || collection === undefined ? undefined : { collection, fields }),
    [collection, fields],
  );
  // A target scope: the reference's own collection says which one it points at (R2).
  const base = usePathDefinitions(collection ?? null, through === undefined ? [] : [through], own);
  const reached = collection === undefined || through === undefined ? null : resolvePath(through, collection, base);
  const last = reached?.state === 'known' ? reached.segments[reached.segments.length - 1] : undefined;
  const root = through === undefined ? collection : last === undefined ? undefined : targetOf(last);
  const paths = useMemo(() => entries.flatMap((entry) => pathOfEntry(entry) ?? []), [entries]);
  const definitions = usePathDefinitions(root ?? null, paths, own);
  const given = sample !== undefined && sample.collection === root ? sample : undefined;
  const [open, setOpen] = useState<number | 'add' | null>(null);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [dragged, setDragged] = useState<number | null>(null);
  // A choice may replace the button that opened the binder: its successor takes the focus (R37).
  const block = useRef<HTMLDivElement>(null);
  const [focusOn, setFocusOn] = useState<number | null>(null);
  useEffect(() => {
    if (focusOn === null) return;
    // After the closing popover or dialog has given the focus back to what it knew.
    const timer = setTimeout(() => {
      const target = `${testId}-chip${multiple ? `-${focusOn}` : ''}`;
      block.current?.querySelector<HTMLElement>(`[data-testid="${target}"]`)?.focus();
      setFocusOn(null);
    }, 0);
    return () => clearTimeout(timer);
  }, [focusOn, multiple, testId]);
  const accept = useMemo<Accept>(() => ({ hops, types, reference, refuse }), [hops, types, reference, refuse]);
  const mayCalculate = takesValues && permissions.systemPermissions.CUSTOMIZE_APPLICATION === true;

  const emit = (next: readonly unknown[]): void => {
    if (multiple) onChange?.(next.length === 0 ? undefined : next);
    else onChange?.(next[0]);
  };
  const put = (index: number | null, entry: FieldEntry): void =>
    emit(index === null ? [...entries, entry] : entries.map((old, at) => (at === index ? entry : old)));
  const move = (from: number, to: number): void => {
    const next = [...entries];
    const [entry] = next.splice(from, 1);
    next.splice(to, 0, entry);
    emit(next);
  };

  if (root === undefined) {
    const loading = through !== undefined && collection !== undefined && reached?.state === 'pending';
    return (
      <div data-testid={testId} id={controlId} className="flex min-w-0 flex-col gap-1">
        {loading ? <Skeleton className="h-9 w-full" /> : null}
        {entries.map((entry, index) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: entries have no identity; order is the meaning
          <span key={index} className="truncate font-mono text-sm">
            {isFormulaEntry(entry) ? entry.label : (pathOfEntry(entry) ?? rawText(entry))}
          </span>
        ))}
        {loading ? null : (
          <p className="m-0 text-muted-fg text-sm" data-testid={`${testId}-fill-first`}>
            {fillFirst === undefined
              ? t('blocks.fieldBinder.noRecord')
              : t('blocks.fieldBinder.fillFirst', { prop: fillFirst })}
          </p>
        )}
      </div>
    );
  }

  /** The picker over entry `index`, or over a new one. */
  const picker = (index: number | null): ReactNode => (
    <Suspense fallback={<Skeleton className="h-60 w-full" />}>
      <FieldPicker
        collection={root}
        fields={fields}
        accept={accept}
        names={names}
        sample={given}
        chosen={multiple && uniqueItems ? paths : undefined}
        onPick={(path) => {
          setOpen(null);
          put(index, path);
          const filled = maxItems !== undefined && entries.length + 1 >= maxItems;
          if (!multiple) setFocusOn(0);
          else if (index === null && filled) setFocusOn(entries.length);
        }}
        footer={
          !takesValues ? null : (
            <div className="flex flex-wrap gap-2 border-border border-t pt-2">
              {mayCalculate ? (
                <Button
                  variant="ghost"
                  size="sm"
                  testId="field-binder-use-formula"
                  onClick={() => {
                    setOpen(null);
                    setEditing({ index, mode: 'formula' });
                  }}
                >
                  <Icon name="square-function" />
                  {t('blocks.fieldBinder.useFormula')}
                </Button>
              ) : null}
              <Button
                variant="ghost"
                size="sm"
                testId="field-binder-format"
                onClick={() => {
                  setOpen(null);
                  setEditing({ index, mode: 'field' });
                }}
              >
                <Icon name="settings" />
                {t('blocks.fieldBinder.formatValue')}
              </Button>
            </div>
          )
        }
      />
    </Suspense>
  );

  const textOf = (entry: unknown): string => chipOf(entry, root, definitions).text;
  const chip = (entry: unknown, index: number): ReactNode => {
    const shown = chipOf(entry, root, definitions);
    const field = shown.segments?.[shown.segments.length - 1];
    const format = typeof entry === 'object' && entry !== null ? (entry as { format?: never }).format : undefined;
    const value = shown.segments === null ? null : sampleText(given, shown.segments, format, words);
    return (
      <BinderPopover
        label={t('blocks.fieldBinder.title')}
        open={open === index}
        onOpenChange={(next) => {
          // A calculated value has no field to pick: its chip opens the editor.
          if (next && mayCalculate && isFormulaEntry(entry)) setEditing({ index, mode: 'formula' });
          else setOpen(next ? index : null);
        }}
        trigger={(toggle) => (
          <button
            type="button"
            {...(multiple ? {} : { id: controlId, ...aria })}
            aria-label={[
              ...(label === undefined ? [] : [label]),
              shown.text,
              ...(value === null ? [] : [value]),
              ...(shown.state === 'unknown' ? [t('blocks.fieldBinder.unknown')] : []),
            ].join(', ')}
            title={names ? (pathOfEntry(entry) ?? undefined) : undefined}
            disabled={disabled}
            data-testid={multiple ? `${testId}-chip-${index}` : `${testId}-chip`}
            data-known={shown.state}
            className={cn(
              'flex h-[var(--kn-control-height)] min-w-0 flex-1 items-center gap-2 rounded-md border bg-surface px-2.5 text-start text-sm disabled:opacity-50',
              shown.state === 'unknown' ? 'border-warning' : 'border-input-border hover:border-fg/60',
            )}
            onClick={toggle}
          >
            <Icon
              name={
                shown.state === 'unknown'
                  ? 'triangle-alert'
                  : field === undefined
                    ? 'square-function'
                    : typeIcon(field, rendererOf(field))
              }
              tone={shown.state === 'unknown' ? 'warning' : 'neutral'}
            />
            <span className="min-w-0 truncate">{shown.text}</span>{' '}
            {value === null ? null : (
              <span className="ms-auto max-w-[40%] shrink-0 truncate ps-2 text-muted-fg text-xs">{value}</span>
            )}
          </button>
        )}
      >
        {picker(index)}
      </BinderPopover>
    );
  };

  const full = maxItems !== undefined && entries.length >= maxItems;
  const addLabel = t(multiple ? 'blocks.fieldBinder.add' : 'blocks.fieldBinder.choose');
  return (
    <div
      ref={block}
      {...(multiple ? { id: controlId, role: 'group', 'aria-describedby': aria['aria-describedby'] } : {})}
      {...(multiple && label !== undefined ? { 'aria-label': label } : {})}
      data-testid={testId}
      className="flex min-w-0 flex-col gap-1"
    >
      {entries.map((entry, index) =>
        multiple ? (
          // biome-ignore lint/a11y/noStaticElementInteractions: a drop target; the row menu moves without a pointer
          <div
            // biome-ignore lint/suspicious/noArrayIndexKey: entries have no identity; order is the meaning
            key={index}
            data-testid={`${testId}-item-${index}`}
            className={cn('flex items-center gap-1', dragged === index ? 'opacity-50' : undefined)}
            onDragOver={(event) => {
              if (dragged !== null) event.preventDefault();
            }}
            onDrop={(event) => {
              event.preventDefault();
              if (dragged !== null && dragged !== index) move(dragged, index);
              setDragged(null);
            }}
          >
            <span
              aria-hidden="true"
              data-testid={`${testId}-drag-${index}`}
              draggable={!disabled}
              className="flex size-6 shrink-0 cursor-grab items-center justify-center text-muted-fg"
              onDragStart={(event) => {
                event.dataTransfer?.setData('text/plain', String(index));
                setDragged(index);
              }}
              onDragEnd={() => setDragged(null)}
            >
              <Icon name="grip-vertical" />
            </span>
            {chip(entry, index)}
            <Menu
              testId={`${testId}-menu`}
              trigger={
                <Button
                  variant="ghost"
                  size="icon"
                  disabled={disabled}
                  testId={`${testId}-menu-${index}`}
                  aria-label={t('blocks.fieldBinder.actions', { label: textOf(entry) })}
                >
                  <Icon name="ellipsis" />
                </Button>
              }
              items={[
                {
                  key: 'up',
                  label: t('blocks.fieldBinder.moveUp'),
                  disabled: index === 0,
                  onSelect: () => move(index, index - 1),
                },
                {
                  key: 'down',
                  label: t('blocks.fieldBinder.moveDown'),
                  disabled: index === entries.length - 1,
                  onSelect: () => move(index, index + 1),
                },
                ...(takesValues && (mayCalculate || !isFormulaEntry(entry))
                  ? [
                      {
                        key: 'format',
                        label: t('blocks.fieldBinder.format'),
                        movesFocus: true,
                        onSelect: () => setEditing({ index, mode: isFormulaEntry(entry) ? 'formula' : 'field' }),
                      } as const,
                    ]
                  : []),
                {
                  key: 'remove',
                  label: t('blocks.fieldBinder.remove'),
                  tone: 'danger' as const,
                  onSelect: () => emit(entries.filter((_, at) => at !== index)),
                },
              ]}
            />
          </div>
        ) : (
          <div key="only" className="flex items-center gap-1">
            {chip(entry, index)}
            <Button
              variant="ghost"
              size="icon"
              disabled={disabled}
              testId={`${testId}-clear`}
              aria-label={t('blocks.fieldBinder.clear', { label: textOf(entry) })}
              onClick={() => {
                emit([]);
                setFocusOn(0);
              }}
            >
              <Icon name="x" />
            </Button>
          </div>
        ),
      )}
      {!multiple && entries.length > 0 ? null : (
        <BinderPopover
          label={t('blocks.fieldBinder.title')}
          open={open === 'add'}
          onOpenChange={(next) => setOpen(next ? 'add' : null)}
          trigger={(toggle) => (
            <Button
              variant="secondary"
              size="sm"
              {...(multiple ? {} : { id: controlId, ...aria })}
              {...(label === undefined ? {} : { 'aria-label': `${label}, ${addLabel}` })}
              className="self-start"
              testId={multiple ? `${testId}-add` : `${testId}-chip`}
              disabled={disabled || full}
              onClick={toggle}
            >
              <Icon name="plus" />
              {addLabel}
            </Button>
          )}
        >
          {picker(null)}
        </BinderPopover>
      )}
      {full && multiple ? (
        <p className="m-0 text-muted-fg text-xs" data-testid={`${testId}-limit`}>
          {t('blocks.fieldBinder.limit', { count: maxItems })}
        </p>
      ) : null}
      {editing === null ? null : (
        <Suspense fallback={null}>
          <ValueEditor
            collection={root}
            accept={accept}
            entry={editing.index === null ? undefined : entries[editing.index]}
            mode={editing.mode}
            mayCalculate={mayCalculate}
            sample={given}
            onClose={() => {
              setEditing(null);
              setFocusOn(editing.index ?? Math.max(entries.length - 1, 0));
            }}
            onApply={(entry) => {
              setEditing(null);
              setFocusOn(editing.index ?? entries.length);
              put(editing.index, entry);
            }}
          />
        </Suspense>
      )}
    </div>
  );
}

interface Chip {
  readonly state: 'known' | 'pending' | 'unknown' | 'formula';
  readonly text: string;
  readonly segments: readonly CollectionSchemaField[] | null;
}

/** How a stored entry shows closed (R6): its label, or the raw text of what is not known (R8). */
function chipOf(entry: unknown, root: string, definitions: Definitions): Chip {
  if (isFormulaEntry(entry)) return { state: 'formula', text: entry.label, segments: null };
  const path = pathOfEntry(entry);
  if (path === null) return { state: 'unknown', text: rawText(entry), segments: null };
  const resolved = resolvePath(path, root, definitions);
  if (resolved.state !== 'known') return { state: resolved.state, text: path, segments: null };
  const { segments } = resolved;
  const label = typeof entry === 'object' ? (entry as { readonly label?: unknown }).label : undefined;
  return { state: 'known', text: typeof label === 'string' ? label : segmentsLabel(segments), segments };
}
