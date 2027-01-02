// What the builder calls an entry of the open data set: a short name, and the checker's words (R12).
import { useMemo } from 'react';
import { type FilterPart as AnyPart, conditionsIn } from '../filter/model.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { type ChipPlace, entriesOf } from './model.ts';
import type { Dataset, FilterPart } from './types.ts';
import { partWords, wordsIn } from './words.ts';

export interface Labels {
  /** The entry's own label, its field's or its metric's. */
  nameOf(place: ChipPlace): string;
  /** What the server says it reads. */
  wordsOf(place: ChipPlace): string;
  /** What the server says a part of the filter reads; until it has, the name of its field. */
  partOf(part: FilterPart): string;
}

export function useLabels(): Labels {
  const t = useBuilderT();
  const store = useBuilder();
  const { dataset, lastChecked } = store;
  const { of } = store.state.runs;
  const fields = store.fields();
  const catalog = store.catalog();
  const words = useMemo(() => wordsIn(of, lastChecked, dataset?.key ?? ''), [of, lastChecked, dataset?.key]);
  const columns = dataset === undefined ? undefined : store.shape(dataset.key);
  const nameOf = ({ shelf, index }: ChipPlace): string => {
    const entry = dataset === undefined ? undefined : entriesOf(dataset, shelf)[index];
    if (entry === undefined) return '';
    const { label, field, metric, calc } = entry as {
      label?: unknown;
      field?: string;
      metric?: string;
      calc?: { expression?: string };
    };
    if (typeof label === 'string' && label !== '') return label;
    const checked = [...(columns?.rowKeys ?? []), ...(columns?.columnKeys ?? []), ...(columns?.values ?? [])].find(
      ({ key }) => key === entry.key,
    )?.label;
    if (checked !== undefined) return checked;
    const known = fields.find(({ path }) => path === field)?.label;
    if (known !== undefined) return known;
    const named = catalog?.card.metrics.find(({ name }) => name === metric)?.label;
    return named ?? calc?.expression ?? (field === undefined ? t('blocks.reportBuilder.count') : field);
  };
  return {
    nameOf,
    wordsOf: (place) => {
      const entry = dataset === undefined ? undefined : entriesOf(dataset, place.shelf)[place.index];
      const own = (entry as { label?: unknown } | undefined)?.label;
      // A name the person gave says more than what it is made of.
      if (typeof own === 'string' && own !== '') return own;
      return (entry === undefined ? undefined : words.entries.get(entry.key)) ?? nameOf(place);
    },
    partOf: (part) => {
      const said = dataset === undefined ? undefined : partWords(words, dataset as Dataset, part);
      if (said !== undefined) return said;
      if ('field' in part) return fields.find(({ path }) => path === part.field)?.label ?? part.field;
      return t('blocks.reportBuilder.filter.some', { count: conditionsIn({ all: [part as AnyPart] }) });
    },
  };
}
