/**
 * What a data set leaves out (kn-dev spec p11/04 R16): the one filter editor with its groups, and the values
 * the reader is asked for. The same editor writes a value's own filter (R13).
 */
import { Button, Checkbox, Icon, Input, Label } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { FilterEditor, type FilterTestIds } from '../filter/FilterEditor.tsx';
import { controlFor, type FilterEdit, type FilterField, type FilterTree } from '../filter/model.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { changeParameter, filterField, isAsked, mayAsk, moveParameter, parameterOf } from './filters.ts';
import type { CardField, Filter, Report } from './types.ts';

const PARTS: Omit<FilterTestIds, 'root'> = {
  add: 'kn-report-builder-filter-add',
  addGroup: 'kn-report-builder-filter-add-group',
  mode: 'kn-report-builder-filter-mode',
  row: () => 'kn-report-builder-condition',
  operator: 'kn-report-builder-operator',
  value: 'kn-report-builder-value',
  days: 'kn-report-builder-value',
  stand: 'kn-report-builder-reader',
  ask: 'kn-report-builder-ask-reader',
};

/** A comparison as the report says it: a day is before or after, not less or more. */
export const operatorWords = (op: string, field: Pick<FilterField, 'type' | 'many'>): string =>
  `blocks.reportBuilder.op.${controlFor(field, op) === 'moment' ? `moment.${op}` : op}`;

export interface ReportFilterProps {
  readonly report: Report;
  readonly filter: Filter | undefined;
  readonly fields: readonly CardField[];
  /** `whole` is a step of its own; typing joins what was typed before. */
  readonly onEdit: (edit: FilterEdit, whole: boolean) => void;
  /** The reader may be asked for a value. */
  readonly asks: boolean;
  readonly testId: string;
}

export function ReportFilter({ report, filter, fields, onEdit, asks, testId }: ReportFilterProps): ReactNode {
  const t = useBuilderT();
  return (
    <FilterEditor
      groups
      label={t('blocks.reportBuilder.shelf.filters')}
      fields={fields.map(filterField)}
      filter={filter as FilterTree | undefined}
      onEdit={onEdit}
      operatorLabel={(op, field) => t(operatorWords(op, field))}
      asks={{
        askedOf: (condition) =>
          isAsked(condition) ? labelOf(parameterOf(report, condition)?.label) || condition.value.param : undefined,
        mayAsk: (condition, field) => asks && mayAsk(report, condition, field),
      }}
      testIds={{ root: testId, ...PARTS }}
    />
  );
}

export const labelOf = (label: unknown): string => (typeof label === 'string' ? label : '');

/** What the reader chooses on the report's page (R16): what it is called, its order, whether it must be given. */
export function ReaderControls(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const parameters = store.report?.parameters ?? [];
  if (parameters.length === 0) return null;
  return (
    <section data-testid="kn-report-builder-controls" className="flex flex-col gap-2">
      <h3 className="m-0 font-medium text-sm">{t('blocks.reportBuilder.reader.title')}</h3>
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {parameters.map((parameter, index) => {
          const { key } = parameter;
          const name = labelOf(parameter.label) || key;
          return (
            <li key={key} className="flex flex-col gap-2 rounded-md border border-border p-2">
              <div className="flex items-center gap-1">
                <Input
                  aria-label={t('blocks.reportBuilder.reader.label')}
                  value={labelOf(parameter.label)}
                  maxLength={200}
                  onChange={(event) =>
                    store.edit((now) => changeParameter(now, key, { label: event.target.value || key }))
                  }
                />
                {([-1, 1] as const).map((by) => (
                  <Button
                    key={by}
                    size="icon"
                    variant="ghost"
                    disabled={parameters[index + by] === undefined}
                    aria-label={t(by < 0 ? 'blocks.reportBuilder.reader.up' : 'blocks.reportBuilder.reader.down', {
                      name,
                    })}
                    onClick={() =>
                      store.edit((now) => moveParameter(now, key, by), {
                        whole: true,
                        say: t('blocks.reportBuilder.reader.moved', { name, place: index + by + 1 }),
                      })
                    }
                  >
                    <Icon name={by < 0 ? 'arrow-up' : 'arrow-down'} />
                  </Button>
                ))}
              </div>
              <div className="flex items-center gap-2">
                <Checkbox
                  id={`${id}-${key}`}
                  checked={parameter.required === true}
                  onCheckedChange={(on) =>
                    store.edit((now) => changeParameter(now, key, { required: on === true ? true : undefined }), {
                      whole: true,
                    })
                  }
                />
                <Label htmlFor={`${id}-${key}`}>{t('blocks.reportBuilder.reader.required')}</Label>
              </div>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
