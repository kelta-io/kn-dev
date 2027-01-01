/** The data of a report (kn-dev spec p11/04 §3 C): what there is, what is taken of it, and what it gives. */
import { Button, cn, Icon, NativeSelect } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { Calculated } from './Calculated.tsx';
import { useBuilder, useBuilderT } from './context.tsx';
import { DatasetMenu } from './DatasetMenu.tsx';
import { inHand } from './dragging.ts';
import { conditionsIn, filterOf, partsOf } from './filters.ts';
import { Inspector } from './Inspector.tsx';
import { changeDataset } from './model.ts';
import type { BuilderPort } from './port.ts';
import { problemAt } from './problems.ts';
import { Result } from './Result.tsx';
import { Shelves, useDropOn } from './Shelves.tsx';
import { SidePanel } from './SidePanel.tsx';
import { Sources } from './Sources.tsx';
import { isBlend, isGroups } from './types.ts';
import { useLabels } from './useLabels.ts';

export function DataScreen({ port }: { readonly port: BuilderPort }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  /** The calculated value being written: a new one, or the value at an index. */
  const [calculating, setCalculating] = useState<'new' | number | null>(null);
  const { dataset } = store;
  const { selected } = store.state;
  return (
    <div data-testid="kn-report-builder-data-screen" className="relative flex min-h-0 items-start gap-4">
      <div className="flex w-60 shrink-0 flex-col gap-4">
        <DatasetMenu port={port} />
        <Sources onCalculate={() => setCalculating('new')} />
      </div>
      <div className="flex min-w-0 flex-1 flex-col gap-4">
        <div className="flex flex-col gap-2">
          <Shelves />
          {dataset === undefined || isBlend(dataset) ? null : <FilterShelf />}
          {dataset !== undefined && isGroups(dataset) ? <Compare /> : null}
        </div>
        <Result />
      </div>
      <SidePanel
        label={t('blocks.reportBuilder.inspector.label')}
        open={selected !== null}
        onClose={() => store.select(null)}
      >
        <Inspector onCalculate={setCalculating} />
      </SidePanel>
      {calculating === null ? null : (
        <Calculated index={calculating === 'new' ? null : calculating} onClose={() => setCalculating(null)} />
      )}
    </div>
  );
}

function FilterShelf(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { partOf } = useLabels();
  const [over, setOver] = useState(false);
  const drop = useDropOn('filters', () => setOver(false));
  const { dataset, report } = store;
  if (dataset === undefined || report === null) return null;
  const filter = filterOf(dataset);
  const open = store.state.selected?.kind === 'filters';
  const parts = partsOf(filter);
  const problems = store.checked?.problems ?? [];
  const problem = problemAt(report, problems, { kind: 'filter', dataset: dataset.key });
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: a pointer's drop target; the keyboard adds with a field's menu (R35).
    <div
      data-testid="kn-report-builder-shelf-filters"
      className={cn(
        'flex min-h-11 items-start gap-2 rounded-md border border-border bg-surface px-3 py-1.5',
        over && 'border-primary bg-accent',
        problem?.severity === 'error' && 'border-danger',
      )}
      onDragOver={(event) => {
        if (inHand() === null) return;
        event.preventDefault();
        setOver(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(false);
      }}
      onDrop={(event) => drop(event, 0)}
    >
      <span className="w-20 shrink-0 pt-1.5 text-muted-fg text-sm">{t('blocks.reportBuilder.shelf.filters')}</span>
      <Button
        size="sm"
        variant="ghost"
        aria-pressed={open}
        testId="kn-report-builder-edit-filters"
        className="h-auto min-h-8 min-w-0 flex-1 justify-start whitespace-normal py-1 text-left"
        onClick={() => store.select(open ? null : { kind: 'filters' })}
      >
        {parts.length === 0 ? (
          <>
            <Icon name="plus" />
            {t('blocks.reportBuilder.filter.add')}
          </>
        ) : (
          <span>
            {parts
              .map(
                (part) =>
                  partOf(part) ?? t('blocks.reportBuilder.filter.some', { count: conditionsIn({ all: [part] }) }),
              )
              .join(
                t(
                  filter !== undefined && 'any' in filter
                    ? 'blocks.reportBuilder.filter.or'
                    : 'blocks.reportBuilder.filter.and',
                ),
              )}
          </span>
        )}
      </Button>
    </div>
  );
}

function Compare(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { dataset } = store;
  if (dataset === undefined || !isGroups(dataset)) return null;
  return (
    <div className="flex min-h-11 items-center gap-2 rounded-md border border-border bg-surface px-3 py-1.5">
      <span id="kn-report-builder-compare" className="w-20 shrink-0 text-muted-fg text-sm">
        {t('blocks.reportBuilder.compare.label')}
      </span>
      <NativeSelect
        aria-labelledby="kn-report-builder-compare"
        testId="kn-report-builder-compare-select"
        value={dataset.compare ?? ''}
        onChange={(event) => {
          const compare = event.target.value === '' ? undefined : event.target.value;
          store.edit((report) => changeDataset(report, dataset.key, { compare }));
        }}
      >
        <option value="">{t('blocks.reportBuilder.compare.none')}</option>
        <option value="previous">{t('blocks.reportBuilder.compare.previous')}</option>
        <option value="previous-year">{t('blocks.reportBuilder.compare.previousYear')}</option>
      </NativeSelect>
    </div>
  );
}
