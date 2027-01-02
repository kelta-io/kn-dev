/**
 * The Display section of a field's editor (kn-dev spec p8/14 R27): a controlled editor of the
 * field's `display` (kn-protocol `field-display.v1`) for a given field type. The format kinds the
 * type takes (R18) and each kind's members, the fixed icon (`IconPicker`), `valueIcon: flag` for
 * the types of R21, alignment, and the rule list: each rule's `when` in `FormulaEditor` (p2/16's
 * checks, BOOLEAN fixed, as a field's `applicableWhen`), a tone and an icon, at most 10. A live
 * preview formats three sample values of the type through `formatValue` in the user's locale.
 * Code only: its parent owns saving, and kn-core checks every write at its pointer.
 */
import type { FormulaEnvironmentFieldSchema } from '@kn/sdk';
import { Button, Checkbox, Field, Label, NativeSelect, useLocale, useT } from '@kn/ui';
import { type ReactNode, useId, useMemo } from 'react';
import { useBlocks } from './context.tsx';
import { FormatControls } from './field-display/FormatControls.tsx';
import {
  builtInFormat,
  compact,
  type DisplayTone,
  type FieldDisplay,
  type FieldDisplayRule,
  formatKindsFor,
  MAX_RULES,
  ruleProblem,
  samplesFor,
  TONES,
  takesValueIcon,
} from './field-display/model.ts';
import { formatValue, type ValueFormat } from './format/value.ts';
import { FormulaEditor } from './formula/FormulaEditor.tsx';
import { IconPicker } from './icon-picker/IconPicker.tsx';
import { valueFormatProblem } from './view-runtime/values.ts';

export interface FieldDisplayEditorProps {
  /** The field's `display`, or null for none. */
  readonly value: FieldDisplay | null | undefined;
  /** The new `display`, or null when nothing is left. */
  readonly onChange: (value: FieldDisplay | null) => void;
  /** The field's `field-types` key (`MONEY`, `DATE`, …). */
  readonly fieldType: string;
  /** A FORMULA's return type: a NUMBER formula takes the number formats. */
  readonly returnType?: string | undefined;
  /** For the rules' formula checks: the saved collection, as `FormulaEditor` takes it. */
  readonly collectionId?: string | undefined;
  readonly fieldSchema: FormulaEnvironmentFieldSchema;
  readonly computedFields?: readonly string[] | undefined;
  readonly disabled?: boolean | undefined;
  /** A refusal of the display from the server, already translated. */
  readonly error?: string | undefined;
  readonly testId?: string | undefined;
}

const DEFAULT_SETTING = 'formats.currency.default';
const NO_COMPUTED: readonly string[] = [];

