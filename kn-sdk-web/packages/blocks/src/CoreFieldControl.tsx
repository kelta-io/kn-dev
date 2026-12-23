import type { RenderModelRecordFormControl, RenderModelRecordFormOption } from '@kn/protocol';
import {
  Button,
  Checkbox,
  Combobox,
  type ComboboxOption,
  Field,
  type FieldAria,
  Input,
  NativeSelect,
  Skeleton,
  Textarea,
  useT,
} from '@kn/ui';
import { lazy, type ReactNode, Suspense, useCallback, useEffect, useRef, useState } from 'react';
import { DefinedValuesControl } from './defined/DefinedValues.tsx';
import { AMOUNT, type ControlParts, type ControlValue, CURRENCY, type CurrencyRow, isControlParts } from './fields.ts';
import { MoneyInputs } from './MoneyInputs.tsx';
import { documentOf, isEmptyDocument } from './richText.ts';

// Lexical loads only where a rich-text field is edited.
const RichTextEditor = lazy(async () => ({ default: (await import('./RichTextEditor.tsx')).RichTextEditor }));

/**
 * A record-form control's element id: the summary links to it and the `focus` effect finds it.
 * `scope` keeps a draft line's control apart from the form's own field of the same name
 * (`record-field-<field>:<row key>`, kn-dev spec p8/32).
 */
export function controlId(field: string, scope?: string): string {
  return scope === undefined ? `record-field-${field}` : `record-field-${field}:${scope}`;
}

export interface CoreFieldControlProps {
  /** One control of the core's `kn.record-form` model (also `kn.record-control`'s, when ready). */
  readonly control: RenderModelRecordFormControl;
  /** Sends one event of the node that owns the control: `change {field, value}`, `search {field, text}`. */
  readonly dispatch: (name: string, payload?: unknown) => void;
  /** The label for assistive technology only: a line grid cell, whose column names it (kn-dev spec p8/15 R24). */
  readonly labelHidden?: boolean;
  /** Set where another control of the same field name may be on the page: see `controlId`. */
  readonly idScope?: string | undefined;
}

/**
 * A field's control drawn from the core's model (kn-dev spec p2/46 R46): the same DOM as
 * `FieldControl` (label, description and error tied by `aria-describedby`, `field-<name>` and
 * `field-<name>-<part>`), with every value, option, error and label the core's. An edit is a
 * `change {field, value}` event, a reference's typing a `search {field, text}`.
 */
export function CoreFieldControl({
  control,
  dispatch,
  labelHidden = false,
  idScope,
}: CoreFieldControlProps): ReactNode {
  const { field, renderer } = control;
  const change = useCallback((value: ControlValue) => dispatch('change', { field, value }), [dispatch, field]);
  return (
    <Field
      id={controlId(field, idScope)}
      label={control.label}
      description={control.help}
      error={control.error}
      required={control.required && renderer !== 'checkbox'}
      labelHidden={labelHidden}
    >
      {(aria) => <Control aria={aria} control={control} onChange={change} dispatch={dispatch} />}
    </Field>
  );
}

interface ControlProps {
  readonly aria: FieldAria;
  readonly control: RenderModelRecordFormControl;
  readonly onChange: (value: ControlValue) => void;
  readonly dispatch: (name: string, payload?: unknown) => void;
}

