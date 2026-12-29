/**
 * The full editor of one value a block shows (kn-dev spec p8/40 R16, R17, R22): a field or a
 * calculated value, its label and its format, with the result beside the field tree. Both drafts
 * stay until it closes. A calculated value exists only on its page (Q4), and the editor says so.
 */
import { Button, Dialog, Field, Input, useLocale, useT } from '@kn/ui';
import { type ReactNode, useId, useMemo, useState } from 'react';
import { formulaSchema } from '../clientRules.ts';
import { FormatControls } from '../field-display/FormatControls.tsx';
import { formatKindsFor } from '../field-display/model.ts';
import type { ValueFormat, ValueKind } from '../format/value.ts';
import { type FormulaCheck, FormulaEditor } from '../formula/FormulaEditor.tsx';
import { useRenderers } from '../hooks.ts';
import { valueFormatProblem } from '../view-runtime/values.ts';
import { type FieldEntry, isFormulaEntry, pathOfEntry, storedEntry } from './entry.ts';
import { FieldPicker } from './FieldPicker.tsx';
import { type Accept, resolvePath, segmentsLabel } from './model.ts';
import { type FieldSample, sampleText, valueText } from './sample.ts';
import { usePathDefinitions, useSampleReads, useSampleWords } from './useFields.ts';

type Mode = 'field' | 'formula';

export interface ValueEditorProps {
  readonly collection: string;
  readonly accept: Accept;
  readonly entry: unknown;
  readonly mode: Mode;
  /** The caller may write formulas (`CUSTOMIZE_APPLICATION`). */
  readonly mayCalculate: boolean;
  readonly sample?: FieldSample | undefined;
  readonly onApply: (entry: FieldEntry) => void;
  readonly onClose: () => void;
}

/** The kinds a checked formula's type takes: what a field of that type would (p8/14 R18). */
function kindsOf(inferred: string | null | undefined): readonly ValueKind[] {
  if (inferred === 'NUMBER') return formatKindsFor('FORMULA', 'NUMBER');
  return inferred === 'DATE' || inferred === 'DATETIME' ? formatKindsFor(inferred) : [];
}

const fits = (format: ValueFormat | undefined, kinds: readonly ValueKind[]): ValueFormat | undefined =>
  format !== undefined && kinds.includes(format.kind) ? format : undefined;

