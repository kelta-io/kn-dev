import type { RenderModelRecordControl } from '@kn/protocol';
import { type CollectionSchemaField, fieldValue } from '@kn/sdk';
import { cn, ErrorMessage, useT } from '@kn/ui';
import { type ReactNode, useContext } from 'react';
import { CoreFieldControl } from './CoreFieldControl.tsx';
import { useBlocks } from './context.tsx';
import { FieldValue } from './FieldValue.tsx';
import { fieldLabel, fieldVisibility, isDerivedFixed } from './fields.ts';
import { referenceOf } from './hooks.ts';
import { ModelValue, RecordFormContext, spanClass } from './record-page.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface RecordControlProps {
  /** The field's name in the form's collection. */
  readonly field: string;
  /** Replaces the field's name on the form. */
  readonly label?: string | undefined;
  /** A line under the control. */
  readonly help?: string | undefined;
  /** Columns of its section. */
  readonly span?: number | undefined;
  /** Shows the value without a control, whatever the caller may do. */
  readonly readOnly?: boolean | undefined;
  /** Adds a client check; the server's rules still apply. */
  readonly required?: boolean | undefined;
  readonly testId?: string | undefined;
}

/**
 * One field of `kn.record-form` in a view (spec p2/34 R11): the control the flat form shows, with
 * its checks and server errors. A field the caller may not read renders nothing; one the caller
 * may not change shows its value on an existing record and nothing on a new one (R7). A derived
 * field the user cannot edit shows its value on both (kn-dev spec p8/16 R20): blank on a new one.
 */
export function RecordControl({
  field: name,
  label,
  help,
  span,
  readOnly,
  required,
  testId,
}: RecordControlProps): ReactNode {
  const t = useT();
  const form = useContext(RecordFormContext);
  const { permissions } = useBlocks();
  if (form && fieldVisibility(permissions, form.schema.name, name) === 'HIDDEN') return null;
  // Kn-dev spec p8/13 R18: a field that does not apply is not drawn.
  if (form?.notApplicable?.includes(name) === true) return null;
  const field = form?.visible.find((candidate) => candidate.name === name);
  if (form === null || field === undefined) {
    return form?.schema.fields.some((candidate) => candidate.name === name) === true ? null : (
      <ErrorMessage testId="record-control-unknown" title={t('blocks.record.unknownField')} />
    );
  }
  const shown: CollectionSchemaField = {
    ...field,
    ...(label === undefined ? {} : { displayName: label }),
    ...(help === undefined ? {} : { description: help }),
    ...(required === true ? { required: true } : {}),
  };
  const id = testId ?? `record-control-${name}`;
  if (readOnly !== true && form.editable.some((candidate) => candidate.name === name)) {
    return (
      <div data-testid={id} className={cn('min-w-0', spanClass(span))}>
        {form.control(shown)}
      </div>
    );
  }
  if (form.record === null && !isDerivedFixed(field)) {
    return null;
  }
  return (
    <dl data-testid={id} className={cn('m-0 flex min-w-0 flex-col gap-1', spanClass(span))}>
      <dt className="font-medium text-muted-fg text-xs">{fieldLabel(shown)}</dt>
      <dd className="m-0 min-w-0 text-fg">
        <FieldValue
          field={shown}
          value={form.record === null ? null : fieldValue(form.record, name)}
          reference={form.record === null ? undefined : referenceOf(form.references, shown, form.record)}
          attributes={form.record?.attributes}
        />
      </dd>
    </dl>
  );
}

/**
 * `kn.record-control` in a view (spec p2/34 R11, p2/46 R46): one control of the nearest
 * `kn.record-form`, from the core's model. Its edits are this node's `change {value}` and
 * `search {text}`; the form carries them out.
 */
export function RecordControlNode({ model, dispatch }: ViewComponentProps<RenderModelRecordControl>): ReactNode {
  if (model?.status === 'unknown') {
    return <ErrorMessage testId="record-control-unknown" title={model.errorText} />;
  }
  if (model === undefined || (model.status !== 'readOnly' && model.status !== 'ready')) {
    return null;
  }
  const id = `record-control-${model.field}`;
  if (model.status === 'readOnly') {
    return (
      <dl data-testid={id} className={cn('m-0 flex min-w-0 flex-col gap-1', spanClass(model.span))}>
        <dt className="font-medium text-muted-fg text-xs">{model.label}</dt>
        <dd className="m-0 min-w-0 text-fg">
          <ModelValue value={model.value} />
        </dd>
      </dl>
    );
  }
  if (model.status !== 'ready') {
    return null;
  }
  return (
    <div data-testid={id} className={cn('min-w-0', spanClass(model.span))}>
      <CoreFieldControl control={model} dispatch={dispatch} />
    </div>
  );
}
