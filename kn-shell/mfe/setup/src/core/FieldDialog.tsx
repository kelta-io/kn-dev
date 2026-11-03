// The field dialog (spec p1/11 → Collection wizard), shared by the wizard and the collection
// detail: Name, Display name, Type (a native select over the active `field-types`: values are
// keys, labels display names), Required and, for a reference type, Target collection. Editing
// locks name, type and target ("Cannot change after creation", spec 07 `immutable`). The caller
// owns what Submit does; its errors (server or its own checks) show at their fields.
import { useCollections, useMessages } from '@kn/shell-api';
import { Button, Checkbox, Dialog, ErrorMessage, Field, Input, Label, NativeSelect, useT } from '@kn/ui';
import { type FormEvent, type ReactNode, useState } from 'react';
import { SETUP_MESSAGES } from '../messages.ts';
import {
  checkDraft,
  type FieldDraft,
  type FieldDraftErrors,
  type FieldDraftKey,
  type FieldTypes,
  isPicklistType,
  isReferenceType,
  picklistOf,
} from './fields.ts';
import { PicklistEditor } from './PicklistEditor.tsx';

export interface FieldDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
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
}

export function FieldDialog({
  open,
  onOpenChange,
  mode,
  locked = mode === 'edit',
  initial,
  types,
  errors = {},
  summary = [],
  busy = false,
  check,
  onSubmit,
}: FieldDialogProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const [draft, setDraft] = useState(initial);
  const [problems, setProblems] = useState<FieldDraftErrors>({});
  const collections = useCollections('all');
  const editing = mode === 'edit';
  const reference = isReferenceType(types, draft.type);
  const typeOptions = [...(types?.values() ?? [])]
    .filter((type) => type.active || type.key === draft.type)
    .sort((a, b) => a.displayName.localeCompare(b.displayName));

  const set = <K extends FieldDraftKey>(key: K, value: FieldDraft[K]): void => {
    setDraft((current) => ({ ...current, [key]: value }));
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
    if (Object.keys(found).length === 0) {
      onSubmit(reference ? draft : { ...draft, referenceTarget: '' });
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t(editing ? 'core.field.editTitle' : 'core.field.addTitle')}
      testId="field-dialog"
    >
      <form noValidate onSubmit={submit} className="flex flex-col gap-4">
        {summary.length === 0 ? null : <ErrorMessage title={t('core.field.failed')} detail={summary.join(' ')} />}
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
        {isPicklistType(types, draft.type) ? (
          <>
            <PicklistEditor
              value={picklistOf(draft, types) ?? { values: [] }}
              onChange={(value) => set('picklist', value)}
            />
            {errorOf('picklist') === undefined ? null : (
              <p role="alert" className="text-danger text-xs">
                {errorOf('picklist')}
              </p>
            )}
          </>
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
            checked={draft.required}
            onCheckedChange={(checked) => set('required', checked === true)}
          />
          <Label htmlFor="field-dialog-required">{t('core.field.required')}</Label>
        </div>
        {errors.required === undefined ? null : (
          <p role="alert" className="text-danger text-xs">
            {errors.required}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="secondary" onClick={() => onOpenChange(false)} testId="field-dialog-cancel">
            {t('ui.dialog.cancel')}
          </Button>
          <Button type="submit" disabled={busy} aria-busy={busy || undefined} testId="field-dialog-submit">
            {t(editing ? 'core.field.save' : 'core.field.add')}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