export function ValueEditor({
  collection,
  accept,
  entry,
  mode: first,
  mayCalculate,
  sample,
  onApply,
  onClose,
}: ValueEditorProps): ReactNode {
  const t = useT();
  const id = useId();
  const locale = useLocale() ?? new Intl.NumberFormat().resolvedOptions().locale;
  const words = useSampleWords();
  const { storageTypeOf } = useRenderers();
  const stored = typeof entry === 'object' && entry !== null ? (entry as { label?: string; format?: ValueFormat }) : {};
  const calculated = isFormulaEntry(entry);
  const [mode, setMode] = useState<Mode>(calculated ? 'formula' : first);
  const [field, setField] = useState({
    path: pathOfEntry(entry) ?? '',
    label: calculated ? '' : (stored.label ?? ''),
    format: calculated ? undefined : stored.format,
  });
  const [formula, setFormula] = useState({
    formula: calculated ? entry.formula : '',
    returnType: 'TEXT' as 'TEXT' | 'NUMBER' | 'BOOLEAN',
    label: calculated ? entry.label : '',
    format: calculated ? stored.format : undefined,
  });
  const [check, setCheck] = useState<FormulaCheck | null>(null);
  const definitions = usePathDefinitions(collection, field.path === '' ? [] : [field.path]);
  const fields = definitions.get(collection)?.fields;
  const schema = useMemo(() => formulaSchema(fields ?? [], storageTypeOf), [fields, storageTypeOf]);
  const computed = useMemo(
    () => (fields ?? []).filter((one) => one.computed === true).map((one) => one.name),
    [fields],
  );
  const resolved = field.path === '' ? null : resolvePath(field.path, collection, definitions);
  const segments = resolved?.state === 'known' ? resolved.segments : null;
  const last = segments?.[segments.length - 1];
  const dot = field.path.lastIndexOf('.');
  const sampled = useSampleReads(
    sample?.collection === collection ? sample : undefined,
    dot > 0 ? [field.path.slice(0, dot)] : [],
  );

  const byField = mode === 'field';
  const draft = byField ? field : formula;
  // A format whose type is not known yet stays as stored; only the offered kinds wait.
  const kinds = byField
    ? last === undefined
      ? []
      : formatKindsFor(last.type, last.returnType)
    : kindsOf(check?.inferredType);
  const known = byField ? last !== undefined : check?.valid === true;
  const format = known ? fits(draft.format, kinds) : draft.format;
  const setFormat = (next: ValueFormat | undefined): void =>
    byField ? setField({ ...field, format: next }) : setFormula({ ...formula, format: next });
  const problem = format === undefined ? null : valueFormatProblem(format as never);
  const result = byField
    ? segments === null
      ? null
      : sampleText(sampled, segments, format, words)
    : check?.preview === undefined
      ? null
      : valueText(
          check.preview.value,
          {
            type: check.inferredType === 'DATE' || check.inferredType === 'DATETIME' ? check.inferredType : 'FORMULA',
            ...(check.inferredType === 'NUMBER' ? { returnType: 'NUMBER' as const } : {}),
          },
          format,
          words,
        );
  const missingLabel = !byField && formula.label.trim() === '';
  const ready =
    problem === null &&
    (byField
      ? field.path !== ''
      : formula.formula.trim() !== '' && !missingLabel && check?.valid !== false && mayCalculate);

  const details = (
    <div className="flex min-w-0 flex-col gap-3">
      {byField ? (
        <p className="m-0 text-sm" data-testid="value-editor-field">
          {segments === null
            ? field.path === ''
              ? t('blocks.fieldBinder.pickFirst')
              : field.path
            : segmentsLabel(segments)}
        </p>
      ) : null}
      <Field
        id={`${id}-label`}
        label={t('blocks.fieldBinder.label')}
        required={!byField}
        description={byField ? t('blocks.fieldBinder.labelHint') : undefined}
      >
        {(aria) => (
          <Input
            {...aria}
            testId="value-editor-label"
            maxLength={200}
            value={draft.label}
            placeholder={byField && segments !== null ? segmentsLabel(segments.slice(-1)) : undefined}
            onChange={(event) =>
              byField
                ? setField({ ...field, label: event.target.value })
                : setFormula({ ...formula, label: event.target.value })
            }
          />
        )}
      </Field>
      {kinds.length === 0 ? null : (
        <FormatControls
          id={id}
          testId="value-editor"
          kinds={kinds}
          money={byField && last?.type === 'MONEY'}
          format={format}
          locale={locale}
          disabled={false}
          problem={problem}
          blank={byField ? t('blocks.fieldBinder.fieldDefault') : undefined}
          onChange={setFormat}
        />
      )}
      {result === null ? null : (
        <p className="m-0 flex gap-2 text-sm" aria-live="polite">
          <span className="text-muted-fg">{t('blocks.fieldBinder.result')}</span>
          <output data-testid="value-editor-result">{result}</output>
        </p>
      )}
    </div>
  );

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={t('blocks.fieldBinder.editorTitle')}
      testId="value-editor"
      className="w-[min(60rem,calc(100vw-2rem))]"
      footer={
        <>
          <Button variant="secondary" testId="value-editor-cancel" onClick={onClose}>
            {t('ui.dialog.cancel')}
          </Button>
          <Button
            testId="value-editor-apply"
            disabled={!ready}
            onClick={() =>
              onApply(
                byField
                  ? storedEntry({ path: field.path, label: field.label, format })
                  : storedEntry({ formula: formula.formula, label: formula.label, format }),
              )
            }
          >
            {t('blocks.fieldBinder.apply')}
          </Button>
        </>
      }
    >
      {mayCalculate ? (
        <fieldset className="m-0 flex gap-4 border-0 p-0">
          <legend className="sr-only">{t('blocks.fieldBinder.shows')}</legend>
          {(['field', 'formula'] as const).map((one) => (
            <label key={one} className="flex items-center gap-2 text-sm">
              <input
                type="radio"
                name={`${id}-mode`}
                checked={mode === one}
                data-testid={`value-editor-mode-${one}`}
                onChange={() => setMode(one)}
              />
              {t(one === 'field' ? 'blocks.fieldBinder.modeField' : 'blocks.fieldBinder.modeFormula')}
            </label>
          ))}
        </fieldset>
      ) : null}
      {byField ? (
        <div className="grid min-w-0 gap-4 md:grid-cols-2">
          <FieldPicker
            collection={collection}
            accept={accept}
            sample={sampled}
            onPick={(path) => setField({ ...field, path })}
          />
          {details}
        </div>
      ) : (
        <>
          <p className="m-0 text-muted-fg text-sm" data-testid="value-editor-page-only">
            {t('blocks.fieldBinder.pageOnly')}
          </p>
          <FormulaEditor
            collection={collection}
            value={{ expression: formula.formula, returnType: formula.returnType }}
            onChange={(next) => setFormula({ ...formula, formula: next.expression, returnType: next.returnType })}
            fieldSchema={schema as never}
            computedFields={computed}
            sample={sampled}
            usedBy="page-value"
            returnTypeInferred
            layout="side"
            onCheck={setCheck}
          />
          {details}
        </>
      )}
    </Dialog>
  );
}