function Control({ aria, control, onChange, dispatch }: ControlProps): ReactNode {
  const { field, renderer, disabled } = control;
  if (control.definedLoading === true) {
    return (
      <div id={aria.id}>
        <Skeleton className="h-10 w-full" />
      </div>
    );
  }
  if (control.definedValues !== undefined) {
    return (
      <div id={aria.id}>
        <DefinedValuesControl
          model={control.definedValues}
          dispatch={(_name, payload) => dispatch('definedChange', { field, ...(payload as object) })}
        />
      </div>
    );
  }
  const value = control.value as ControlValue;
  const testId = `field-${field}`;
  const text = typeof value === 'string' ? value : '';
  if (control.readOnly === true && (typeof value === 'string' || value === null)) {
    // A derived field the user cannot edit (kn-dev spec p8/16 R20): the core's live preview, read-only.
    return <Input {...aria} testId={testId} readOnly value={text} />;
  }
  if (control.writeOnly === true) {
    // A write-only text (spec p2/21 R12): masked, never filled by the browser; an edit's blank keeps it.
    return (
      <Input
        {...aria}
        testId={testId}
        type="password"
        autoComplete="new-password"
        placeholder={control.placeholder}
        value={text}
        onChange={(event) => onChange(event.target.value)}
        disabled={disabled}
      />
    );
  }
  switch (renderer) {
    case 'picklist':
    case 'multi_picklist':
      return (
        <ModelPicklist
          aria={aria}
          control={control}
          value={value}
          many={renderer === 'multi_picklist'}
          onChange={onChange}
        />
      );
    case 'money':
      return <ModelMoney aria={aria} control={control} value={value} onChange={onChange} />;
    case 'geolocation':
      return <ModelParts aria={aria} control={control} renderer={renderer} value={value} onChange={onChange} />;
    case 'rich_text':
      return (
        <Suspense fallback={<Skeleton className="h-32 w-full" />}>
          <RichTextEditor
            aria={aria}
            value={documentOf(text)}
            onChange={(document) => onChange(isEmptyDocument(document) ? '' : JSON.stringify(document))}
            onBlur={undefined}
            disabled={disabled}
            testId={testId}
          />
        </Suspense>
      );
    case 'checkbox':
      return (
        <Checkbox
          {...aria}
          testId={testId}
          checked={value === true}
          onCheckedChange={(checked) => onChange(checked === true)}
          disabled={disabled}
        />
      );
    case 'textarea':
    case 'json':
      return (
        <Textarea
          {...aria}
          testId={testId}
          rows={renderer === 'json' ? 6 : 4}
          spellCheck={renderer !== 'json'}
          className={renderer === 'json' ? 'font-mono text-xs' : undefined}
          value={text}
          onChange={(event) => onChange(event.target.value)}
          disabled={disabled}
        />
      );
    case 'reference':
      // A `hierarchical` lookup has no tree-picker model yet: it searches like any reference.
      return <ModelReference aria={aria} control={control} onChange={onChange} dispatch={dispatch} />;
    default:
      return (
        <Affixed affix={control.affix} testId={testId}>
          <Input
            {...aria}
            testId={testId}
            {...(control.decimal === true ? { type: 'text', inputMode: 'decimal' as const } : inputType(renderer))}
            value={text}
            onChange={(event) => onChange(event.target.value)}
            disabled={disabled}
          />
        </Affixed>
      );
  }
}

/**
 * The core's affix beside an input (kn-dev spec p8/14 R26): a currency's symbol in the user's
 * locale, `%`, a unit's short name, each on the side the locale puts it. It is text beside the
 * input, never part of the value: what the user types is sent as typed, never reformatted.
 */
function Affixed({
  affix,
  testId,
  children,
}: {
  readonly affix: RenderModelRecordFormControl['affix'];
  readonly testId: string;
  readonly children: ReactNode;
}): ReactNode {
  const start = affix?.start === undefined || affix.start === '' ? undefined : affix.start;
  const end = affix?.end === undefined || affix.end === '' ? undefined : affix.end;
  if (start === undefined && end === undefined) {
    return children;
  }
  return (
    <span className="flex min-w-0 items-center gap-1.5">
      {start === undefined ? null : (
        <span data-testid={`${testId}-affix-start`} data-affix="start" className="shrink-0 text-muted-fg text-sm">
          {start}
        </span>
      )}
      <span className="min-w-0 flex-1">{children}</span>
      {end === undefined ? null : (
        <span data-testid={`${testId}-affix-end`} data-affix="end" className="shrink-0 text-muted-fg text-sm">
          {end}
        </span>
      )}
    </span>
  );
}

function inputType(renderer: string): { type: string; step?: string; inputMode?: 'numeric' | 'decimal' } {
  switch (renderer) {
    case 'integer':
      return { type: 'number', step: '1', inputMode: 'numeric' };
    case 'number':
    case 'percent':
      return { type: 'number', step: 'any', inputMode: 'decimal' };
    case 'phone':
      return { type: 'tel' };
    case 'email':
      return { type: 'email' };
    case 'url':
      return { type: 'url' };
    case 'date':
      return { type: 'date' };
    case 'datetime':
      return { type: 'datetime-local' };
    default:
      return { type: 'text' };
  }
}

