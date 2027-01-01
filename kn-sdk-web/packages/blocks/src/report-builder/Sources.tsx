/**
 * What there is to report on (kn-dev spec p11/04 R10): metrics and fields, searched, with references
 * that open. A click adds where the entry usually goes; a drag or the menu says where.
 */
import { Button, Icon, Input, Menu, Skeleton } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useLayoutEffect, useRef, useState } from 'react';
import { put, type Source, type Target } from './actions.ts';
import { ALL_ROWS, type CatalogRow, rowsOf, windowOf } from './catalog.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { carry, letGo, REPORT_DRAG } from './dragging.ts';
import { isRecords } from './types.ts';

const ROW = 32;
const ICONS: Readonly<Record<string, string>> = {
  money: 'hash',
  number: 'hash',
  date: 'calendar',
  datetime: 'calendar',
  boolean: 'toggle-left',
  picklist: 'list',
  reference: 'link',
};

export function Sources({ onCalculate }: { readonly onCalculate: () => void }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { search, failedCards } = store.state;
  const { dataset } = store;
  const catalog = store.catalog();
  const rows = catalog === null ? [] : rowsOf(catalog, dataset);
  const collection = (dataset as { collection?: string } | undefined)?.collection;
  const mayCalculate = dataset !== undefined && !isRecords(dataset);
  return (
    <section
      data-testid="kn-report-builder-sources"
      aria-label={t('blocks.reportBuilder.sources.label')}
      className="flex min-w-0 flex-col gap-2"
    >
      {collection === undefined ? (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.sources.blend')}</p>
      ) : (
        <>
          <Input
            type="search"
            testId="kn-report-builder-fields-search"
            aria-label={t('blocks.reportBuilder.sources.search')}
            placeholder={t('blocks.reportBuilder.sources.search')}
            value={search}
            onChange={(event) => store.search(event.target.value)}
          />
          {catalog === null && !failedCards.has(collection) ? <Skeleton className="h-64 w-full" /> : null}
          {catalog === null && failedCards.has(collection) ? (
            <div className="flex flex-col items-start gap-2 text-sm">
              <span>{t('blocks.reportBuilder.sources.failed')}</span>
              <Button size="sm" variant="secondary" onClick={() => void store.read(collection)}>
                {t('blocks.reportBuilder.retry')}
              </Button>
            </div>
          ) : null}
          {catalog !== null && rows.length === 0 ? (
            <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.sources.noMatch')}</p>
          ) : null}
          {rows.length === 0 ? null : <Rows key={collection} rows={rows} />}
        </>
      )}
      {mayCalculate ? (
        <Button size="sm" variant="secondary" testId="kn-report-builder-calculate" onClick={onCalculate}>
          <Icon name="square-function" />
          {t('blocks.reportBuilder.calculated.add')}
        </Button>
      ) : null}
    </section>
  );
}

const sourceOf = (row: CatalogRow): Source | null =>
  row.kind === 'field'
    ? { kind: 'field', field: row.field }
    : row.kind === 'metric'
      ? { kind: 'metric', metric: row.metric }
      : null;