export function FieldDisplayEditor({
  value,
  onChange,
  fieldType,
  returnType,
  collectionId,
  fieldSchema,
  computedFields = NO_COMPUTED,
  disabled = false,
  error,
  testId = 'field-display-editor',
}: FieldDisplayEditorProps): ReactNode {
  const t = useT();
  const id = useId();
  const { settings } = useBlocks();
  const locale = useLocale() ?? new Intl.NumberFormat().resolvedOptions().locale;
  const display: FieldDisplay = value ?? {};
  const kinds = formatKindsFor(fieldType, returnType);
  const format = display.format !== undefined && kinds.includes(display.format.kind) ? display.format : undefined;
  const rules = display.rules ?? [];
  const update = (next: FieldDisplay): void => onChange(compact(next));
  const setFormat = (next: ValueFormat | undefined): void => update({ ...display, format: next });
  const setRules = (next: readonly FieldDisplayRule[]): void => update({ ...display, rules: next });
  const setRule = (index: number, rule: FieldDisplayRule): void =>
    setRules(rules.map((current, i) => (i === index ? rule : current)));
  const moveRule = (index: number, by: number): void => {
    const next = [...rules];
    const [rule] = next.splice(index, 1);
    if (rule !== undefined) next.splice(index + by, 0, rule);
    setRules(next);
  };

  const preview = useMemo(() => {
    const samples = samplesFor(fieldType, returnType);
    const shown = format ?? builtInFormat(fieldType, returnType);
    const fallback = settings[DEFAULT_SETTING];
    // R20: with no code of its own a currency takes the default setting's, else none.
    const withCode =
      shown?.kind === 'currency' && shown.currency === undefined && typeof fallback === 'string'
        ? { ...shown, currency: fallback }
        : shown;
    const context = { locale, timeZone: new Intl.DateTimeFormat().resolvedOptions().timeZone };
    return samples.map((sample) => formatValue(sample, withCode, context));
  }, [fieldType, returnType, format, settings, locale]);

  const formatProblem = format === undefined ? null : valueFormatProblem(format as never);
  const headingId = `${id}-heading`;

  return (
    <section aria-labelledby={headingId} data-testid={testId} className="flex flex-col gap-3">
      <h3 id={headingId} className="font-medium text-sm">
        {t('blocks.fieldDisplay.title')}
      </h3>
      {kinds.length === 0 ? null : (
        <FormatControls
          id={id}
          testId={testId}
          kinds={kinds}
          money={fieldType === 'MONEY'}
          format={format}
          locale={locale}
          disabled={disabled}
          problem={formatProblem}
          onChange={setFormat}
        />
      )}
      <Field id={`${id}-icon`} label={t('blocks.fieldDisplay.icon')} description={t('blocks.fieldDisplay.iconHint')}>
        {(aria) => (
          <IconPicker
            {...aria}
            value={display.icon ?? null}
            disabled={disabled}
            testId={`${testId}-icon`}
            onChange={(icon) => update({ ...display, icon: icon ?? undefined })}
          />
        )}
      </Field>
      {takesValueIcon(fieldType) ? (
        <div className="flex items-center gap-2">
          <Checkbox
            id={`${id}-flag`}
            testId={`${testId}-flag`}
            checked={display.valueIcon === 'flag'}
            disabled={disabled}
            onCheckedChange={(checked) => update({ ...display, valueIcon: checked === true ? 'flag' : undefined })}
          />
          <Label htmlFor={`${id}-flag`}>{t('blocks.fieldDisplay.flag')}</Label>
        </div>
      ) : null}
      <Field id={`${id}-align`} label={t('blocks.fieldDisplay.align')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId={`${testId}-align`}
            value={display.align ?? ''}
            disabled={disabled}
            onChange={(event) =>
              update({
                ...display,
                align: event.target.value === 'start' || event.target.value === 'end' ? event.target.value : undefined,
              })
            }
          >
            <option value="">{t('blocks.fieldDisplay.alignDefault')}</option>
            <option value="start">{t('blocks.fieldDisplay.alignStart')}</option>
            <option value="end">{t('blocks.fieldDisplay.alignEnd')}</option>
          </NativeSelect>
        )}
      </Field>
      <section aria-labelledby={`${id}-rules`} data-testid={`${testId}-rules`} className="flex flex-col gap-2">
        <h4 id={`${id}-rules`} className="font-medium text-sm">
          {t('blocks.fieldDisplay.rules')}
        </h4>
        <p className="text-muted-fg text-xs">{t('blocks.fieldDisplay.rulesHint')}</p>
        {rules.map((rule, index) => (
          <RuleEditor
            // biome-ignore lint/suspicious/noArrayIndexKey: rules have no identity; order is the meaning
            key={index}
            id={`${id}-rule-${index}`}
            testId={`${testId}-rule-${index}`}
            index={index}
            count={rules.length}
            rule={rule}
            collectionId={collectionId}
            fieldSchema={fieldSchema}
            computedFields={computedFields}
            disabled={disabled}
            onChange={(next) => setRule(index, next)}
            onMove={(by) => moveRule(index, by)}
            onRemove={() => setRules(rules.filter((_, i) => i !== index))}
          />
        ))}
        <div>
          <Button
            type="button"
            variant="secondary"
            testId={`${testId}-add-rule`}
            disabled={disabled || rules.length >= MAX_RULES}
            onClick={() => setRules([...rules, { when: '', tone: 'info' }])}
          >
            {t('blocks.fieldDisplay.addRule')}
          </Button>
          {rules.length >= MAX_RULES ? (
            <p className="text-muted-fg text-xs">{t('blocks.fieldDisplay.ruleLimit', { count: MAX_RULES })}</p>
          ) : null}
        </div>
      </section>
      {preview.length === 0 ? null : (
        <section aria-labelledby={`${id}-preview`} className="flex flex-col gap-1">
          <h4 id={`${id}-preview`} className="font-medium text-sm">
            {t('blocks.fieldDisplay.preview')}
          </h4>
          <ul data-testid={`${testId}-preview`} aria-live="polite" className="m-0 flex list-none flex-col gap-1 p-0">
            {preview.map((text, index) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: three fixed samples, in order
              <li key={index} className="tabular-nums text-sm">
                {text}
              </li>
            ))}
          </ul>
        </section>
      )}
      {error === undefined ? null : (
        <p role="alert" className="text-danger text-xs">
          {error}
        </p>
      )}
    </section>
  );
}