interface PicklistProps {
  readonly aria: FieldAria;
  readonly control: RenderModelRecordFormControl;
  readonly value: ControlValue;
  readonly many: boolean;
  readonly onChange: (value: ControlValue) => void;
}

/** `PicklistControl`'s DOM over the core's options: they come in server order, the selected ones included. */
function ModelPicklist({ aria, control, value, many, onChange }: PicklistProps): ReactNode {
  const t = useT();
  const [draft, setDraft] = useState('');
  const { field, disabled } = control;
  const options: readonly RenderModelRecordFormOption[] = control.options ?? [];
  const selected: readonly string[] = many
    ? Array.isArray(value)
      ? value
      : []
    : typeof value === 'string' && value !== ''
      ? [value]
      : [];
  const free = control.free === true;
  if (!many) {
    if (free) {
      return (
        <>
          <Input
            {...aria}
            data-testid={`field-${field}`}
            list={`${aria.id}-options`}
            value={selected[0] ?? ''}
            onChange={(event) => onChange(event.target.value)}
            disabled={disabled}
          />
          <datalist id={`${aria.id}-options`}>
            {options
              .filter((option) => option.disabled !== true)
              .map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
          </datalist>
        </>
      );
    }
    return (
      <NativeSelect
        {...aria}
        data-testid={`field-${field}`}
        className="h-8 w-full rounded border border-input bg-background px-2 text-sm"
        value={selected[0] ?? ''}
        disabled={disabled}
        onChange={(event) => onChange(event.target.value === '' ? null : event.target.value)}
      >
        <option value="">{t('blocks.picklist.empty')}</option>
        {options.map((option) => (
          <option key={option.value} value={option.value} disabled={option.disabled === true}>
            {option.label}
          </option>
        ))}
      </NativeSelect>
    );
  }
  const permitted = (code: string): boolean => options.some((option) => option.value === code && !option.disabled);
  const add = (): void => {
    if (draft !== '' && !selected.includes(draft)) {
      onChange([...selected, draft]);
      setDraft('');
    }
  };
  return (
    <fieldset
      {...aria}
      aria-label={control.label}
      data-testid={`field-${field}`}
      tabIndex={-1}
      className="flex flex-col gap-2"
    >
      {options.map((option) => (
        <label key={option.value} className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={selected.includes(option.value)}
            disabled={disabled}
            onChange={(event) =>
              onChange(
                event.target.checked ? [...selected, option.value] : selected.filter((each) => each !== option.value),
              )
            }
          />
          {option.label}
        </label>
      ))}
      {free ? (
        <div className="flex gap-2">
          <Input
            aria-label={t('blocks.picklist.freeValue')}
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            disabled={disabled}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                add();
              }
            }}
          />
          <Button
            type="button"
            variant="secondary"
            onClick={add}
            disabled={
              disabled ||
              draft === '' ||
              selected.includes(draft) ||
              (options.some((option) => option.value === draft) && !permitted(draft))
            }
          >
            {t('blocks.picklist.add')}
          </Button>
        </div>
      ) : null}
    </fieldset>
  );
}

interface PartsProps {
  readonly aria: FieldAria;
  readonly control: RenderModelRecordFormControl;
  readonly renderer: 'geolocation';
  readonly value: ControlValue;
  readonly onChange: (value: ControlValue) => void;
}

interface Part {
  readonly key: string;
  readonly labelKey: string;
  readonly input: {
    type: string;
    step?: string;
    inputMode?: 'decimal';
    maxLength?: number;
    min?: string;
    max?: string;
  };
  readonly className: string;
  readonly inputClassName?: string;
}

/** The core's `money` member of a control (spec p10/03 R33): the picker's rows and the amount's digits. */
interface ModelMoneyMember {
  readonly fixed?: boolean;
  readonly code?: string;
  readonly currencies?: readonly { readonly code: string; readonly exponent?: number }[];
}

