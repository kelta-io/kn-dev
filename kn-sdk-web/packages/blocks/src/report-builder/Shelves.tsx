/** What a data set is made of (kn-dev spec p11/04 R11, R12): a shelf each, its entries as chips. */
import { Button, cn, Icon, Menu, type MenuItem } from '@kn/ui';
import { type DragEvent, type KeyboardEvent, type ReactNode, useLayoutEffect, useRef, useState } from 'react';
import { move, put, type Target, takeAway } from './actions.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { carry, inHand, letGo, REPORT_DRAG } from './dragging.ts';
import { entriesOf, type Shelf } from './model.ts';
import { problemAt } from './problems.ts';
import { isRecords } from './types.ts';
import { useLabels } from './useLabels.ts';

export function Shelves(): ReactNode {
  const store = useBuilder();
  const { dataset } = store;
  if (dataset === undefined) return null;
  const shelves: readonly Shelf[] = isRecords(dataset)
    ? ['fields']
    : dataset.kind === 'blend'
      ? ['values']
      : ['values', 'rows', 'columns'];
  return (
    <div data-testid="kn-report-builder-shelves" className="flex flex-col gap-2">
      {shelves.map((shelf) => (
        <ShelfRow key={`${dataset.key}:${shelf}`} shelf={shelf} shelves={shelves} />
      ))}
    </div>
  );
}

/** Which place among the chips of `shelf` a pointer is over. */
function placeIn(event: DragEvent<HTMLElement>): number {
  const chips = [...event.currentTarget.querySelectorAll<HTMLElement>('[data-chip]')];
  const before = chips.findIndex((chip) => {
    const box = chip.getBoundingClientRect();
    return event.clientY < box.top || (event.clientY <= box.bottom && event.clientX < box.left + box.width / 2);
  });
  return before < 0 ? chips.length : before;
}

/** Takes what is dropped on a shelf; `place` is the index it lands at. */
export function useDropOn(target: Target, onDone?: () => void): (event: DragEvent<HTMLElement>, place: number) => void {
  const t = useBuilderT();
  const store = useBuilder();
  const { nameOf } = useLabels();
  return (event, place) => {
    const carried = inHand();
    onDone?.();
    if (carried === null) return;
    event.preventDefault();
    letGo();
    if (carried.kind === 'source') {
      put(store, t, carried.source, target, place);
      return;
    }
    if (target === 'filters') {
      store.refuse('notFilter');
      return;
    }
    const { from } = carried;
    const index = from.shelf === target && place > from.index ? place - 1 : place;
    move(store, t, from, { shelf: target, index }, nameOf(from));
  };
}

