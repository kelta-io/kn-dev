import type { FieldDisplay, RenderModelRecordDetailField, RenderModelRecordField } from '@kn/protocol';
import type { CollectionSchemaField } from '@kn/sdk';
import { Button, cn, ErrorMessage, Icon, useT, VisuallyHidden } from '@kn/ui';
import { type FocusEvent, type KeyboardEvent, type ReactNode, useCallback, useContext, useEffect, useRef } from 'react';
import { CoreFieldControl } from './CoreFieldControl.tsx';
import { useBlocks } from './context.tsx';
import { fieldLabel, fieldVisibility } from './fields.ts';
import { RecordFieldBody } from './RecordDetail.tsx';
import { ModelValue, RecordContext, spanClass } from './record-page.tsx';
import { PeekAnchor } from './related-record/Peek.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface RecordFieldProps {
  /** The field's name in the record's collection. */
  readonly field: string;
  /** Replaces the field's name on the page. */
  readonly label?: string | undefined;
  /** A line under the value. */
  readonly help?: string | undefined;
  /** Columns of its section. */
  readonly span?: number | undefined;
  /** No inline edit, whatever the caller may do. */
  readonly readOnly?: boolean | undefined;
  /** An inline edit may not empty it. */
  readonly required?: boolean | undefined;
  /**
   * How the value shows here (kn-protocol `field-display.v1`, kn-dev spec p8/14 R24): each member
   * replaces the field's own. The shared core applies it when the block draws in a view
   * (`RecordFieldNode`, whose model carries the merged display); this code-only form shows the
   * field's own display.
   */
  readonly display?: FieldDisplay | undefined;
  readonly testId?: string | undefined;
}

/**
 * One field of the record `kn.record-detail` read (spec p2/34 R6, R7): the field's formatter and
 * inline edit, as on the default page. Layout never widens access: a field the caller may not read
 * renders nothing, `readOnly` only narrows, `required` only adds a client check.
 */
export function RecordField({
  field: name,
  label,
  help,
  span,
  readOnly,
  required,
  testId,
}: RecordFieldProps): ReactNode {
  const t = useT();
  const record = useContext(RecordContext);
  const { permissions } = useBlocks();
  if (record && fieldVisibility(permissions, record.schema.name, name) === 'HIDDEN') return null;
  const field = record?.fields.find((candidate) => candidate.name === name);
  if (field === undefined) {
    return record?.schema.fields.some((candidate) => candidate.name === name) === true ? null : (
      <ErrorMessage testId="record-field-unknown" title={t('blocks.record.unknownField')} />
    );
  }
  const shown: CollectionSchemaField = {
    ...field,
    ...(label === undefined ? {} : { displayName: label }),
    ...(required === true ? { required: true } : {}),
  };
  return (
    <dl
      data-testid={testId ?? `record-field-${name}`}
      className={cn('kn-record-field m-0 flex min-w-0 flex-col gap-1', spanClass(span))}
    >
      <dt className="font-medium text-muted-fg text-xs">{fieldLabel(shown)}</dt>
      <dd className="m-0 min-w-0 text-fg">
        <RecordFieldBody field={shown} editable={readOnly !== true} />
        {help === undefined ? null : <p className="m-0 text-muted-fg text-xs">{help}</p>}
      </dd>
    </dl>
  );
}

/**
 * `kn.record-field` in a view (kn-dev spec p2/46 R27): the core's model of one field of the
 * nearest detail's record. The inline edit's events go to this node; the detail carries them out.
 */
export function RecordFieldNode({ model, dispatch }: ViewComponentProps<RenderModelRecordField>): ReactNode {
  if (model?.status === 'unknown') {
    return <ErrorMessage testId="record-field-unknown" title={model.errorText} />;
  }
  if (model?.status !== 'ready') {
    return null;
  }
  return (
    <dl
      data-testid={`record-field-${model.field}`}
      className={cn('kn-record-field m-0 flex min-w-0 flex-col gap-1', spanClass(model.span))}
    >
      <dt className="font-medium text-muted-fg text-xs">{model.label}</dt>
      <dd className="m-0 min-w-0 text-fg">
        <InlineFieldView field={model} dispatch={dispatch} />
        {model.help === null ? null : <p className="m-0 text-muted-fg text-xs">{model.help}</p>}
      </dd>
    </dl>
  );
}

/**
 * One field's value and inline edit, from the core's field model (spec p1/11 → Record detail,
 * C10). Display: a button with the value. Edit: the field's control; Enter (Ctrl+Enter in a
 * multi-line control) or leaving it sends `commitField`, Escape `cancelField`. Every event names
 * the field, so the detail's own list and a `kn.record-field` send the same.
 */