interface RuleEditorProps {
  readonly id: string;
  readonly testId: string;
  readonly index: number;
  readonly count: number;
  readonly rule: FieldDisplayRule;
  readonly collectionId: string | undefined;
  readonly fieldSchema: FormulaEnvironmentFieldSchema;
  readonly computedFields: readonly string[];
  readonly disabled: boolean;
  readonly onChange: (rule: FieldDisplayRule) => void;
  readonly onMove: (by: number) => void;
  readonly onRemove: () => void;
}

/** One rule: its condition, tone and icon. */
function RuleEditor({
  id,
  testId,
  index,
  count,
  rule,
  collectionId,
  fieldSchema,
  computedFields,
  disabled,
  onChange,
  onMove,
  onRemove,
}: RuleEditorProps): ReactNode {
  const t = useT();
  const problem = ruleProblem(rule);
  const position = index + 1;
  const set = (member: 'icon' | 'tone', value: string | undefined): void => {
    const { [member]: _, ...rest } = rule;
    onChange(value === undefined || value === '' ? rest : { ...rest, [member]: value });
  };
  return (
    <fieldset data-testid={testId} className="m-0 flex flex-col gap-2 rounded border border-line p-2">
      <legend className="px-1 text-muted-fg text-xs">{t('blocks.fieldDisplay.rule', { position })}</legend>
      <FormulaEditor
        {...(collectionId === undefined ? {} : { collectionId })}
        value={{ expression: rule.when, returnType: 'BOOLEAN' }}
        onChange={(value) => onChange({ ...rule, when: value.expression })}
        fieldSchema={fieldSchema}
        computedFields={computedFields}
        returnTypeFixed
        usedBy="display-rule"
        required
        disabled={disabled}
        testId={`${testId}-when`}
      />
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        <Field id={`${id}-tone`} label={t('blocks.fieldDisplay.tone')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId={`${testId}-tone`}
              disabled={disabled}
              value={rule.tone ?? ''}
              onChange={(event) =>
                set('tone', TONES.find((tone): tone is DisplayTone => tone === event.target.value) ?? undefined)
              }
            >
              <option value="">{t('blocks.fieldDisplay.noTone')}</option>
              {TONES.map((tone) => (
                <option key={tone} value={tone}>
                  {t(`blocks.fieldDisplay.toneValue.${tone}`)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id={`${id}-icon`} label={t('blocks.fieldDisplay.ruleIcon')}>
          {(aria) => (
            <IconPicker
              {...aria}
              value={rule.icon ?? null}
              disabled={disabled}
              testId={`${testId}-icon`}
              onChange={(icon) => set('icon', icon ?? undefined)}
            />
          )}
        </Field>
      </div>
      {problem === null ? null : (
        <p className="text-danger text-xs" data-testid={`${testId}-problem`}>
          {t(problem === 'ruleWhen' ? 'blocks.fieldDisplay.ruleWhenRequired' : 'blocks.fieldDisplay.ruleNeedsLook')}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          variant="secondary"
          disabled={disabled || index === 0}
          aria-label={t('blocks.fieldDisplay.moveUp', { position })}
          onClick={() => onMove(-1)}
        >
          {t('blocks.fieldDisplay.up')}
        </Button>
        <Button
          type="button"
          variant="secondary"
          disabled={disabled || index === count - 1}
          aria-label={t('blocks.fieldDisplay.moveDown', { position })}
          onClick={() => onMove(1)}
        >
          {t('blocks.fieldDisplay.down')}
        </Button>
        <Button
          type="button"
          variant="secondary"
          testId={`${testId}-remove`}
          disabled={disabled}
          aria-label={t('blocks.fieldDisplay.removeRule', { position })}
          onClick={onRemove}
        >
          {t('blocks.fieldDisplay.remove')}
        </Button>
      </div>
    </fieldset>
  );
}