function ShelfRow({ shelf, shelves }: { readonly shelf: Shelf; readonly shelves: readonly Shelf[] }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const list = useRef<HTMLUListElement>(null);
  const label = useRef<HTMLSpanElement>(null);
  const [over, setOver] = useState<number | null>(null);
  const [active, setActive] = useState(0);
  const focusing = useRef<string | null>(null);
  const labels = useLabels();
  const drop = useDropOn(shelf, () => setOver(null));
  const { dataset, report } = store;
  const entries = dataset === undefined ? [] : entriesOf(dataset, shelf);
  useLayoutEffect(() => {
    const key = focusing.current;
    if (key === null) return;
    const chip = list.current?.querySelector<HTMLElement>(`[data-chip="${CSS.escape(key)}"] [data-main]`);
    if (chip === undefined || chip === null) return;
    focusing.current = null;
    chip.focus();
  });
  if (dataset === undefined || report === null) return null;
  const { selected } = store.state;
  const problems = store.checked?.problems ?? [];
  const tabbed = Math.min(active, entries.length - 1);

  const remove = (index: number): void => {
    const next = entries[index + 1] ?? entries[index - 1];
    focusing.current = next?.key ?? null;
    if (takeAway(store, t, { shelf, index }, labels.nameOf)) store.select(null);
    if (next === undefined) requestAnimationFrame(() => label.current?.focus());
  };
  const shift = (index: number, to: number): void => {
    if (to < 0 || to >= entries.length) return;
    focusing.current = entries[index]?.key ?? null;
    setActive(to);
    move(store, t, { shelf, index }, { shelf, index: to }, labels.nameOf({ shelf, index }));
  };
  const press = (event: KeyboardEvent, index: number): void => {
    const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[event.key];
    if (step !== undefined && event.altKey) shift(index, index + step);
    else if (step !== undefined) {
      const next = entries[index + step];
      if (next === undefined) return;
      focusing.current = next.key;
      setActive(index + step);
    } else if (event.key === 'Delete' || event.key === 'Backspace') remove(index);
    else return;
    event.preventDefault();
  };

  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: a pointer's drop target; the keyboard moves chips with their menu (R35).
    <div
      data-testid={`kn-report-builder-shelf-${shelf}`}
      className={cn(
        'flex min-h-11 items-start gap-2 rounded-md border border-border bg-surface px-3 py-1.5',
        over !== null && 'border-primary bg-accent',
      )}
      onDragOver={(event) => {
        if (inHand() === null) return;
        event.preventDefault();
        setOver(placeIn(event));
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(null);
      }}
      onDrop={(event) => drop(event, placeIn(event))}
    >
      <span
        ref={label}
        id={`kn-report-builder-${shelf}-label`}
        tabIndex={-1}
        className="w-20 shrink-0 pt-1.5 text-muted-fg text-sm"
      >
        {t(`blocks.reportBuilder.shelf.${shelf}`)}
      </span>
      {entries.length === 0 ? (
        <span className="pt-1.5 text-muted-fg text-sm">{t(`blocks.reportBuilder.shelfEmpty.${shelf}`)}</span>
      ) : (
        <ul
          ref={list}
          aria-labelledby={`kn-report-builder-${shelf}-label`}
          className="m-0 flex min-w-0 flex-1 list-none flex-wrap gap-1.5 p-0"
        >
          {entries.map((entry, index) => {
            const place = { shelf, index };
            const name = labels.nameOf(place);
            const problem = problemAt(report, problems, { kind: 'chip', dataset: dataset.key, shelf, index });
            const pressed =
              selected?.kind === 'chip' && selected.place.shelf === shelf && selected.place.index === index;
            const tab = index === tabbed ? 0 : -1;
            const items: MenuItem[] = [
              {
                key: 'left',
                label: t('blocks.reportBuilder.chip.left'),
                disabled: index === 0,
                movesFocus: true,
                onSelect: () => shift(index, index - 1),
              },
              {
                key: 'right',
                label: t('blocks.reportBuilder.chip.right'),
                disabled: index === entries.length - 1,
                movesFocus: true,
                onSelect: () => shift(index, index + 1),
              },
              ...shelves
                .filter((other) => other !== shelf)
                .map((other) => ({
                  key: other,
                  label: t('blocks.reportBuilder.chip.to', { shelf: t(`blocks.reportBuilder.shelf.${other}`) }),
                  onSelect: () =>
                    move(store, t, place, { shelf: other, index: entriesOf(dataset, other).length }, name),
                })),
              {
                key: 'remove',
                label: t('blocks.reportBuilder.chip.remove'),
                icon: 'trash',
                tone: 'danger' as const,
                movesFocus: true,
                onSelect: () => remove(index),
              },
            ];
            return (
              <li
                key={entry.key}
                data-chip={entry.key}
                className={cn(
                  'flex max-w-full items-center rounded border border-border bg-muted text-sm',
                  over === index && 'border-l-4 border-l-primary',
                  pressed && 'border-primary',
                  problem?.severity === 'error' && 'border-danger',
                )}
              >
                <button
                  type="button"
                  data-main=""
                  draggable
                  tabIndex={tab}
                  data-testid="kn-report-builder-chip"
                  aria-pressed={pressed}
                  className="flex min-w-0 items-center gap-1.5 px-2 py-1 text-left"
                  onFocus={() => setActive(index)}
                  onKeyDown={(event) => press(event, index)}
                  onClick={() => store.select(pressed ? null : { kind: 'chip', place })}
                  onDragStart={(event) => {
                    event.dataTransfer.setData(REPORT_DRAG, '');
                    event.dataTransfer.effectAllowed = 'move';
                    carry({ kind: 'chip', from: place });
                  }}
                  onDragEnd={letGo}
                >
                  <span className="truncate">{labels.wordsOf(place)}</span>
                  {problem === undefined ? null : (
                    <span className={problem.severity === 'error' ? 'text-danger' : 'text-muted-fg'}>
                      <Icon name="info" />
                      <span className="sr-only">{problem.detail}</span>
                    </span>
                  )}
                </button>
                <Menu
                  testId="kn-report-builder-chip-menu"
                  trigger={
                    <Button
                      size="icon"
                      variant="ghost"
                      tabIndex={tab}
                      className="size-6"
                      aria-label={t('blocks.reportBuilder.chip.menu', { name })}
                    >
                      <Icon name="ellipsis" />
                    </Button>
                  }
                  items={items}
                />
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