export function InlineFieldView({
  field,
  dispatch,
}: {
  readonly field: RenderModelRecordDetailField;
  readonly dispatch: (name: string, payload?: unknown) => void;
}): ReactNode {
  const name = field.field;
  const testId = `inline-field-${name}`;
  const send = useCallback(
    (event: string, payload: Record<string, unknown> = {}) => dispatch(event, { field: name, ...payload }),
    [dispatch, name],
  );
  if (!field.editable) {
    return (
      <div className="min-[480px]:py-1">
        <ValueWithPeek field={field} send={send} />
      </div>
    );
  }
  const label = field.editLabel ?? field.label;
  if (field.editing !== undefined) {
    return <InlineEditor field={field} editing={field.editing} testId={testId} send={send} />;
  }
  if (field.value.link !== undefined || field.value.definedValues !== undefined) {
    return (
      <div data-testid={testId} className="flex items-center gap-2">
        <ValueWithPeek field={field} send={send} />
        <Button variant="ghost" size="icon" aria-label={label} onClick={() => send('editField')}>
          <Icon name="pencil" />
        </Button>
      </div>
    );
  }
  return (
    <div data-testid={testId}>
      <button
        type="button"
        onClick={() => send('editField')}
        className="group flex w-full items-start justify-between gap-2 rounded-md px-2 py-1 text-left hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring sm:-mx-2"
      >
        <ModelValue value={field.value} linked={false} />
        <Icon
          name="pencil"
          className="size-4 shrink-0 text-muted-fg opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100"
        />
        <VisuallyHidden>{label}</VisuallyHidden>
      </button>
    </div>
  );
}

/**
 * A field's value; a reference with a `peek` (kn-dev spec p8/29 R11) opens the target's card on
 * hover or focus. `send` adds the field's name to `peek` and `peekClose`.
 */
function ValueWithPeek({
  field,
  send,
}: {
  readonly field: RenderModelRecordDetailField;
  readonly send: (event: string, payload?: Record<string, unknown>) => void;
}): ReactNode {
  const peek = field.peek;
  if (peek === undefined || field.value.link === undefined) {
    return <ModelValue value={field.value} />;
  }
  return (
    <PeekAnchor peek={peek} field={field.field} name={field.value.text} dispatch={(event) => send(event)}>
      {(describedBy) => <ModelValue value={field.value} describedBy={describedBy} />}
    </PeekAnchor>
  );
}

function InlineEditor({
  field,
  editing,
  testId,
  send,
}: {
  readonly field: RenderModelRecordDetailField;
  readonly editing: NonNullable<RenderModelRecordDetailField['editing']>;
  readonly testId: string;
  readonly send: (event: string, payload?: Record<string, unknown>) => void;
}): ReactNode {
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    root.current?.querySelector<HTMLElement>('input, textarea, select, [contenteditable="true"], button')?.focus();
  }, []);
  const control = {
    status: 'ready' as const,
    field: field.field,
    label: field.label,
    renderer: editing.renderer,
    value: editing.value,
    error: editing.error,
    required: false,
    help: null,
    disabled: editing.busy,
    span: 1,
    ...(editing.options === undefined ? {} : { options: editing.options }),
    ...(editing.free === undefined ? {} : { free: editing.free }),
    ...(editing.reference === undefined ? {} : { reference: editing.reference }),
    ...(editing.money === undefined ? {} : { money: editing.money }),
  };
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    // Keys from a portal (a dialog) bubble here through React; they are not the field's.
    if (event.defaultPrevented || !event.currentTarget.contains(event.target as Node)) {
      return;
    }
    if (event.key === 'Enter' && (!editing.multiline || event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      send('commitField');
    } else if (event.key === 'Escape') {
      event.preventDefault();
      send('cancelField');
    }
  }
  function onBlur(event: FocusEvent<HTMLDivElement>): void {
    const next = event.relatedTarget as Node | null;
    if (next === null || !event.currentTarget.contains(next)) {
      send('commitField');
    }
  }
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: keys bubble from the field's control
    <div data-testid={testId} ref={root} onKeyDown={onKeyDown} onBlur={onBlur}>
      <CoreFieldControl
        control={control}
        dispatch={(name, payload) => {
          // The control's edit is the detail's `fieldChange`; a reference's typing is `search {field, text}`.
          const sent = (payload ?? {}) as { value?: unknown; text?: unknown };
          if (name === 'change') {
            send('fieldChange', { value: sent.value ?? null });
          } else if (name === 'search') {
            send('search', { text: sent.text ?? '' });
          }
        }}
      />
    </div>
  );
}
