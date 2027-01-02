import { daysOf, parse } from '../relative.ts';

type Translate = (key: string, values?: Readonly<Record<string, string | number>>) => string;

/** A relative value in words, for a chip: "Me", "today", "today + 14 d", "now -PT6H". */
export function relativeText(value: unknown, t: Translate): string {
  const token = parse(value);
  if (token === null) {
    return JSON.stringify(value);
  }
  if (token.kind === 'user' || token.kind === 'orgNode') {
    return t('blocks.filterBuilder.relative.me');
  }
  const days = daysOf(value);
  if (days !== null) {
    if (days === 0) return t('blocks.filterBuilder.relative.todayText');
    return days > 0
      ? t('blocks.filterBuilder.relative.after', { days })
      : t('blocks.filterBuilder.relative.before', { days: -days });
  }
  const base = t(
    token.kind === 'today' ? 'blocks.filterBuilder.relative.todayText' : 'blocks.filterBuilder.relative.nowText',
  );
  const duration = Object.values(value as Readonly<Record<string, string>>)[0] ?? '';
  return t('blocks.filterBuilder.relative.duration', { base, duration });
}
