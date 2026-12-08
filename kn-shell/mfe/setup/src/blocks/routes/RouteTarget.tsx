// `kn.route-target` (spec p2/33 R33): a route's `target` in the generated config form. The kind
// first, then what it needs: a picker of the components placed on routes, the views or the routes,
// or an external URL and whether it opens a new tab. It is a `FieldEditor` the config editor's
// `fieldEditors` names, and a view block inside a `kn.record-form`. It edits the form's control
// value (the JSON field's text); the record form saves it, and the server's rules decide (R8–R13):
// a refusal shows below it as any field error.
import { type FieldEditorProps, useRecordForm } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fetchAllByKey } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Checkbox, ErrorMessage, Input, Label, NativeSelect, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { COMPONENTS, UI_ROUTES, VIEWS } from '../../api.ts';
import { kindOf, TARGET_KINDS, type TargetKind, targetOf, textOf, withExternal, withKind, withRef } from './target.ts';

/** The target field on `ui-routes`, the default of the block's `field` prop. */
const TARGET_FIELD = 'target';

/** Where each referring kind's choices come from: the collection and its natural key. */
const SOURCES = {
  component: { collection: COMPONENTS, key: 'key', label: 'core.routes.component' },
  view: { collection: VIEWS, key: 'name', label: 'core.routes.view' },
  redirect: { collection: UI_ROUTES, key: 'name', label: 'core.routes.route' },
} as const;

/** Each kind's words. */
const KIND_LABELS: Readonly<Record<TargetKind, string>> = {
  view: 'core.routes.kindView',
  component: 'core.routes.kindComponent',
  redirect: 'core.routes.kindRedirect',
  external: 'core.routes.kindExternal',
};

type Attributes = Readonly<Record<string, unknown>>;

/** A row's choice: its key, and for a component only one placed on routes. */
function choiceOf(kind: keyof typeof SOURCES, attributes: Attributes): string | null {
  const key = attributes[SOURCES[kind].key];
  if (typeof key !== 'string' || key === '') return null;
  if (kind === 'component') {
    const placements = attributes.placements;
    return Array.isArray(placements) && placements.includes('route') ? key : null;
  }
  return key;
}

function Picker({
  id,
  kind,
  value,
  onChange,
}: {
  readonly id: string;
  readonly kind: keyof typeof SOURCES;
  readonly value: string;
  readonly onChange: (ref: string) => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const source = SOURCES[kind];
  const choices = useQuery({
    queryKey: ['route-target-choices', kind],
    queryFn: async ({ signal }) =>
      (await fetchAllByKey(api, `/api/${source.collection}`, source.key, [], { signal }))
        .flatMap((row) => {
          const choice = choiceOf(kind, (row.attributes ?? {}) as Attributes);
          return choice === null ? [] : [choice];
        })
        .sort(),
  });
  // A ref the list lacks stays shown, so it can be seen and changed (the server judges it).
  const names = [...new Set([...(choices.data ?? []), ...(value === '' ? [] : [value])])].sort();
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={`${id}-ref`}>{t(source.label)}</Label>
      <NativeSelect
        id={`${id}-ref`}
        testId="route-target-ref"
        value={value}
        aria-busy={choices.isPending || undefined}
        onChange={(event) => onChange(event.target.value)}
      >
        <option value="">{t('core.routes.choose')}</option>
        {names.map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </NativeSelect>
      {choices.isError ? (
        <ErrorMessage
          title={t('core.routes.choicesFailed')}
          onRetry={() => void choices.refetch()}
          testId="route-target-choices-error"
        />
      ) : null}
    </div>
  );
}

/** The field editor: the kind, then its picker or URL, in place of the JSON control. */
export function RouteTargetEditor({ id, value, onChange, onBlur, error, disabled }: FieldEditorProps): ReactNode {
  const t = useT();
  const target = targetOf(value);
  const kind = kindOf(target);
  const set = (next: Readonly<Record<string, unknown>>) => {
    onChange(textOf(next));
    onBlur();
  };
  const errorId = error === undefined ? undefined : `${id}-error`;
  return (
    <fieldset
      id={id}
      data-testid="route-target"
      className="m-0 flex min-w-0 flex-col gap-3 border-0 p-0"
      aria-describedby={errorId}
      aria-invalid={error === undefined ? undefined : true}
      disabled={disabled}
    >
      <legend className="mb-1 font-medium text-sm">{t('core.routes.target')}</legend>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={`${id}-kind`}>{t('core.routes.kind')}</Label>
        <NativeSelect
          id={`${id}-kind`}
          testId="route-target-kind"
          value={kind}
          onChange={(event) => set(withKind(target, event.target.value as TargetKind))}
        >
          {TARGET_KINDS.map((option) => (
            <option key={option} value={option}>
              {t(KIND_LABELS[option])}
            </option>
          ))}
        </NativeSelect>
      </div>
      {kind === 'external' ? (
        <>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor={`${id}-url`}>{t('core.routes.url')}</Label>
            <Input
              id={`${id}-url`}
              testId="route-target-url"
              type="url"
              value={typeof target.url === 'string' ? target.url : ''}
              onChange={(event) => set(withExternal(target, { url: event.target.value }))}
            />
          </div>
          <div className="flex items-center gap-2">
            <Checkbox
              id={`${id}-new-tab`}
              testId="route-target-new-tab"
              checked={target.newTab !== false}
              onCheckedChange={(checked) => set(withExternal(target, { newTab: checked === true }))}
            />
            <Label htmlFor={`${id}-new-tab`}>{t('core.routes.newTab')}</Label>
          </div>
        </>
      ) : (
        <Picker
          id={id}
          kind={kind}
          value={typeof target.ref === 'string' ? target.ref : ''}
          onChange={(ref) => set(withRef(target, ref))}
        />
      )}
      {error === undefined ? null : (
        <p id={errorId} role="alert" className="text-danger text-xs">
          {error}
        </p>
      )}
    </fieldset>
  );
}

/**
 * The view block: inside a `kn.record-form`, the `field` prop's control (default `target`) with the
 * target editor in place of its JSON control. Outside a form it says so, as `kn.record-control` does.
 */
export function RouteTargetBlock({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const form = useRecordForm();
  const name = typeof props.field === 'string' && props.field !== '' ? props.field : TARGET_FIELD;
  const field = form?.editable.find((candidate) => candidate.name === name);
  if (form === null || field === undefined) {
    return form?.schema.fields.some((candidate) => candidate.name === name) === true ? null : (
      <ErrorMessage testId="route-target-unknown" title={t('blocks.record.unknownField')} />
    );
  }
  return <div data-testid="route-target-block">{form.control(field, RouteTargetEditor)}</div>;
}
