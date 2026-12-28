// The one form that adds or changes an assignment on the collection's Pages screen (kn-dev spec
// p8/38 R6, R7). It offers only what the server admits for the slot (spec p2/34 R15, R16): for a
// page, the published views that are that kind of record page of this collection; elsewhere,
// published views, components with placement `slot`, or both. The server's rules stay the authority.
import { type FormField, type FormSchema, JsonSchemaForm } from '@kn/blocks';
import {
  type ApiClient,
  type CollectionSchema,
  classifyError,
  fetchAllByKey,
  fieldErrors,
  isApiError,
  type QueryPair,
  records,
  type ViewDefinition,
} from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, ErrorMessage, Field, Input, NativeSelect, Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useMemo, useState } from 'react';
import { COMPONENTS, SLOT_ASSIGNMENTS, VIEWS } from '../../../api.ts';
import {
  type Area,
  type Assignment,
  type Audience,
  assignmentFor,
  freeAssignmentName,
  matching,
  profileNames,
  recordPageCollection,
} from '../../builder/recordPage.ts';
import { isPageSlot, isShellSlot, SLOT_LABELS, takes, takesTitle } from './assignments.ts';

/** A choice of the target list: a view by name or a component by key. */
interface Choice {
  readonly kind: 'view' | 'component';
  readonly ref: string;
  readonly label: string;
  /** The schema of its params (B9: a bundle holds no `propsSchema` key). */
  readonly paramsSchema?: FormSchema;
}

const targetValue = (choice: { readonly kind?: string; readonly ref?: string } | null): string =>
  choice?.kind === undefined || choice.ref === undefined ? '' : `${choice.kind}:${choice.ref}`;

/** A component's props are JSON: the form's controls make nothing else. */
type JsonParams = Readonly<Record<string, string | number | boolean | null>>;

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** The published active views `slot` takes in `area`: an app row names no setup view (R16). */
async function viewChoices(
  api: ApiClient,
  collection: string,
  slot: string,
  area: Area,
  signal: AbortSignal,
): Promise<readonly Choice[]> {
  const page = isPageSlot(slot);
  const filters: QueryPair[] = [
    ['filter[published][eq]', 'true'],
    ['filter[active][eq]', 'true'],
    // Only a page slot needs the definition, to tell whose page the view is.
    [`fields[${VIEWS}]`, `name,displayName,area${page ? ',definition' : ''}`],
  ];
  if (area === 'app') {
    filters.push(['filter[area][eq]', 'app']);
  }
  const rows = await fetchAllByKey(api, `/api/${VIEWS}`, 'name', filters, { signal });
  return rows.flatMap((row) => {
    const a = row.attributes as Readonly<Record<string, unknown>>;
    const name = String(a.name);
    const fits =
      !page ||
      (isObject(a.definition) && recordPageCollection(a.definition as unknown as ViewDefinition, slot) === collection);
    return fits ? [{ kind: 'view' as const, ref: name, label: String(a.displayName ?? name) }] : [];
  });
}

/** The catalog's components a slot can hold in `area`: an app row names no setup code (R16). */
async function componentChoices(api: ApiClient, area: Area, signal: AbortSignal): Promise<readonly Choice[]> {
  const rows = await fetchAllByKey(api, `/api/${COMPONENTS}`, 'key', [], { signal });
  return rows.flatMap((row) => {
    const a = row.attributes as Readonly<Record<string, unknown>>;
    const placed = Array.isArray(a.placements) && a.placements.includes('slot');
    if (!placed || a.active === false || (area === 'app' && a.surface === 'authoring')) {
      return [];
    }
    const key = String(a.key);
    return [
      {
        kind: 'component' as const,
        ref: key,
        label: String(a.displayName ?? key),
        ...(isObject(a.propsSchema) ? { paramsSchema: a.propsSchema as FormSchema } : {}),
      },
    ];
  });
}

/** A param bound to the route shows its binding; the generated control has no place for one. */
function RouteParam({ field }: { readonly field: FormField }): ReactNode {
  const t = useT();
  if (!isObject(field.value) || !Object.hasOwn(field.value, '$route')) {
    return field.control;
  }
  return (
    <div className="flex items-end gap-2 text-sm">
      <span className="flex-1">
        <span className="font-medium text-muted-fg text-xs">{field.label}</span>
        <span className="block font-mono">{JSON.stringify(field.value)}</span>
      </span>
      <Button variant="secondary" size="sm" onClick={() => field.onChange(undefined)}>
        {t('core.assignments.clearBinding')}
      </Button>
    </div>
  );
}

const enumOf = (schema: CollectionSchema, name: string): readonly string[] => {
  const values: unknown = schema.fields.find((field) => field.name === name)?.enum;
  return Array.isArray(values) ? values.filter((value): value is string => typeof value === 'string') : [];
};

/** The record slots the server has, in its order (R7). */
export const recordSlots = (schema: CollectionSchema | undefined): readonly string[] =>
  schema === undefined ? [] : enumOf(schema, 'slot').filter((slot) => !isShellSlot(slot));

