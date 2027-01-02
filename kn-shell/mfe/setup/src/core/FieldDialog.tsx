// The field dialog (spec p1/11 → Collection wizard), shared by the wizard and the collection
// detail: Display name, Name (a new field's follows the display name until it is typed, kn-dev
// spec p8/43 R24), Type (a native select over the active `field-types`: values are
// keys, labels display names), Required and, for a reference type, Target collection. Editing
// locks name, type and target ("Cannot change after creation", spec 07 `immutable`). The caller
// owns what Submit does; its errors (server or its own checks) show at their fields. The Display
// section is `@kn/blocks`' `FieldDisplayEditor` for the chosen type (kn-dev spec p8/14 R27).
import { FieldDisplayEditor, FormulaEditor } from '@kn/blocks';
import type { JsonValue } from '@kn/sdk';
import { useCollections } from '@kn/shell-api';
import { useMessages } from '@kn/shell-api/setup';
import { Button, Checkbox, Dialog, ErrorMessage, Field, Input, Label, NativeSelect, useT } from '@kn/ui';
import { type FormEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';
import { FormulaSamples } from './FormulaSamples.tsx';
import {
  autoNumberOf,
  checkDraft,
  conditionOf,
  displayFor,
  type FieldDraft,
  type FieldDraftErrors,
  type FieldDraftKey,
  type FieldTypes,
  formulaOf,
  formulaSchema,
  isDerivedType,
  isFormulaType,
  isPicklistType,
  isReferenceType,
  isRollupType,
  picklistOf,
  rollupOf,
} from './fields.ts';
import { deriveFieldName } from './names.ts';
import { PicklistEditor } from './PicklistEditor.tsx';
import { AutoNumberEditor, RollupEditor } from './RollupEditor.tsx';

const NO_FIELDS: readonly FieldDraft[] = Object.freeze([]);

const FOCUSABLE = ':is(input, select, textarea, button, [contenteditable="true"], [tabindex]):not(:disabled)';

/** An editor of several controls with its error below it: a refusal moves focus to its first control. */
function Part({ error, children }: { readonly error: string | undefined; readonly children: ReactNode }): ReactNode {
  return (
    <div data-refused={error === undefined ? undefined : ''} className="contents">
      {children}
      {error === undefined ? null : (
        <p role="alert" className="text-danger text-xs">
          {error}
        </p>
      )}
    </div>
  );
}

export interface FieldFormProps {
  readonly collectionId?: string;
  readonly fieldId?: string;
  readonly fields?: readonly FieldDraft[];
  /** Cancel. */
  readonly onCancel: () => void;
  /** The title and the submit label: "Add field" or "Save". */
  readonly mode: 'create' | 'edit';
  /** Name, type and target are read-only (a field that exists). Default: `mode === 'edit'`. */
  readonly locked?: boolean;
  readonly initial: FieldDraft;
  readonly types: FieldTypes | undefined;
  /** Messages by field from the last submit (already translated). */
  readonly errors?: Readonly<Partial<Record<FieldDraftKey, string>>> | undefined;
  /** Messages that belong to no field. */
  readonly summary?: readonly string[] | undefined;
  readonly busy?: boolean;
  /** Checks beyond the draft's own (e.g. a name the wizard already has); message keys. */
  readonly check?: ((draft: FieldDraft) => FieldDraftErrors) | undefined;
  readonly onSubmit: (draft: FieldDraft) => void;
  /** Edits not saved yet, kept while the window's width moves the form to or from the dialog. */
  readonly kept?: FieldDraft | undefined;
  /** Each change, and whether the draft now differs from `initial`. */
  readonly onDraft?: ((draft: FieldDraft, changed: boolean) => void) | undefined;
}

export interface FieldDialogProps extends Omit<FieldFormProps, 'onCancel'> {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

/** The form alone: the dialog holds it, and so does the panel beside the list (kn-dev spec p8/36 R16). */
export function FieldForm({
  collectionId,
  fieldId,
  fields = NO_FIELDS,
  onCancel,
  kept,
  onDraft,
  mode,
  locked = mode === 'edit',
  initial,
  types,
  errors = {},
  summary = [],
  busy = false,
  check,
  onSubmit,
}: FieldFormProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const [draft, setDraft] = useState(kept ?? initial);
  useEffect(() => {
    onDraft?.(draft, JSON.stringify(draft) !== JSON.stringify(initial));
  }, [draft, initial, onDraft]);
  const [samples, setSamples] = useState<Readonly<Record<string, JsonValue>>>({});
  const [samplesValid, setSamplesValid] = useState(true);
  const changeSamples = useCallback((values: Readonly<Record<string, JsonValue>>, valid: boolean) => {
    setSamples(values);
    setSamplesValid(valid);
  }, []);

  const context = useMemo(
    () => ({
      schema: formulaSchema(fields, types),
      computed: fields.filter((field) => isFormulaType(types, field.type)).map((field) => field.name),
    }),
    [fields, types],
  );
  const formula = formulaOf(draft, types);
  const rollup = rollupOf(draft);
  const autoNumber = autoNumberOf(draft);
  const derived = isDerivedType(types, draft.type);
  const [problems, setProblems] = useState<FieldDraftErrors>({});
  // A stored name, or one typed before the form moved, is the admin's.
  const [nameTyped, setNameTyped] = useState(locked || draft.name !== deriveFieldName(draft.displayName));
  const form = useRef<HTMLFormElement>(null);
  // Set by a submit, until the first field with an error has the focus, from the form's own checks
  // or from the server's answer, or the draft changes (kn-dev spec p8/43 R25).
  const submitted = useRef(false);
  useEffect(() => {
    if (!submitted.current || busy) return;
    const refused = form.current?.querySelector<HTMLElement>('[aria-invalid="true"], [data-refused]');
    const control = refused?.matches(FOCUSABLE) ? refused : refused?.querySelector<HTMLElement>(FOCUSABLE);
    if (control === undefined || control === null) return;
    submitted.current = false;
    control.focus();
  });
  const collections = useCollections('all');
  const editing = mode === 'edit';
  const reference = isReferenceType(types, draft.type);
  const typeOptions = [...(types?.values() ?? [])]
    .filter((type) => type.active || type.key === draft.type)
    // A rollup needs a child that points at this collection, so the collection must exist.
    .filter((type) => collectionId !== undefined || !isRollupType(type.key))
    .sort((a, b) => a.displayName.localeCompare(b.displayName));

  const set = <K extends FieldDraftKey>(key: K, value: FieldDraft[K]): void => {
    submitted.current = false;
    if (key === 'name') setNameTyped(true);
    if (key === 'type') {
      setSamples({});
      setSamplesValid(true);
    }
    setDraft((current) => ({
      ...current,
      [key]: value,
      ...(key === 'displayName' && !nameTyped ? { name: deriveFieldName(String(value)) } : {}),
      ...(key === 'type' && isDerivedType(types, String(value)) ? { required: false } : {}),
    }));
  };
  const errorOf = (key: FieldDraftKey): string | undefined => {
    const own = problems[key];
    return own === undefined ? errors[key] : t(own);
  };
  const lockedHint = locked ? t('core.field.locked') : undefined;

  const submit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const found = { ...checkDraft(draft, types), ...check?.(draft) };
    setProblems(found);
    submitted.current = true;
    if (Object.keys(found).length === 0) {
      const { applicableWhen: _condition, display: _display, ...rest } = draft;
      const condition = conditionOf(draft, types);
      const display = displayFor(draft, types);
      onSubmit({
        ...rest,
        ...(condition === undefined ? {} : { applicableWhen: condition }),
        ...(display === undefined ? {} : { display }),
        ...(reference ? {} : { referenceTarget: '' }),
        ...(formula === undefined ? {} : { formula, required: false }),
        ...(rollup === undefined ? {} : { rollup, required: false }),
        ...(autoNumber === undefined ? {} : { autoNumber, required: false }),
      });
    }
  };

  return (
    <form ref={form} noValidate onSubmit={submit} className="flex flex-col gap-4">
      {summary.length === 0 ? null : <ErrorMessage title={t('core.field.failed')} detail={summary.join(' ')} />}
      <Field id="field-dialog-display-name" label={t('core.field.displayName')} error={errorOf('displayName')}>
        {(aria) => (
          <Input
            {...aria}
            aria-required
            testId="field-dialog-display-name"
            autoComplete="off"
            value={draft.displayName}
            onChange={(event) => set('displayName', event.target.value)}
          />
        )}
      </Field>
      <Field id="field-dialog-name" label={t('core.field.name')} description={lockedHint} error={errorOf('name')}>
        {(aria) => (
          <Input
            {...aria}
            aria-required
            testId="field-dialog-name"
            autoComplete="off"
            disabled={locked}
            value={draft.name}
            onChange={(event) => set('name', event.target.value)}
          />
        )}
      </Field>
      <Field id="field-dialog-type" label={t('core.field.type')} description={lockedHint} error={errorOf('type')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            aria-required
            testId="field-dialog-type"
            disabled={locked}
            value={draft.type}
            onChange={(event) => set('type', event.target.value)}
          >
            <option value="">{t('core.field.chooseType')}</option>
            {typeOptions.map((type) => (
              <option key={type.key} value={type.key}>
                {type.displayName}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {formula === undefined ? null : (
        <Part error={errorOf('formula')}>
          <FormulaEditor
            {...(collectionId === undefined ? {} : { collectionId })}
            {...(fieldId === undefined ? {} : { fieldId })}
            value={formula}
            onChange={(value) => set('formula', value)}
            fieldSchema={context.schema}
            computedFields={context.computed}
            sampleValues={samples}
            required
            disabled={busy || !samplesValid}
          />
          {collectionId === undefined ? null : (
            <FormulaSamples
              key={draft.type}
              schema={context.schema}
              computed={context.computed}
              disabled={busy}
              onChange={changeSamples}
            />
          )}
        </Part>
      )}
      {rollup === undefined ? null : (
        <RollupEditor
          value={rollup}
          onChange={(value) => set('rollup', value)}
          collections={collections.data ?? []}
          types={types}
          locked={locked}
          error={errorOf('rollup')}
        />
      )}
      {autoNumber === undefined ? null : (
        <AutoNumberEditor
          value={autoNumber}
          onChange={(value) => set('autoNumber', value)}
          locked={locked}
          error={errorOf('autoNumber')}
        />
      )}
      {isPicklistType(types, draft.type) ? (
        <Part error={errorOf('picklist')}>
          <PicklistEditor
            value={picklistOf(draft, types) ?? { values: [] }}
            onChange={(value) => set('picklist', value)}
          />
        </Part>
      ) : null}
      {reference ? (
        <Field
          id="field-dialog-target"
          label={t('core.field.target')}
          description={lockedHint}
          error={errorOf('referenceTarget')}
        >
          {(aria) => (
            <NativeSelect
              {...aria}
              aria-required
              testId="field-dialog-target"
              disabled={locked}
              value={draft.referenceTarget}
              onChange={(event) => set('referenceTarget', event.target.value)}
            >
              <option value="">{t('core.field.chooseTarget')}</option>
              {(collections.data ?? []).map((collection) => (
                <option key={collection.id} value={collection.name}>
                  {collection.displayName}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      ) : null}
      <div className="flex items-center gap-2">
        <Checkbox
          id="field-dialog-required"
          testId="field-dialog-required"
          checked={!derived && draft.required}
          disabled={derived || busy}
          onCheckedChange={(checked) => set('required', checked === true)}
        />
        <Label htmlFor="field-dialog-required">{t('core.field.required')}</Label>
      </div>
      {errors.required === undefined ? null : (
        <p role="alert" className="text-danger text-xs">
          {errors.required}
        </p>
      )}
      {derived || draft.type === '' ? null : (
        <section aria-labelledby="field-dialog-condition-label" data-testid="field-dialog-condition">
          <h3 id="field-dialog-condition-label" className="text-sm font-medium">
            {t('core.field.applicableWhen')}
          </h3>
          <p className="text-muted-foreground text-xs">{t('core.field.applicableWhenHint')}</p>
          <Part error={errorOf('applicableWhen')}>
            <FormulaEditor
              {...(collectionId === undefined ? {} : { collectionId })}
              value={{ expression: draft.applicableWhen ?? '', returnType: 'BOOLEAN' }}
              onChange={(value) => set('applicableWhen', value.expression)}
              fieldSchema={context.schema}
              computedFields={context.computed}
              returnTypeFixed
              usedBy="applicable-when"
              disabled={busy}
              testId="field-dialog-condition-editor"
            />
          </Part>
        </section>
      )}
      {draft.type === '' ? null : (
        <div className="contents" data-refused={errorOf('display') === undefined ? undefined : ''}>
          <FieldDisplayEditor
            value={draft.display}
            onChange={(display) => set('display', display ?? undefined)}
            fieldType={draft.type}
            returnType={formula?.returnType}
            {...(collectionId === undefined ? {} : { collectionId })}
            fieldSchema={context.schema}
            computedFields={context.computed}
            disabled={busy}
            error={errorOf('display')}
            testId="field-dialog-display"
          />
        </div>
      )}
      <div className="flex justify-end gap-2">
        <Button variant="secondary" onClick={onCancel} testId="field-dialog-cancel">
          {t('ui.dialog.cancel')}
        </Button>
        <Button type="submit" disabled={busy} aria-busy={busy || undefined} testId="field-dialog-submit">
          {t(editing ? 'core.field.save' : 'core.field.add')}
        </Button>
      </div>
    </form>
  );
}

export function FieldDialog({ open, onOpenChange, ...form }: FieldDialogProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t(form.mode === 'edit' ? 'core.field.editTitle' : 'core.field.addTitle')}
      testId="field-dialog"
    >
      <FieldForm {...form} onCancel={() => onOpenChange(false)} />
    </Dialog>
  );
}
