/**
 * The `date-range` state initializer (kn-dev spec p2/43 R31) and the entries a choice writes
 * (R32): a pure function of the node's literal props and the clock. The view runtime runs it
 * before any source starts, so a source bound to the range reads once, with the right range.
 */
import { type CustomRange, DEFAULT_PRESET, type Granularity, type Preset, presetByKey, resolveRange } from './model.ts';

/** The props of `kn.date-range-input` the entries depend on. */
export interface DateRangeTargets {
  readonly fromState: string;
  readonly toState: string;
  readonly previousFromState?: string | undefined;
  readonly previousToState?: string | undefined;
  readonly presetState?: string | undefined;
  readonly presets?: readonly string[] | undefined;
  readonly defaultPreset?: string | undefined;
  readonly granularity?: Granularity | undefined;
}

/** The view runtime's clock: the instant, the zone and `calendar.week-start`. */
export interface ViewClock {
  readonly now: string;
  readonly timeZone: string;
  readonly weekStart: number;
}

/** The state entries a node names, each once: two nodes naming one entry is `VIEW_STATE_ASSIGNMENT`. */
export function dateRangeEntries(props: Readonly<Record<string, unknown>>): string[] {
  return ['fromState', 'toState', 'previousFromState', 'previousToState', 'presetState']
    .map((name) => props[name])
    .filter((value): value is string => typeof value === 'string' && value !== '');
}

function targetsOf(props: Readonly<Record<string, unknown>>): DateRangeTargets | null {
  const text = (name: string): string | undefined =>
    typeof props[name] === 'string' && props[name] !== '' ? (props[name] as string) : undefined;
  const fromState = text('fromState');
  const toState = text('toState');
  if (fromState === undefined || toState === undefined) {
    return null;
  }
  return {
    fromState,
    toState,
    previousFromState: text('previousFromState'),
    previousToState: text('previousToState'),
    presetState: text('presetState'),
    presets: Array.isArray(props.presets) ? (props.presets as string[]) : undefined,
    defaultPreset: text('defaultPreset'),
    granularity: props.granularity === 'date' ? 'date' : 'datetime',
  };
}

/** The preset a node starts on: `defaultPreset` when it names a known one, else `24h` (R29). */
export function startPreset(targets: DateRangeTargets): Preset | undefined {
  return presetByKey(targets.defaultPreset ?? DEFAULT_PRESET) ?? presetByKey(DEFAULT_PRESET);
}

/**
 * The entries for `choice` (a preset or a custom range), all at once (R32): `from`, `to`, and
 * the previous range and the preset key when the node names their entries. `null` when the range
 * does not resolve.
 */
export function rangeEntries(
  targets: DateRangeTargets,
  choice: Preset | CustomRange,
  clock: ViewClock,
): Record<string, string | null> | null {
  let range: ReturnType<typeof resolveRange>;
  try {
    range = resolveRange(choice, clock.now, clock.timeZone, clock.weekStart, targets.granularity ?? 'datetime');
  } catch {
    return null;
  }
  const entries: Record<string, string | null> = { [targets.fromState]: range.from, [targets.toState]: range.to };
  if (targets.previousFromState !== undefined) {
    entries[targets.previousFromState] = range.previousFrom;
  }
  if (targets.previousToState !== undefined) {
    entries[targets.previousToState] = range.previousTo;
  }
  if (targets.presetState !== undefined) {
    entries[targets.presetState] = 'key' in choice ? choice.key : null;
  }
  return entries;
}

/** `stateInit: date-range`: the start preset's entries, or none when the props are not usable. */
export function initDateRange(
  props: Readonly<Record<string, unknown>>,
  clock: ViewClock,
): Record<string, string | null> | null {
  const targets = targetsOf(props);
  const preset = targets === null ? undefined : startPreset(targets);
  return targets === null || preset === undefined ? null : rangeEntries(targets, preset, clock);
}

/** The props as targets, for the block. */
export function dateRangeTargets(props: Readonly<Record<string, unknown>>): DateRangeTargets | null {
  return targetsOf(props);
}