export interface AssignmentFormProps {
  readonly collection: string;
  /** The definition of the assignments' own collection: its slots and areas. */
  readonly schema: CollectionSchema;
  /** The collection's stored rows, to reuse the one a page's key already has. */
  readonly rows: readonly Assignment[];
  /** The row to change, or null to add one. */
  readonly row: Assignment | null;
  readonly initialSlot: string;
  /** The label of a target by its value, for a row whose target is not offered any more. */
  readonly labelOf: (row: Assignment) => string;
  readonly onClose: () => void;
  readonly onSaved: () => Promise<void>;
  /** The row changed since it was read: nothing was written. */
  readonly onStale: () => Promise<void>;
}

export function AssignmentForm({
  collection,
  schema,
  rows,
  row,
  initialSlot,
  labelOf,
  onClose,
  onSaved,
  onStale,
}: AssignmentFormProps): ReactNode {
  const t = useT();
  const api = useApi();
  const [slot, setSlot] = useState(row?.slot ?? initialSlot);
  const [area, setArea] = useState<Area>(row?.area ?? 'app');
  const [profile, setProfile] = useState<Audience>(row?.profile ?? null);
  const [target, setTarget] = useState(targetValue(row?.target ?? null));
  const [params, setParams] = useState<Readonly<Record<string, unknown>>>(
    isObject(row?.target?.params) ? row.target.params : {},
  );
  const [title, setTitle] = useState(row?.title ?? '');
  const [order, setOrder] = useState(String(row?.sortOrder ?? 0));
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [summary, setSummary] = useState<string | null>(null);

  const kinds = takes(slot);
  const page = isPageSlot(slot);
  const profiles = useQuery({
    queryKey: ['assignment-profiles', api.slug],
    // A caller who may not read profiles assigns to everyone only (R15).
    queryFn: ({ signal }) => profileNames(api, { signal }).catch((): readonly string[] => []),
  });
  const choices = useQuery({
    queryKey: ['assignment-targets', api.slug, collection, slot, area],
    queryFn: async ({ signal }) => {
      const [views, components] = await Promise.all([
        kinds.views ? viewChoices(api, collection, slot, area, signal) : [],
        kinds.components ? componentChoices(api, area, signal) : [],
      ]);
      return { views, components };
    },
  });
  const views = choices.data?.views ?? [];
  const components = choices.data?.components ?? [];
  const chosen = [...views, ...components].find((choice) => targetValue(choice) === target);
  // The stored target stays selectable, whatever the lists hold now: Change must not lose it.
  const stored =
    row !== null && choices.data !== undefined && target === targetValue(row.target) && chosen === undefined;
  const people = useMemo(
    () => [...new Set([...(profiles.data ?? []), ...(row?.profile ? [row.profile] : [])])].sort(),
    [profiles.data, row],
  );
  /** The row a page's key already has (spec p8/38 R12): adding points that one at the target. */
  const existing =
    row === null && page
      ? assignmentFor(
          rows.filter((item) => item.slot === slot && item.area === area),
          profile,
        )
      : null;

  const choose = (change: () => void, resetTarget = true) => {
    change();
    setErrors({});
    setSummary(null);
    if (resetTarget && row === null) {
      setTarget('');
      setParams({});
    }
  };

  const save = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    const separator = target.indexOf(':');
    if (separator < 0) {
      setErrors({ target: t('core.assignments.targetRequired') });
      return;
    }
    const kind = target.slice(0, separator);
    const ref = target.slice(separator + 1);
    const keepsParams = kind === 'component' && (Object.keys(params).length > 0 || row?.target?.params !== undefined);
    const attributes = {
      area,
      profile,
      target: { kind, ref, ...(keepsParams ? { params: params as JsonParams } : {}) },
      ...(takesTitle(slot) ? { title: title === '' ? null : title } : {}),
      ...(page ? {} : { sortOrder: Number.parseInt(order, 10) || 0 }),
    };
    setBusy(true);
    setErrors({});
    setSummary(null);
    const assignments = records(api, SLOT_ASSIGNMENTS);
    try {
      const reused = row ?? existing;
      if (reused === null) {
        const name = await freeAssignmentName(api, { collection, area, slot, profile });
        await assignments.create({
          attributes: { name, slot: slot as 'detail.page', collection, ...attributes, active: true },
        });
      } else {
        await assignments.update(
          reused.id,
          { attributes: { ...attributes, ...(row === null ? { active: true } : {}) } },
          matching(reused),
        );
      }
      await onSaved();
    } catch (error) {
      if (classifyError(error) === 'stale-write') {
        await onStale();
        return;
      }
      setBusy(false);
      if (!isApiError(error)) {
        setSummary(t('core.assignments.refused'));
        return;
      }
      const found = fieldErrors(error);
      const shown = ['area', 'profile', 'target', 'title', 'sortOrder'];
      const at = Object.entries(found.fields).map(([key, messages]) => [key, messages.join(' ')] as const);
      setErrors(Object.fromEntries(at.filter(([key]) => shown.includes(key))));
      const rest = [...found.summary, ...at.filter(([key]) => !shown.includes(key)).map(([, message]) => message)];
      setSummary(
        rest.length > 0 ? rest.join(' ') : at.length > 0 ? null : (error.detail ?? t('core.assignments.refused')),
      );
    }
  };

  const slotLabel = (value: string): string => {
    const label = SLOT_LABELS[value];
    return label === undefined ? value : t(label);
  };
  const option = (choice: Choice) => (
    <option key={targetValue(choice)} value={targetValue(choice)}>
      {choice.label}
    </option>
  );
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) {
          onClose();
        }
      }}
      title={t(row === null ? 'core.assignments.addTitle' : 'core.assignments.changeTitle')}
      testId="assignment-dialog"
    >
      <form noValidate onSubmit={(event) => void save(event)} className="flex flex-col gap-4">
        {summary === null ? null : <ErrorMessage title={t('core.assignments.refused')} detail={summary} />}
        <Field id="assignment-slot" label={t('core.assignments.slot')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={slot}
              disabled={row !== null || busy}
              onChange={(event) => choose(() => setSlot(event.target.value))}
            >
              {[...new Set([...recordSlots(schema), slot])].map((value) => (
                <option key={value} value={value}>
                  {slotLabel(value)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id="assignment-profile" label={t('core.assignments.for')} error={errors.profile}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={profile ?? ''}
              disabled={busy}
              onChange={(event) =>
                choose(() => setProfile(event.target.value === '' ? null : event.target.value), false)
              }
            >
              <option value="">{t('core.assignments.everyone')}</option>
              {people.map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id="assignment-area" label={t('core.assignments.area')} error={errors.area}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={area}
              disabled={busy}
              onChange={(event) => choose(() => setArea(event.target.value as Area))}
            >
              {[...new Set([...enumOf(schema, 'area'), area])].map((value) => (
                <option key={value} value={value}>
                  {value === 'app'
                    ? t('core.assignments.areaApp')
                    : value === 'setup'
                      ? t('core.assignments.areaSetup')
                      : value}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        {choices.isError ? (
          <ErrorMessage
            detail={isApiError(choices.error) ? choices.error.detail : null}
            onRetry={() => void choices.refetch()}
            retryLabel={t('ui.error.retry')}
          />
        ) : choices.isPending ? (
          <Skeleton className="h-9 w-full" />
        ) : (
          <Field
            id="assignment-target"
            label={t('core.assignments.target')}
            required
            error={errors.target}
            description={
              views.length + components.length === 0
                ? t(page ? 'core.assignments.noPages' : 'core.assignments.noTargets')
                : existing?.active === true
                  ? t('core.assignments.replaces', { target: labelOf(existing) })
                  : undefined
            }
          >
            {(aria) => (
              <NativeSelect
                {...aria}
                value={target}
                disabled={busy}
                onChange={(event) => {
                  setTarget(event.target.value);
                  setParams(
                    row !== null && event.target.value === targetValue(row.target) && isObject(row.target?.params)
                      ? row.target.params
                      : {},
                  );
                  setErrors({});
                }}
              >
                <option value="">{t('core.assignments.choose')}</option>
                {stored && row !== null ? <option value={target}>{labelOf(row)}</option> : null}
                {views.length === 0 ? null : (
                  <optgroup label={t('core.assignments.views')}>{views.map(option)}</optgroup>
                )}
                {components.length === 0 ? null : (
                  <optgroup label={t('core.assignments.components')}>{components.map(option)}</optgroup>
                )}
              </NativeSelect>
            )}
          </Field>
        )}
        {chosen?.paramsSchema === undefined ? null : (
          <JsonSchemaForm
            key={target}
            schema={chosen.paramsSchema}
            value={params}
            onChange={setParams}
            idPrefix="assignment-param"
            disabled={busy}
            renderField={(field) => <RouteParam key={field.pointer} field={field} />}
          />
        )}
        {takesTitle(slot) ? (
          <Field id="assignment-title" label={t('core.assignments.tabTitle')} required error={errors.title}>
            {(aria) => (
              <Input {...aria} value={title} disabled={busy} onChange={(event) => setTitle(event.target.value)} />
            )}
          </Field>
        ) : null}
        {page ? null : (
          <Field id="assignment-order" label={t('core.assignments.order')} error={errors.sortOrder}>
            {(aria) => (
              <Input
                {...aria}
                type="number"
                step={1}
                value={order}
                disabled={busy}
                onChange={(event) => setOrder(event.target.value)}
              />
            )}
          </Field>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="secondary" disabled={busy} onClick={onClose}>
            {t('ui.dialog.cancel')}
          </Button>
          <Button type="submit" disabled={busy} aria-busy={busy || undefined} testId="assignment-save">
            {t('core.assignments.save')}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
