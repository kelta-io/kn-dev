/** A value worked out from the ones before it (kn-dev spec p11/04 R15), judged by `report-checks`. */
import { Button, Dialog, Field, Input } from '@kn/ui';
import { type ReactNode, useEffect, useId, useMemo, useState } from 'react';
import { FormulaEditor } from '../formula/LazyFormulaEditor.tsx';
import { useBuilder, useBuilderT } from './context.tsx';
import { addCalculated, changeChip, type Edit, entriesOf } from './model.ts';
import type { Report, Value } from './types.ts';
import { useLabels } from './useLabels.ts';

/** How long after the last key the formula is checked. */
const JUDGE_AFTER_MS = 400;

/** `index` is the value to change; `null` adds one. */
export function Calculated({
  index,
  onClose,
}: {
  readonly index: number | null;
  readonly onClose: () => void;
}): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const labels = useLabels();
  const { dataset, report } = store;
  const values = dataset === undefined ? [] : (entriesOf(dataset, 'values') as readonly Value[]);
  const entry = index === null ? undefined : (values[index] as { label?: unknown; calc?: { expression?: string } });
  const [expression, setExpression] = useState(entry?.calc?.expression ?? '');
  const [label, setLabel] = useState(typeof entry?.label === 'string' ? entry.label : '');
  const [problems, setProblems] = useState<readonly string[]>([]);
  const key = dataset?.key ?? '';
  const last = index ?? values.length;
  const earlier = values.slice(0, last);
  const names = JSON.stringify(earlier.map((value, at) => [value.key, labels.nameOf({ shelf: 'values', index: at })]));
  const [schema, fieldLabels] = useMemo(() => {
    const pairs = JSON.parse(names) as readonly [string, string][];
    return [
      Object.fromEntries(pairs.map(([name]) => [name, { type: 'NUMBER' as const, nullable: true }])),
      Object.fromEntries(pairs),
    ];
  }, [names]);

  const written = (now: Report): Edit => {
    const own = label.trim();
    if (index === null) return addCalculated(now, key, expression, own === '' ? undefined : own);
    return {
      report: changeChip(
        now,
        key,
        { shelf: 'values', index },
        { calc: { expression }, label: own === '' ? undefined : own },
      ),
    };
  };
  const made = report === null || expression.trim() === '' ? undefined : written(report);
  const draft = made !== undefined && 'report' in made ? made.report : undefined;
  const asked = draft === undefined ? '' : JSON.stringify(draft);
  useEffect(() => {
    if (asked === '') {
      setProblems([]);
      return;
    }
    const control = new AbortController();
    const timer = setTimeout(() => {
      const at = `/datasets/${(JSON.parse(asked) as Report).datasets.findIndex((one) => one.key === key)}/values/${last}`;
      store
        .judge(JSON.parse(asked) as Report, control.signal)
        .then((checked) => {
          if (control.signal.aborted) return;
          setProblems(
            checked.problems
              .filter(({ severity, pointer }) => severity === 'error' && pointer.startsWith(at))
              .map(({ detail }) => detail),
          );
        })
        // The data set's own check says it when this one could not be asked.
        .catch(() => undefined);
    }, JUDGE_AFTER_MS);
    return () => {
      clearTimeout(timer);
      control.abort();
    };
  }, [asked, key, last, store]);

  const save = (): void => {
    const name = label.trim() === '' ? t('blocks.reportBuilder.calculated.name') : label.trim();
    const done = store.attempt(
      written,
      index === null
        ? t('blocks.reportBuilder.added', { name, shelf: t('blocks.reportBuilder.shelf.values') })
        : t('blocks.reportBuilder.calculated.changed', { name }),
    );
    if (done) store.select({ kind: 'chip', place: { shelf: 'values', index: last } });
    onClose();
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={t(index === null ? 'blocks.reportBuilder.calculated.add' : 'blocks.reportBuilder.calculated.edit')}
      description={t('blocks.reportBuilder.calculated.description')}
      testId="kn-report-builder-calculated"
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t('blocks.reportBuilder.cancel')}
          </Button>
          <Button
            testId="kn-report-builder-calculated-save"
            disabled={expression.trim() === '' || problems.length > 0}
            onClick={save}
          >
            {t(index === null ? 'blocks.reportBuilder.calculated.create' : 'blocks.reportBuilder.calculated.apply')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        <Field id={`${id}-label`} label={t('blocks.reportBuilder.chip.label')}>
          {(aria) => (
            <Input {...aria} maxLength={200} value={label} onChange={(event) => setLabel(event.target.value)} />
          )}
        </Field>
        <FormulaEditor
          usedBy="report-value"
          testId="kn-report-builder-formula"
          value={{ expression, returnType: 'NUMBER' } as never}
          onChange={(next) => setExpression(next.expression)}
          fieldSchema={schema as never}
          fieldLabels={fieldLabels}
          problems={problems}
          required
        />
      </div>
    </Dialog>
  );
}
