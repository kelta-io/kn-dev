// What a click, a drop and a menu do with a field or a metric (kn-dev spec p11/04 R11), in one place so
// each way says the same.
import type { Translate } from '@kn/ui';
import { type FilterTree, roomFor } from '../filter/model.ts';
import { addCondition, filterOf } from './filters.ts';
import {
  addCount,
  addField,
  addMetric,
  type ChipPlace,
  datasetAt,
  dependants,
  entriesOf,
  moveChip,
  removeChip,
  type Shelf,
  usualShelf,
} from './model.ts';
import type { BuilderStore } from './store.ts';
import type { CardField, CardMetric } from './types.ts';

export type Target = Shelf | 'filters';
/** What is added: a field, a metric or the count of records. */
export type Source =
  | { readonly kind: 'field'; readonly field: CardField }
  | { readonly kind: 'metric'; readonly metric: CardMetric }
  | { readonly kind: 'count' };

const nameOf = (source: Source, t: Translate): string =>
  source.kind === 'field'
    ? source.field.label
    : source.kind === 'metric'
      ? source.metric.label
      : t('blocks.reportBuilder.count');

/** Puts it where asked, or where it usually goes, and opens its settings. */
export function put(store: BuilderStore, t: Translate, source: Source, target?: Target, index?: number): void {
  const { dataset } = store;
  if (dataset === undefined) return;
  const { key } = dataset;
  const name = nameOf(source, t);
  if (target === 'filters') {
    if (source.kind !== 'field' || !source.field.use.includes('filter') || dataset.kind === 'blend') {
      store.refuse('notFilter');
      return;
    }
    if (!roomFor(filterOf(dataset) as FilterTree | undefined, 'condition', [])) {
      store.refuse('full');
      return;
    }
    store.edit((report) => addCondition(report, key, source.field), {
      say: t('blocks.reportBuilder.added', { name, shelf: t('blocks.reportBuilder.shelf.filters') }),
    });
    store.select({ kind: 'filters' });
    return;
  }
  const shelf = target ?? (source.kind === 'field' ? usualShelf(source.field, dataset) : 'values');
  if (source.kind !== 'field' && shelf !== 'values') {
    store.refuse(shelf === 'fields' ? 'notColumn' : 'notKey');
    return;
  }
  const at = index ?? entriesOf(dataset, shelf).length;
  const done = store.attempt(
    (report) => {
      if (source.kind === 'field') return addField(report, key, source.field, shelf, at);
      if (source.kind === 'metric') return addMetric(report, key, source.metric, at);
      return addCount(report, key, t('blocks.reportBuilder.count'));
    },
    t('blocks.reportBuilder.added', { name, shelf: t(`blocks.reportBuilder.shelf.${shelf}`) }),
  );
  if (done) store.select({ kind: 'chip', place: { shelf, index: at } });
}

/** Moves a chip, says where it stands now, and keeps it selected. */
export function move(store: BuilderStore, t: Translate, from: ChipPlace, to: ChipPlace, name: string): void {
  const { dataset } = store;
  if (dataset === undefined) return;
  const fields = store.fields();
  const entry = entriesOf(dataset, from.shelf)[from.index];
  const done = store.attempt(
    (report) => moveChip(report, dataset.key, from, to, (path) => fields.find((field) => field.path === path)),
    t('blocks.reportBuilder.moved', {
      name,
      shelf: t(`blocks.reportBuilder.shelf.${to.shelf}`),
      place: to.index + 1,
    }),
  );
  if (!done) return;
  const { report } = store;
  const now = report === null ? undefined : datasetAt(report, dataset.key);
  const entries = now === undefined ? [] : entriesOf(now, to.shelf);
  const index = entries.findIndex(({ key }) => key === entry?.key);
  store.select({
    kind: 'chip',
    place: { shelf: to.shelf, index: index < 0 ? Math.min(to.index, entries.length - 1) : index },
  });
}

/** Takes a chip away, and says what went with it: the values worked out from it (R14). */
export function takeAway(
  store: BuilderStore,
  t: Translate,
  place: ChipPlace,
  nameOf: (place: ChipPlace) => string,
): boolean {
  const { dataset } = store;
  const entry = dataset === undefined ? undefined : entriesOf(dataset, place.shelf)[place.index];
  if (dataset === undefined || entry === undefined) return false;
  const values = entriesOf(dataset, 'values');
  const names = (place.shelf === 'values' ? dependants(dataset, entry.key) : []).map((key) =>
    nameOf({ shelf: 'values', index: values.findIndex((value) => value.key === key) }),
  );
  const name = nameOf(place);
  const done = store.attempt(
    (report) => removeChip(report, dataset.key, place),
    t('blocks.reportBuilder.removed', { name }),
  );
  if (done && names.length > 0) {
    store.tell(t('blocks.reportBuilder.removedWith', { name, count: names.length, names: names.join(', ') }));
  }
  return done;
}