function Rows({ rows }: { readonly rows: readonly CatalogRow[] }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const list = useRef<HTMLDivElement>(null);
  const [active, setActive] = useState('');
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(480);
  const focusing = useRef(false);
  const stops = rows.filter((row) => sourceOf(row) !== null);
  const at = stops.some(({ id }) => id === active) ? active : (stops[0]?.id ?? '');
  const shown = windowOf(rows.length, top, height, ROW);
  useLayoutEffect(() => {
    setHeight(list.current?.clientHeight || 480);
  }, []);
  useLayoutEffect(() => {
    if (!focusing.current) return;
    focusing.current = false;
    list.current?.querySelector<HTMLElement>(`[data-row="${CSS.escape(at)}"] [data-main]`)?.focus();
  });

  const go = (id: string | undefined): void => {
    if (id === undefined || list.current === null) return;
    const place = rows.findIndex((row) => row.id === id) * ROW;
    const { scrollTop, clientHeight } = list.current;
    if (place < scrollTop || place + ROW > scrollTop + clientHeight) {
      list.current.scrollTop = Math.max(0, place - clientHeight / 2);
      setTop(list.current.scrollTop);
    }
    focusing.current = true;
    setActive(id);
  };
  const press = (event: KeyboardEvent, row: CatalogRow): void => {
    const index = stops.findIndex(({ id }) => id === row.id);
    const folder = row.kind === 'field' && row.open !== null ? row : undefined;
    if (event.key === 'ArrowDown') go(stops[index + 1]?.id);
    else if (event.key === 'ArrowUp') go(stops[index - 1]?.id);
    else if (event.key === 'Home') go(stops[0]?.id);
    else if (event.key === 'End') go(stops.at(-1)?.id);
    else if (event.key === 'ArrowRight' && folder !== undefined) {
      if (folder.open) go(stops[index + 1]?.id);
      else store.toggle(folder.field.path);
    } else if (event.key === 'ArrowLeft' && folder?.open) store.toggle(folder.field.path);
    else return;
    event.preventDefault();
  };
  const targets: readonly Target[] =
    store.dataset !== undefined && isRecords(store.dataset)
      ? ['fields', 'filters']
      : ['values', 'rows', 'columns', 'filters'];

  return (
    <div
      ref={list}
      data-testid="kn-report-builder-fields"
      data-rows={rows.length}
      className="relative max-h-[60vh] overflow-y-auto"
      onScroll={(event) => {
        if (rows.length > ALL_ROWS) setTop(event.currentTarget.scrollTop);
      }}
    >
      <ul
        className="m-0 list-none p-0"
        aria-label={t('blocks.reportBuilder.sources.list')}
        style={{ paddingTop: shown.from * ROW, paddingBottom: (rows.length - shown.to) * ROW }}
      >
        {rows.slice(shown.from, shown.to).map((row) => {
          if (row.kind === 'heading') {
            return (
              <li key={row.id} className="flex h-8 items-end pb-1 font-medium text-muted-fg text-xs">
                {t(`blocks.reportBuilder.sources.${row.heading}`)}
              </li>
            );
          }
          if (row.kind === 'loading') {
            return (
              <li key={row.id} className="h-8 text-muted-fg text-xs" style={{ paddingInlineStart: `${row.level}rem` }}>
                {t('blocks.reportBuilder.sources.loading')}
              </li>
            );
          }
          const source = sourceOf(row) as Source;
          const label = row.kind === 'field' ? row.field.label : row.metric.label;
          const help = row.kind === 'field' ? row.field.help : row.metric.description;
          const tab = row.id === at ? 0 : -1;
          return (
            <li
              key={row.id}
              data-row={row.id}
              data-used={row.used}
              className="group flex h-8 items-center gap-1 rounded hover:bg-accent"
              style={{ paddingInlineStart: row.kind === 'field' ? `${row.level}rem` : 0 }}
            >
              {row.kind === 'field' && row.open !== null ? (
                <button
                  type="button"
                  tabIndex={-1}
                  className="flex size-5 shrink-0 items-center justify-center"
                  aria-expanded={row.open}
                  aria-label={t('blocks.reportBuilder.sources.open', { name: label })}
                  onClick={() => store.toggle(row.field.path)}
                >
                  <Icon name={row.open ? 'chevron-down' : 'chevron-right'} />
                </button>
              ) : (
                <span className="size-5 shrink-0" />
              )}
              <button
                type="button"
                data-main=""
                draggable
                tabIndex={tab}
                title={help}
                data-testid="kn-report-builder-field"
                data-field={row.kind === 'field' ? row.field.path : row.metric.name}
                className="flex min-w-0 flex-1 items-center gap-2 text-left text-sm"
                {...(row.kind === 'field' && row.open !== null ? { 'aria-expanded': row.open } : {})}
                onFocus={() => setActive(row.id)}
                onKeyDown={(event) => press(event, row)}
                onClick={() => put(store, t, source)}
                onDragStart={(event) => {
                  event.dataTransfer.setData(REPORT_DRAG, '');
                  event.dataTransfer.effectAllowed = 'copy';
                  carry({ kind: 'source', source });
                }}
                onDragEnd={letGo}
              >
                <Icon name={row.kind === 'metric' ? 'sigma' : (ICONS[row.field.type] ?? 'text')} />
                <span className="truncate">{label}</span>
                {row.used ? (
                  <span className="ml-auto flex items-center">
                    <Icon name="check" />
                    <span className="sr-only">{t('blocks.reportBuilder.sources.used')}</span>
                  </span>
                ) : null}
              </button>
              <Menu
                testId="kn-report-builder-field-menu"
                trigger={
                  <Button
                    size="icon"
                    variant="ghost"
                    tabIndex={tab}
                    className="size-6"
                    aria-label={t('blocks.reportBuilder.sources.addTo', { name: label })}
                  >
                    <Icon name="ellipsis" />
                  </Button>
                }
                items={targets.map((target) => ({
                  key: target,
                  label: t('blocks.reportBuilder.sources.to', { shelf: t(`blocks.reportBuilder.shelf.${target}`) }),
                  onSelect: () => put(store, t, source, target),
                }))}
              />
            </li>
          );
        })}
      </ul>
    </div>
  );
}