/** A money control from the core's model: the amount and the currency picker, bound to one object. */
function ModelMoney({
  aria,
  control,
  value,
  onChange,
}: {
  readonly aria: FieldAria;
  readonly control: RenderModelRecordFormControl;
  readonly value: ControlValue;
  readonly onChange: (value: ControlValue) => void;
}): ReactNode {
  const money = (control as { readonly money?: ModelMoneyMember }).money ?? {};
  const parts: ControlParts = isControlParts(value) ? value : { [AMOUNT]: '', [CURRENCY]: '' };
  const choices: CurrencyRow[] = (money.currencies ?? []).flatMap((row) =>
    row.exponent === undefined ? [] : [{ code: row.code, exponent: row.exponent }],
  );
  const fixed = money.fixed === true ? (money.code ?? money.currencies?.[0]?.code ?? null) : null;
  return (
    <MoneyInputs
      aria={aria}
      name={control.field}
      parts={parts}
      fixed={fixed}
      choices={choices}
      disabled={control.disabled}
      onChange={onChange}
      wrap={(input) => (
        <Affixed affix={control.affix} testId={`field-${control.field}`}>
          {input}
        </Affixed>
      )}
    />
  );
}

/** `FieldControl`'s parts control: the core's value holds every part (a geolocation's latitude and longitude). */
function ModelParts({ aria, control, renderer, value, onChange }: PartsProps): ReactNode {
  const t = useT();
  const { field, disabled } = control;
  const parts: ControlParts = isControlParts(value) ? value : { latitude: '', longitude: '' };
  const list: Part[] = [
    {
      key: 'latitude',
      labelKey: 'blocks.geolocation.latitude',
      input: { type: 'number', step: 'any', inputMode: 'decimal', min: '-90', max: '90' },
      className: 'min-w-0 flex-1',
    },
    {
      key: 'longitude',
      labelKey: 'blocks.geolocation.longitude',
      input: { type: 'number', step: 'any', inputMode: 'decimal', min: '-180', max: '180' },
      className: 'min-w-0 flex-1',
    },
  ];
  return (
    <fieldset
      aria-labelledby={`${aria.id}-label`}
      data-testid={renderer === 'geolocation' ? `field-${field}` : undefined}
      className="m-0 flex min-w-0 items-end gap-2 border-0 p-0"
    >
      {list.map((part, index) => {
        const id = index === 0 ? aria.id : `${aria.id}-${part.key}`;
        const partId = `${aria.id}-${part.key}-label`;
        return (
          <div key={part.key} className={`flex flex-col gap-1 ${part.className}`}>
            <span id={partId} className="text-muted-fg text-xs">
              {t(part.labelKey)}
            </span>
            <Input
              {...aria}
              id={id}
              aria-labelledby={`${aria.id}-label ${partId}`}
              testId={`field-${field}-${part.key}`}
              {...part.input}
              className={part.inputClassName}
              value={parts[part.key] ?? ''}
              onChange={(event) => {
                onChange({ ...parts, [part.key]: event.target.value });
              }}
              disabled={disabled}
            />
          </div>
        );
      })}
    </fieldset>
  );
}

interface ReferenceProps {
  readonly aria: FieldAria;
  readonly control: RenderModelRecordFormControl;
  readonly onChange: (value: ControlValue) => void;
  readonly dispatch: (name: string, payload?: unknown) => void;
}

type Resolve = (options: readonly ComboboxOption[]) => void;

/**
 * A reference: the combobox's typing goes to the core as `search {field, text}`; the core reads
 * the target and answers with `reference.options`, which settle the combobox's pending search.
 */
function ModelReference({ aria, control, onChange, dispatch }: ReferenceProps): ReactNode {
  const { field } = control;
  const reference = control.reference;
  const pending = useRef<Resolve | null>(null);
  const status = reference?.status;
  const options = reference?.options;
  useEffect(() => {
    if ((status === 'ready' || status === 'error') && pending.current !== null) {
      pending.current(status === 'ready' ? (options ?? []) : []);
      pending.current = null;
    }
  }, [status, options]);
  const search = useCallback(
    (query: string, signal: AbortSignal): Promise<readonly ComboboxOption[]> =>
      new Promise<readonly ComboboxOption[]>((resolve) => {
        pending.current?.([]);
        pending.current = resolve;
        signal.addEventListener('abort', () => {
          if (pending.current === resolve) {
            pending.current = null;
          }
          resolve([]);
        });
        dispatch('search', { field, text: query });
      }),
    [dispatch, field],
  );
  return (
    <Combobox
      {...aria}
      testId={`field-${field}`}
      value={typeof control.value === 'string' ? control.value : null}
      selectedLabel={reference?.selectedLabel ?? null}
      onChange={(next) => onChange(next)}
      search={search}
      disabled={control.disabled}
      placeholder={reference?.placeholder ?? ''}
    />
  );
}
