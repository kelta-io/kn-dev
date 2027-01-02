import type { FormulaEngine } from '@kn/formula';
import type { RenderModelRecordForm, RenderModelRecordListDisplay } from '@kn/protocol';
import {
  type CollectionSchema,
  type CollectionSchemaField,
  classifyError,
  fieldErrors,
  fieldValue,
  isApiError,
  type RecordWrite,
  recordWrite,
} from '@kn/sdk';
import { type RecordWithEtag, useCreateRecord, useUpdateRecord, validationWarnings } from '@kn/sdk/react';
import { Button, cn, ErrorMessage, Page, PageHeader, Skeleton, toast, useT, VisuallyHidden } from '@kn/ui';
import {
  type ComponentType,
  type MouseEvent,
  type ReactNode,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from 'react';
import { Controller, useForm } from 'react-hook-form';
import { BlockError } from './BlockError.tsx';
import { CoreFieldControl, controlId as coreControlId } from './CoreFieldControl.tsx';
import { failedClientRules, hasConditions, notApplying } from './clientRules.ts';
import { RouteLink, type RouteNames, useBlocks } from './context.tsx';
import { FieldControl, KeepsWhenBlank } from './FieldControl.tsx';
import { FieldValue } from './FieldValue.tsx';
import {
  type ControlValue,
  collectionLabel,
  companionValues,
  displayValue,
  fieldLabel,
  firstInvalidField,
  fromControlValue,
  isDerivedFixed,
  isEditable,
  type Renderer,
  toControlValue,
  visibleFields,
} from './fields.ts';
import { referenceOf, useCurrencies, useReferenceLabels, useRenderers } from './hooks.ts';
import { useSizeClass } from './layout/useSizeClass.ts';
import { DisplayValue } from './list/DisplayValue.tsx';
import { RecordConflictDialog } from './RecordConflictDialog.tsx';
import { useDetailRecord } from './RecordDetail.tsx';
import { RecordFormContext, RecordPageChildren, useRecordPage } from './record-page.tsx';
import { loadSharedFormula } from './view-runtime/formula.ts';
import type { ViewComponentProps } from './view-runtime/registry.tsx';
import { DrawerCloseContext } from './view-runtime/runtime.ts';
import { focusControl } from './web/focus.ts';

/**
 * What a field editor gets in place of the field's own control (kn-dev spec p5/05 C14): the form's
 * control value (a `JSON` field's is its text), the form's values and the change and blur calls.
 */
export interface FieldEditorProps {
  readonly id: string;
  readonly field: CollectionSchemaField;
  readonly value: ControlValue;
  readonly onChange: (value: ControlValue) => void;
  readonly onBlur: () => void;
  readonly error?: string | undefined;
  readonly disabled: boolean;
  /** The record's values with the form's current ones over them. */
  readonly recordValues: Readonly<Record<string, unknown>>;
}

/** A component that edits one field in place of its control (code only: a host maps keys to it). */
export type FieldEditor = ComponentType<FieldEditorProps>;

/**
 * Per field, options for its control: a reference's `filter` (spec p1/11, finding 20), `value`,
 * the field's starting value on a create in place of its default (kn-dev spec p5/10 C14), and an
 * `editor` a host passes in code (kn-dev spec p5/05 C14). The form's checks and save stay its own.
 */
export type FieldControlOptions = Readonly<
  Record<
    string,
    {
      readonly filter?: Readonly<Record<string, string>> | undefined;
      readonly value?: string | number | boolean | undefined;
      readonly editor?: FieldEditor | undefined;
    }
  >
>;

/** What a view host may do with a form (spec p2/29 `submitForm`, p2/41 drafts). Code only. */
export interface RecordFormControls {
  /** Takes the form's submit, resolved `true` once saved; returns its removal. */
  readonly bindSubmit?: ((submit: () => Promise<boolean>) => () => void) | undefined;
  /** Values typed before a close, shown again over the record's. */
  readonly draft?: Readonly<Record<string, unknown>> | undefined;
  readonly onDraft?: ((values: Readonly<Record<string, unknown>>) => void) | undefined;
}

/** What a host's own conflict prompt is told and may ask for (kn-dev spec p8/45 R4). */
export interface RecordFormConflictProps {
  readonly open: boolean;
  readonly busy: boolean;
  /** The edits go, and the form shows what was saved meanwhile. */
  readonly onUseTheirs: () => void;
  /** This person's changes are saved over the other version; what else changed there stays. */
  readonly onSaveMine: () => void;
  readonly onKeepEditing: () => void;
}

export interface RecordFormProps {
  readonly collection: string;
  /** The record to edit; without it the form creates one. */
  readonly id?: string | undefined;
  /** The sibling routes; default the host route's (`RecordPageProvider`). */
  readonly routes?: RouteNames | undefined;
  readonly fieldControls?: FieldControlOptions | undefined;
  readonly controls?: RecordFormControls | undefined;
  /**
   * The starting values of a create that the page's URL names (kn-dev spec p8/23 R12), by field name,
   * as the wire holds them. `fieldControls.<field>.value` wins; an edit ignores them. Code only.
   */
  readonly startValues?: Readonly<Record<string, unknown>> | undefined;
  /**
   * The record a create goes back to after its save, in place of the new record's page
   * (kn-dev spec p8/23 R12 `create-related`). `onSaved` wins over it.
   */
  readonly returnTo?: { readonly collection: string; readonly id: string } | undefined;
  /** A create's heading in place of "New {collection}" (kn-dev spec p8/43 R8). Code only. */
  readonly newTitle?: string | undefined;
  /** The shell reads it: a route asking for its slot assignments (spec p2/34 R19). */
  readonly slots?: boolean | undefined;
  /** Replaces the flat fields: `kn.record-section` and `kn.record-control` (spec p2/34 R11). */
  readonly sections?: ReactNode;
  /**
   * 1.6.0 (kn-dev spec p8/32 R1a): draft grids under the fields. A view draws them from the core's
   * model; this standalone block draws none.
   */
  readonly lines?: ReactNode;
  /**
   * 1.4.0 (kn-dev spec p8/16 R22): a view state each save writes the saved record's id to; only on
   * the view path, where the core keeps the state.
   */
  readonly savedState?: string | undefined;
  /**
   * 1.4.0 (kn-dev spec p8/16 R21, R23): the form saved a record. Given, it replaces the navigation
   * to `routes.detail`; the saved toast still shows.
   */
  readonly onSaved?: ((payload: { readonly id: string; readonly created: boolean }) => void) | undefined;
  /**
   * Kn-dev spec p2/19 R14: told whether the form holds unsaved changes, on every change, `false`
   * just before a successful save moves on and when the form unmounts, so a host can guard
   * navigation away from unsaved input. Code only.
   */
  readonly onDirtyChange?: ((dirty: boolean) => void) | undefined;
  /**
   * Kn-dev spec p8/45 R4: the prompt of an edit that met a newer version, in place of
   * `RecordConflictDialog`. Code only.
   */
  readonly ConflictPrompt?: ComponentType<RecordFormConflictProps> | undefined;
}

/**
 * Create or edit a record (spec p1/11 → Record form): one `FieldControl` per editable field
 * (`form-fields`, `field-<name>`), client checks from the field definition, server errors at
 * their fields and the rest in a summary (`role="alert"`, linking to the fields), `save-button`
 * and `cancel-button`. Create `POST`s, edit `PATCH`es the changed fields with `If-Match`; `409`
 * `STALE_WRITE` opens `record-conflict-dialog`. A field the `sections` leave out keeps its value.
 * The definition's client rules (spec p2/26) are checked on submit: an `ERROR` shows at its field
 * or in the summary and sends nothing; a `WARNING`, also the server's, shows as a toast. A field
 * whose `applicableWhen` is false or blank on the form's values (kn-dev spec p8/13 R17–R19) is not
 * drawn, is not checked, is left out of a create and, on an edit, is sent as `null` when the record
 * holds a value for it, with a notice in `form-fields` as soon as it stops applying. A derived
 * field the user cannot edit (kn-dev spec p8/16 R20) is shown read-only (`field-<name>-value`) with
 * its stored value and never sent: the server derives it. The live preview of a derivation is the
 * shared core's (`RecordFormNode`).
 */
export function RecordForm({
  collection,
  id,
  routes,
  fieldControls,
  controls,
  startValues,
  returnTo,
  newTitle,
  sections,
  onSaved,
  onDirtyChange,
  ConflictPrompt,
}: RecordFormProps): ReactNode {
  const t = useT();
  const page = useRecordPage();
  const { schema, record, include } = useDetailRecord(collection, id);
  const renderers = useRenderers();
  const conditions = useConditionEngine(schema.data);
  if (schema.isError || record.isError) {
    return (
      <Page testId="record-form">
        {schema.isError ? (
          <BlockError error={schema.error} onRetry={() => void schema.refetch()} what="collection" />
        ) : (
          <BlockError error={record.error} onRetry={() => void record.refetch()} what="record" />
        )}
      </Page>
    );
  }
  if (
    schema.data === undefined ||
    (id !== undefined && record.data === undefined) ||
    !renderers.ready ||
    conditions === undefined
  ) {
    return (
      <Page testId="record-form" aria-busy="true">
        <VisuallyHidden>{t('blocks.form.loading')}</VisuallyHidden>
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-64 w-full" />
      </Page>
    );
  }
  return (
    <RecordFormBody
      key={`${collection}:${id ?? ''}`}
      collection={collection}
      routes={routes ?? page.routes ?? NO_ROUTES}
      fieldControls={fieldControls ?? {}}
      controls={controls}
      startValues={startValues}
      returnTo={returnTo}
      newTitle={newTitle}
      sections={sections}
      onSaved={onSaved}
      onDirtyChange={onDirtyChange}
      ConflictPrompt={ConflictPrompt}
      schema={schema.data}
      conditions={conditions}
      include={include}
      loaded={id === undefined ? null : (record.data ?? null)}
      reload={async () => (await record.refetch()).data ?? null}
    />
  );
}

/**
 * The formula engine a form with conditional fields needs (kn-dev spec p8/13 R17): `undefined`
 * while it loads, `null` when no field has a condition or it failed to load (every field then
 * applies and the server decides).
 */
function useConditionEngine(schema: CollectionSchema | undefined): FormulaEngine | null | undefined {
  const needed = schema !== undefined && hasConditions(schema);
  const [engine, setEngine] = useState<FormulaEngine | null | undefined>(undefined);
  useEffect(() => {
    if (!needed) {
      return;
    }
    let live = true;
    loadSharedFormula().then(
      (loaded) => {
        if (live) setEngine(loaded);
      },
      () => {
        if (live) setEngine(null);
      },
    );
    return () => {
      live = false;
    };
  }, [needed]);
  return needed ? engine : null;
}

type FormValues = Record<string, ControlValue>;

const NOTHING: readonly string[] = [];

function isBlank(value: unknown): boolean {
  return value === null || value === undefined || value === '' || (Array.isArray(value) && value.length === 0);
}

const NO_ROUTES: Partial<RouteNames> = {};

interface BodyProps {
  readonly collection: string;
  readonly routes: Partial<RouteNames>;
  readonly fieldControls: FieldControlOptions;
  readonly controls: RecordFormControls | undefined;
  readonly startValues: RecordFormProps['startValues'];
  readonly returnTo: RecordFormProps['returnTo'];
  readonly newTitle: string | undefined;
  readonly sections: ReactNode;
  readonly onSaved: RecordFormProps['onSaved'];
  readonly onDirtyChange: RecordFormProps['onDirtyChange'];
  readonly ConflictPrompt: RecordFormProps['ConflictPrompt'];
  readonly schema: CollectionSchema;
  /** The engine that evaluates the fields' conditions; null when every field applies. */
  readonly conditions: FormulaEngine | null;
  /** The record being edited, with its `ETag`; null on create. */
  readonly loaded: RecordWithEtag | null;
  readonly include: readonly string[];
  readonly reload: () => Promise<RecordWithEtag | null>;
}

/** A field's entry of `dirtyFields`: `true`, or per part for a control with several inputs. */
function isDirty(entry: unknown): boolean {
  return entry === true || (typeof entry === 'object' && entry !== null && Object.values(entry).some(isDirty));
}

function controlId(name: string): string {
  return `record-field-${name}`;
}

function RecordFormBody({
  collection,
  routes,
  fieldControls,
  controls,
  startValues,
  returnTo,
  newTitle,
  sections,
  onSaved,
  onDirtyChange,
  ConflictPrompt,
  schema,
  conditions,
  loaded,
  include,
  reload,
}: BodyProps): ReactNode {
  const t = useT();
  const page = useRecordPage();
  const { navigation, permissions } = useBlocks();
  const { rendererOf, companionsOf, storageTypeOf } = useRenderers();
  const mode = loaded === null ? 'create' : 'update';
  const visible = useMemo(() => visibleFields(schema, permissions), [schema, permissions]);
  const fields = useMemo(
    () => visible.filter((field) => isEditable(field, schema, permissions, mode)),
    [visible, schema, permissions, mode],
  );
  // The served currencies, read only where the form edits a money field (spec p10/03 R33).
  const currencies = useCurrencies({ enabled: fields.some((field) => rendererOf(field) === 'money') });
  // Kn-dev spec p8/16 R20: drawn read-only in the flat form, never part of the write.
  const derivedFixed = useMemo(() => visible.filter((field) => isDerivedFixed(field)), [visible]);
  const records = useMemo(() => (loaded === null ? [] : [loaded.record]), [loaded]);
  const references = useReferenceLabels(visible, records, loaded?.included, include);
  const valuesOf = (current: RecordWithEtag | null): FormValues =>
    Object.fromEntries(
      fields.map((field) => [
        field.name,
        toControlValue(
          rendererOf(field),
          current === null
            ? (fieldControls[field.name]?.value ?? startValues?.[field.name] ?? field.default)
            : fieldValue(current.record, field.name),
          companionValues(field, companionsOf(field), current?.record.attributes),
        ),
      ]),
    );
  // Focus after a failed save is the form's own (R19): RHF's would need a ref per input.
  const form = useForm<FormValues>({ defaultValues: valuesOf(loaded), shouldFocusError: false });
  // A host's draft: what the user typed before a close, offered back on mount.
  // biome-ignore lint/correctness/useExhaustiveDependencies: once per mounted form; the draft is only a starting point
  useEffect(() => {
    for (const field of fields) {
      const value = controls?.draft?.[field.name];
      if (value !== undefined) {
        form.setValue(field.name, value as ControlValue, { shouldDirty: true });
      }
    }
    if (controls?.onDraft === undefined) {
      return;
    }
    const subscription = form.watch((values) => {
      controls.onDraft?.(values);
    });
    return () => subscription.unsubscribe();
  }, []);
  const defaults = useMemo(
    () => Object.fromEntries(schema.fields.map((field) => [field.name, field.default])),
    [schema],
  );
  const watched = form.watch();
  // An immutable reference is not in the form on an edit, and an editor may still need it (kn-dev
  // spec p8/40 R4: a list view's columns are its collection's fields).
  const heldReferences = useMemo(
    () =>
      loaded === null
        ? {}
        : Object.fromEntries(
            schema.fields.flatMap((field) => {
              const id = field.reference === undefined ? undefined : fieldValue(loaded.record, field.name);
              return typeof id === 'string' ? [[field.name, id]] : [];
            }),
          ),
    [schema, loaded],
  );
  const recordValues = { ...defaults, ...loaded?.record.attributes, ...heldReferences, ...watched };
  // Kn-dev spec p8/13 R17: the fields that do not apply to the form's values, on every change.
  const off =
    conditions === null
      ? NOTHING
      : notApplying({ engine: conditions, schema, values: ruleValues(watched, NOTHING), storageTypeOf });
  const applying = fields.filter((field) => !off.includes(field.name));
  // R19: on an edit, the fields that stopped applying while the record holds a value for them. A
  // write-only value is never read: it counts as held while its condition held on the record.
  const storedOff = useMemo(
    () =>
      conditions === null || loaded === null
        ? NOTHING
        : notApplying({
            engine: conditions,
            schema,
            values: Object.fromEntries(
              schema.fields.map((field) => [field.name, fieldValue(loaded.record, field.name) ?? null]),
            ),
            storageTypeOf,
          }),
    [conditions, loaded, schema, storageTypeOf],
  );
  const clears =
    loaded === null
      ? []
      : fields.filter(
          (field) =>
            off.includes(field.name) &&
            (field.writeOnly === true
              ? !storedOff.includes(field.name)
              : !isBlank(fieldValue(loaded.record, field.name))),
        );
  const offNow = useRef(off);
  offNow.current = off;
  const create = useCreateRecord(collection);
  const update = useUpdateRecord(collection);
  const [summary, setSummary] = useState<readonly string[]>([]);
  const [failure, setFailure] = useState<unknown>(null);
  const [conflict, setConflict] = useState(false);
  const [reloading, setReloading] = useState(false);

  function check(field: CollectionSchemaField, renderer: Renderer, value: ControlValue): true | string {
    if (keepsBlank(field, value)) {
      return true;
    }
    const converted = fromControlValue(field, renderer, value, t, storageTypeOf(field), currencies);
    return converted.ok ? true : converted.error;
  }

  /** On an edit a blank write-only field keeps its stored value: it is neither checked nor sent. */
  function keepsBlank(field: CollectionSchemaField, value: ControlValue | undefined): boolean {
    return mode !== 'create' && field.writeOnly === true && (value === null || value === undefined || value === '');
  }

  /** The write of the form's values: references as relationships (`recordWrite`). */
  function writeOf(values: FormValues): RecordWrite {
    const dirty = form.formState.dirtyFields;
    const attributes: Record<string, unknown> = {};
    // A field that does not apply is left out of a create, and cleared on an edit (R19).
    for (const field of applying) {
      const converted = fromControlValue(
        field,
        rendererOf(field),
        values[field.name] ?? null,
        t,
        storageTypeOf(field),
        currencies,
      );
      if (!converted.ok) {
        continue;
      }
      // Create: an empty field is left out (the server applies its default). Edit: changed fields only.
      if (mode === 'create') {
        if (converted.value !== null) {
          attributes[field.name] = converted.value;
        }
        for (const [name, value] of Object.entries(converted.companions ?? {})) {
          if (value !== null) {
            attributes[name] = value;
          }
        }
      } else if (isDirty(dirty[field.name]) && !keepsBlank(field, values[field.name])) {
        attributes[field.name] = converted.value;
        Object.assign(attributes, converted.companions);
      }
    }
    for (const field of clears) {
      attributes[field.name] = null;
    }
    return recordWrite(fields, attributes);
  }

  function showErrors(error: unknown): void {
    const kind = classifyError(error);
    if (kind === 'stale-write') {
      setConflict(true);
      return;
    }
    if (kind === 'read-only') {
      toast(isApiError(error) && error.detail !== null ? error.detail : t('blocks.error.title'), 'danger');
      return;
    }
    if ((kind === 'field-errors' || kind === 'unique-violation') && isApiError(error)) {
      const found = fieldErrors(error);
      const rest = [...found.summary];
      for (const [name, messages] of Object.entries(found.fields)) {
        if (applying.some((field) => field.name === name)) {
          form.setError(name, { type: 'server', message: messages.join(' ') });
        } else {
          rest.push(...messages);
        }
      }
      // A unique violation without a pointer names its field in `meta.field`.
      const named = error.errors[0]?.meta?.field;
      if (kind === 'unique-violation' && Object.keys(found.fields).length === 0 && typeof named === 'string') {
        if (applying.some((field) => field.name === named)) {
          form.setError(named, { type: 'server', message: error.detail ?? '' });
          rest.length = 0;
        }
      }
      setSummary(rest);
      return;
    }
    setFailure(error);
  }

  function afterSave(id: string, created: boolean, values: FormValues): void {
    // Saved: nothing is unsaved now, before any navigation a host's guard would weigh (R14).
    form.reset(values);
    dirtyReport.current?.(false);
    if (onSaved !== undefined) {
      toast(t('blocks.form.saved'), 'success');
      onSaved({ id, created });
    } else if (routes.detail !== undefined) {
      if (created && returnTo !== undefined) {
        // The page it goes back to does not show the new record, so say it was saved.
        toast(t('blocks.form.saved'), 'success');
        navigation.navigate(routes.detail, { collection: returnTo.collection, id: returnTo.id });
      } else {
        navigation.navigate(routes.detail, { collection, id });
      }
    } else {
      toast(t('blocks.form.saved'), 'success');
    }
  }

  /**
   * The record stage 8a will see: the loaded record merged with the form (spec p2/26), the fields
   * that do not apply blank (kn-dev spec p8/13 R19).
   */
  function ruleValues(values: FormValues, blank: readonly string[]): Record<string, unknown> {
    const merged: Record<string, unknown> = {};
    for (const field of schema.fields) {
      merged[field.name] = loaded === null ? (field.default ?? null) : (fieldValue(loaded.record, field.name) ?? null);
    }
    for (const field of fields) {
      const converted = fromControlValue(
        field,
        rendererOf(field),
        values[field.name] ?? null,
        t,
        storageTypeOf(field),
        currencies,
      );
      if (converted.ok) {
        merged[field.name] = converted.value;
      }
    }
    for (const name of blank) {
      merged[name] = null;
    }
    return merged;
  }

  /** Reports the client rules that fail: `null` when an `ERROR` holds the request, else the rules shown. */
  async function refusedByRules(values: FormValues): Promise<ReadonlySet<string> | null> {
    const failures = await failedClientRules({
      schema,
      values: ruleValues(values, off),
      create: loaded === null,
      storageTypeOf,
    });
    const refusals = failures.filter((failure) => failure.severity === 'ERROR');
    if (refusals.length > 0) {
      const rest: string[] = [];
      for (const { field, message } of refusals) {
        if (field !== null && applying.some((editable) => editable.name === field)) {
          form.setError(field, { type: 'rule', message });
        } else {
          rest.push(message);
        }
      }
      setSummary(rest);
      return null;
    }
    for (const { message } of failures) {
      toast(message);
    }
    return new Set(failures.map((failure) => failure.rule));
  }

  /** The server's warnings, but for those the client has shown. */
  function showWarnings(warnings: readonly { rule: string; message: string }[], shown: ReadonlySet<string>): void {
    for (const { rule, message } of warnings) {
      if (!shown.has(rule)) {
        toast(message);
      }
    }
  }

  /** Each control's element, by field name: the web renderer's handle for moving focus (R19). */
  const handles = useRef(new Map<string, HTMLElement>());

  /** After a failed save: the first field in form order with an error gets focus (R19). */
  const [focusTarget, setFocusTarget] = useState<{ readonly name: string } | null>(null);
  function focusFirstInvalid(): void {
    const name = firstInvalidField(
      applying.map((field) => field.name),
      (candidate) => form.getFieldState(candidate).invalid,
    );
    if (name !== null) {
      setFocusTarget({ name });
    }
  }
  const submitting = form.formState.isSubmitting;
  // The controls are disabled while the save runs: focus moves once they are enabled again.
  useEffect(() => {
    if (focusTarget !== null && !submitting) {
      focusControl(handles.current.get(focusTarget.name), controlId(focusTarget.name));
      setFocusTarget(null);
    }
  }, [focusTarget, submitting]);

  // Kn-dev spec p2/19 R14: the host hears whether input is unsaved; an unmounted form holds none.
  const formDirty = form.formState.isDirty;
  const dirtyReport = useRef(onDirtyChange);
  dirtyReport.current = onDirtyChange;
  useEffect(() => {
    dirtyReport.current?.(formDirty);
  }, [formDirty]);
  useEffect(() => () => dirtyReport.current?.(false), []);

  const saved = useRef(false);
  /** The version the next save goes over, when it is newer than the one the form was opened on. */
  const newer = useRef<RecordWithEtag | null>(null);
  const onSubmit = form.handleSubmit(async (values) => {
    const over = newer.current ?? loaded;
    newer.current = null;
    setSummary([]);
    setFailure(null);
    const shown = await refusedByRules(values);
    if (shown === null) {
      focusFirstInvalid();
      return;
    }
    try {
      if (loaded === null) {
        const created = await create.mutateAsync(writeOf(values));
        saved.current = true;
        showWarnings(validationWarnings(created.data), shown);
        afterSave(created.data.data.id, true, values);
        return;
      }
      const write = writeOf(values);
      if (Object.keys(write.attributes).length > 0 || Object.keys(write.relationships ?? {}).length > 0) {
        const updated = await update.mutateAsync({
          id: loaded.record.id,
          ...write,
          ifMatch: over?.etag ?? loaded.etag,
        });
        showWarnings(updated.warnings ?? [], shown);
      }
      saved.current = true;
      afterSave(loaded.record.id, false, values);
    } catch (error) {
      showErrors(error);
      focusFirstInvalid();
    }
  }, focusFirstInvalid);

  const submit = useRef(onSubmit);
  submit.current = onSubmit;
  const bindSubmit = controls?.bindSubmit;
  useEffect(
    () =>
      bindSubmit?.(async () => {
        saved.current = false;
        await submit.current();
        return saved.current;
      }),
    [bindSubmit],
  );

  async function reloadLatest(): Promise<void> {
    setReloading(true);
    try {
      const latest = await reload();
      form.reset(valuesOf(latest));
      setSummary([]);
      setFailure(null);
      setConflict(false);
    } finally {
      setReloading(false);
    }
  }

  /** The same changes over the version that was saved meanwhile. */
  async function saveMine(): Promise<void> {
    setReloading(true);
    try {
      const latest = await reload();
      if (latest !== null) {
        form.reset(valuesOf(latest), { keepDirtyValues: true });
        newer.current = latest;
      }
      setConflict(false);
    } finally {
      setReloading(false);
    }
    await submit.current();
  }

  const errors = form.formState.errors;
  const fieldProblems = applying.flatMap((field) => {
    const error = errors[field.name];
    const message = error?.message;
    if (typeof message !== 'string' || message === '') {
      return [];
    }
    // A client check names its field; a server detail may not.
    return [{ field, message: error?.type === 'server' ? `${fieldLabel(field)}: ${message}` : message }];
  });
  const showSummary = form.formState.submitCount > 0 && (fieldProblems.length > 0 || summary.length > 0);

  function focusField(event: MouseEvent<HTMLAnchorElement>, name: string): void {
    event.preventDefault();
    focusControl(handles.current.get(name), controlId(name));
  }

  /** A derived field the user cannot edit: its stored value, read-only (R20). */
  function shownValue(field: CollectionSchemaField): ReactNode {
    return (
      <dl key={field.name} data-testid={`field-${field.name}-value`} className="m-0 flex min-w-0 flex-col gap-1">
        <dt className="font-medium text-muted-fg text-xs">{fieldLabel(field)}</dt>
        <dd className="m-0 min-w-0 text-fg">
          <FieldValue
            field={field}
            value={loaded === null ? null : fieldValue(loaded.record, field.name)}
            reference={loaded === null ? undefined : referenceOf(references, field, loaded.record)}
            attributes={loaded?.record.attributes}
          />
        </dd>
      </dl>
    );
  }

  function control(field: CollectionSchemaField, editor?: FieldEditor): ReactNode {
    const renderer = rendererOf(field);
    const Editor = editor ?? fieldControls[field.name]?.editor;
    return (
      <div
        key={field.name}
        className="contents"
        ref={(element) => {
          if (element === null) {
            handles.current.delete(field.name);
          } else {
            handles.current.set(field.name, element);
          }
        }}
      >
        {controller(field, renderer, Editor)}
      </div>
    );
  }

  function controller(field: CollectionSchemaField, renderer: Renderer, Editor: FieldEditor | undefined): ReactNode {
    return (
      <Controller
        control={form.control}
        name={field.name}
        rules={{ validate: (value) => offNow.current.includes(field.name) || check(field, renderer, value) }}
        render={({ field: input, fieldState }) => (
          <KeepsWhenBlank.Provider value={mode !== 'create'}>
            {Editor !== undefined ? (
              <Editor
                id={controlId(field.name)}
                field={field}
                recordValues={recordValues}
                value={input.value ?? null}
                onChange={input.onChange}
                onBlur={input.onBlur}
                error={fieldState.error?.message}
                disabled={form.formState.isSubmitting}
              />
            ) : (
              <FieldControl
                id={controlId(field.name)}
                field={field}
                recordValues={recordValues}
                value={input.value ?? null}
                onChange={input.onChange}
                onBlur={input.onBlur}
                error={fieldState.error?.message}
                filter={fieldControls[field.name]?.filter}
                disabled={form.formState.isSubmitting}
                recordId={loaded?.record.id}
              />
            )}
          </KeepsWhenBlank.Provider>
        )}
      />
    );
  }

  const notices = clears.map((field) => ({
    field: field.name,
    text: t('blocks.form.notApplicable', { field: fieldLabel(field) }),
  }));
  const cancelRoute = loaded === null ? routes.list : routes.detail;
  return (
    <Page testId="record-form">
      <PageHeader
        title={
          loaded === null
            ? (newTitle ?? t('blocks.form.newTitle', { collection: collectionLabel(schema) }))
            : t('blocks.form.editTitle', { name: displayValue(loaded.record, schema) })
        }
      />
      {failure === null ? null : (
        <ErrorMessage
          title={classifyError(failure) === 'busy' ? t('blocks.error.busy') : t('blocks.error.title')}
          detail={isApiError(failure) ? failure.detail : null}
          requestId={isApiError(failure) ? failure.requestId : null}
        />
      )}
      {showSummary ? (
        <div role="alert" className="flex flex-col gap-2 rounded-lg border border-danger p-4 text-fg text-sm">
          <p className="m-0 font-medium">{t('blocks.form.summary')}</p>
          <ul className="m-0 flex list-disc flex-col gap-1 pl-5">
            {fieldProblems.map(({ field, message }) => (
              <li key={field.name}>
                <a
                  href={`#${controlId(field.name)}`}
                  onClick={(event) => focusField(event, field.name)}
                  className="text-danger underline"
                >
                  {message}
                </a>
              </li>
            ))}
            {summary.map((message) => (
              <li key={message}>{message}</li>
            ))}
          </ul>
        </div>
      ) : null}
      <form noValidate onSubmit={(event) => void onSubmit(event)} className="kn-record-form flex flex-col gap-4">
        <RecordFormContext.Provider
          value={{
            schema,
            visible,
            editable: fields,
            notApplicable: off,
            record: loaded?.record ?? null,
            references,
            control,
          }}
        >
          <RecordPageChildren>
            {sections === undefined ? (
              <div data-testid="form-fields" className="grid gap-3 sm:max-w-3xl">
                <FormNotices notices={notices} />
                {visible.map((field) =>
                  applying.includes(field)
                    ? control(field)
                    : derivedFixed.includes(field) && !off.includes(field.name)
                      ? shownValue(field)
                      : null,
                )}
              </div>
            ) : (
              <div data-testid="form-fields" className="flex flex-col gap-4">
                <FormNotices notices={notices} />
                {sections}
              </div>
            )}
            {page.sections}
          </RecordPageChildren>
        </RecordFormContext.Provider>
        <div className="kn-form-actions flex gap-2">
          {schema.readOnly ? null : (
            <Button
              type="submit"
              testId="save-button"
              disabled={form.formState.isSubmitting}
              aria-busy={form.formState.isSubmitting || undefined}
            >
              {t('blocks.form.save')}
            </Button>
          )}
          {cancelRoute === undefined ? null : (
            <Button asChild variant="secondary" testId="cancel-button">
              <RouteLink
                route={cancelRoute}
                params={loaded === null ? { collection } : { collection, id: loaded.record.id }}
              >
                {t('blocks.form.cancel')}
              </RouteLink>
            </Button>
          )}
        </div>
      </form>
      {ConflictPrompt === undefined ? (
        <RecordConflictDialog
          open={conflict}
          busy={reloading}
          onKeepEditing={() => setConflict(false)}
          onReload={() => void reloadLatest()}
        />
      ) : (
        <ConflictPrompt
          open={conflict}
          busy={reloading}
          onUseTheirs={() => void reloadLatest()}
          onSaveMine={() => void saveMine()}
          onKeepEditing={() => setConflict(false)}
        />
      )}
    </Page>
  );
}

/**
 * The form's fields and, beside them when the form itself is wide, its side column (kn-dev spec
 * p8/36 R42). A component of its own: the size is measured from its first commit, and the form's
 * first commits are its loading state.
 */
function FormColumns({ side, children }: { readonly side: boolean; readonly children: ReactNode }): ReactNode {
  const [measured, size] = useSizeClass<HTMLDivElement>();
  return (
    <div
      ref={measured}
      data-size={size}
      className={cn('grid min-w-0 gap-4', side && size === 'expanded' && 'grid-cols-[minmax(0,1fr)_20rem] items-start')}
    >
      {children}
    </div>
  );
}

/**
 * `kn.record-form` in a view (kn-dev spec p2/46 R46): the form drawn from the shared core's model.
 * The core holds the values, runs the checks and the client rules, saves, maps the server's
 * errors, opens the conflict and names the first invalid field (the `focus` effect, which the
 * host moves to the control with id `record-field-<field>` under this node). The block reports
 * `change {field, value}`, `search {field, text}`, `submit`, `focusField {field}` (a summary link),
 * `keepEditing`, `reloadRecord` and `retry`. Same DOM as `RecordForm`: `record-form`, `form-fields`, `field-<name>`,
 * `save-button`, `cancel-button`, the summary (`role="alert"`) and `record-conflict-dialog`.
 */
export function RecordFormNode({ model, slots, dispatch }: ViewComponentProps<RenderModelRecordForm>): ReactNode {
  const closeDrawer = useContext(DrawerCloseContext);
  const page = useRecordPage();
  const { fallbacks } = useBlocks();
  const root = useRef<HTMLDivElement>(null);
  if (model === undefined || model.status === 'loading') {
    return (
      <Page testId="record-form" aria-busy="true">
        <VisuallyHidden>{model?.loadingText ?? ''}</VisuallyHidden>
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-64 w-full" />
      </Page>
    );
  }
  if (model.status === 'error') {
    const error: NonNullable<RenderModelRecordForm['error']> = model.error ?? { what: 'collection' };
    return (
      <Page testId="record-form">
        {error.status === 403 ? (
          <fallbacks.Forbidden />
        ) : error.status === 404 ? (
          <fallbacks.NotFound what={error.what === 'collection' ? 'collection' : 'record'} />
        ) : (
          <NodeError error={error} onRetry={() => dispatch('retry')} />
        )}
      </Page>
    );
  }
  function focusField(event: MouseEvent<HTMLAnchorElement>, field: string): void {
    event.preventDefault();
    // The core opens a collapsed section around the field, then asks the host for the focus.
    dispatch('focusField', { field });
  }
  const sections = slots.sections;
  // Kn-dev spec p8/36 R42: beside the fields when the form's own width is `expanded`, else under them.
  const side = model.summaryCard !== undefined || model.rail === true;
  return (
    <Page testId="record-form">
      <PageHeader title={model.title ?? ''} />
      {model.failure === undefined ? null : (
        <ErrorMessage title={model.failure.title} detail={model.failure.detail} requestId={model.failure.requestId} />
      )}
      {model.summary === undefined ? null : (
        <div role="alert" className="flex flex-col gap-2 rounded-lg border border-danger p-4 text-fg text-sm">
          <p className="m-0 font-medium">{model.summary.title}</p>
          <ul className="m-0 flex list-disc flex-col gap-1 pl-5">
            {model.summary.items.map(({ field, text }) => (
              <li key={`${field ?? ''}:${text}`}>
                {field === null ? (
                  text
                ) : (
                  <a
                    href={`#${coreControlId(field)}`}
                    onClick={(event) => focusField(event, field)}
                    className="text-danger underline"
                  >
                    {text}
                  </a>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
      <form
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          dispatch('submit');
        }}
        className="kn-record-form flex flex-col gap-4"
      >
        <FormColumns side={side}>
          <div ref={root} className="contents">
            <RecordPageChildren>
              <div className="flex min-w-0 flex-col gap-4">
                {sections === undefined ? (
                  <div data-testid="form-fields" className="grid gap-3 sm:max-w-3xl">
                    <FormNotices notices={model.notices} />
                    {(model.fields ?? []).map((control) => (
                      <CoreFieldControl key={control.field} control={control} dispatch={dispatch} />
                    ))}
                  </div>
                ) : (
                  <div data-testid="form-fields" className="flex flex-col gap-4">
                    <FormNotices notices={model.notices} />
                    {sections}
                  </div>
                )}
                {page.sections}
                {slots.lines}
              </div>
              {side ? (
                <aside data-testid="form-rail" aria-label={model.railLabel} className="flex min-w-0 flex-col gap-3">
                  {model.summaryCard === undefined ? null : <SummaryCard card={model.summaryCard} />}
                  {slots.rail}
                </aside>
              ) : null}
            </RecordPageChildren>
          </div>
        </FormColumns>
        {model.blocked === undefined ? null : (
          <p role="status" data-testid="form-blocked" className="m-0 text-muted-fg text-sm">
            {model.blocked}
          </p>
        )}
        <div className="kn-form-actions flex gap-2">
          {model.saveLabel === undefined ? null : (
            <Button
              type="submit"
              testId="save-button"
              disabled={model.saving === true || model.blocked !== undefined}
              aria-busy={model.saving === true || undefined}
            >
              {model.saveLabel}
            </Button>
          )}
          {model.cancel === undefined || model.cancel === null ? null : 'close' in model.cancel ? (
            <Button variant="secondary" testId="cancel-button" onClick={() => closeDrawer?.()}>
              {model.cancel.label}
            </Button>
          ) : (
            <Button asChild variant="secondary" testId="cancel-button">
              <RouteLink route={model.cancel.link.route} params={model.cancel.link.params}>
                {model.cancel.label}
              </RouteLink>
            </Button>
          )}
        </div>
      </form>
      <RecordConflictDialog
        open={model.conflict !== undefined}
        busy={model.conflict?.busy === true}
        copy={model.conflict}
        onKeepEditing={() => dispatch('keepEditing')}
        onReload={() => dispatch('reloadRecord')}
      />
    </Page>
  );
}

/**
 * The side column's summary (kn-dev spec p8/36 R43): the core's live values and the grids' totals.
 * No live region: the fields and grids it repeats already speak.
 */
function SummaryCard({ card }: { readonly card: NonNullable<RenderModelRecordForm['summaryCard']> }): ReactNode {
  const id = useId();
  const line = (label: string, value: RenderModelRecordListDisplay, testId?: string): ReactNode => (
    <div key={label} data-testid={testId} className="flex items-baseline justify-between gap-3">
      <dt className="text-muted-fg">{label}</dt>
      <dd className="m-0 min-w-0 text-end text-fg tabular-nums [overflow-wrap:anywhere]">
        <DisplayValue value={value} />
      </dd>
    </div>
  );
  return (
    <section
      data-testid="form-summary-card"
      aria-labelledby={id}
      className="flex flex-col gap-3 rounded-lg border border-border bg-surface p-4 text-sm"
    >
      <h2 id={id} className="m-0 font-semibold text-sm">
        {card.title}
      </h2>
      {card.fields.length === 0 ? null : (
        <dl className="m-0 flex flex-col gap-1.5">
          {card.fields.map(({ field, label, value }) => line(label, value, `form-summary-${field}`))}
        </dl>
      )}
      {(card.totals ?? []).map((grid, index) => (
        <div
          // biome-ignore lint/suspicious/noArrayIndexKey: the form's grids keep their order, and a title may repeat
          key={index}
          data-testid="form-summary-totals"
          className="flex flex-col gap-1.5 border-border border-t pt-3"
        >
          <p className="m-0 flex justify-between gap-3 font-medium">
            <span>{grid.title}</span>
            {grid.count === undefined ? null : <span className="font-normal text-muted-fg">{grid.count}</span>}
          </p>
          <dl className="m-0 flex flex-col gap-1.5">{grid.items.map(({ label, value }) => line(label, value))}</dl>
        </div>
      ))}
    </section>
  );
}

/**
 * The fields an edit's save will clear because they stopped applying (kn-dev spec p8/13 R19), shown
 * as soon as they stop applying, before the save is sent.
 */
function FormNotices({ notices }: { readonly notices: RenderModelRecordForm['notices'] }): ReactNode {
  if (notices === undefined || notices.length === 0) return null;
  return (
    <div
      role="status"
      data-testid="form-notices"
      className="flex flex-col gap-1 rounded-lg border border-warning p-3 text-fg text-sm"
    >
      {notices.map(({ field, text }) => (
        <p key={field} className="m-0">
          {text}
        </p>
      ))}
    </div>
  );
}

/** A failed read no fallback page explains: the busy or generic title, the detail and the request id. */
function NodeError({
  error,
  onRetry,
}: {
  readonly error: NonNullable<RenderModelRecordForm['error']>;
  readonly onRetry: () => void;
}): ReactNode {
  const t = useT();
  const busy = error.status === 503;
  return (
    <ErrorMessage
      title={busy ? t('blocks.error.busy') : t('blocks.error.title')}
      detail={busy ? null : (error.detail ?? null)}
      requestId={error.requestId ?? null}
      onRetry={onRetry}
    />
  );
}
