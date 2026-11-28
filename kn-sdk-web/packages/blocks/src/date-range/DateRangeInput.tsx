/**
 * `kn.date-range-input`, the web renderer (kn-dev spec p2/43 R27–R32): presets and a custom range
 * that write the named view state entries in one commit. The first range is written by the view
 * runtime's `stateInit: date-range` before any source starts (R31); this control writes the next
 * ones. Refresh resolves the current choice again with the clock's new `now` and rereads every
 * source bound to the entries, even when no value changed. There is no timer.
 */
import { Button, useT } from '@kn/ui';
import { type ReactNode, useContext, useId, useState } from 'react';
import { useViewSource } from '../view-runtime/sourcePort.ts';
import { ViewStateContext } from '../view-runtime/statePort.ts';
import { dateRangeEntries, dateRangeTargets, rangeEntries, startPreset, type ViewClock } from './init.ts';
import { type CustomRange, customRangeValid, type Granularity, type Preset, presetByKey } from './model.ts';
import { instantOf, instantText, localTime } from './zone.ts';

export interface DateRangeInputProps {
  readonly fromState: string;
  readonly toState: string;
  readonly previousFromState?: string | undefined;
  readonly previousToState?: string | undefined;
  readonly presetState?: string | undefined;
  /** The preset keys offered, in order. */
  readonly presets?: readonly string[] | undefined;
  readonly defaultPreset?: string | undefined;
  /** Allow a hand-set range; default true. */
  readonly custom?: boolean | undefined;
  readonly granularity?: Granularity | undefined;
  /** Presets shown as buttons; the rest are in a menu. Default 5. */
  readonly inlinePresets?: number | undefined;
  /** The group's accessible name; default `blocks.dateRange.label`. */
  readonly label?: string | undefined;
  readonly testId?: string | undefined;
}

const DEFAULT_KEYS = ['24h', '7d', '30d', '90d'] as const;
const CUSTOM = 'custom';

/** The clock outside a view: the device's now and zone, weeks from Monday. */
function deviceClock(): ViewClock {
  return {
    now: new Date().toISOString(),
    timeZone: new Intl.DateTimeFormat().resolvedOptions().timeZone ?? 'UTC',
    weekStart: 1,
  };
}

/** A bound as the input shows it: `YYYY-MM-DD` or the local `YYYY-MM-DDTHH:mm` in the zone. */
function inputText(bound: string | null | undefined, granularity: Granularity, timeZone: string): string {
  if (typeof bound !== 'string' || bound === '') return '';
  if (granularity === 'date') return bound.slice(0, 10);
  const instant = Date.parse(bound);
  if (Number.isNaN(instant)) return '';
  const wall = localTime(instant, timeZone);
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${wall.year}-${pad(wall.month)}-${pad(wall.day)}T${pad(wall.hour)}:${pad(wall.minute)}`;
}

/** The input's text as a bound: the date itself, or the instant of the local time in the zone. */
function boundOf(text: string, granularity: Granularity, timeZone: string): string | null {
  if (granularity === 'date') return /^\d{4}-\d{2}-\d{2}$/.test(text) ? text : null;
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(text);
  if (match === null) return null;
  const [, y, m, d, h, min] = match.map(Number) as [number, number, number, number, number, number];
  return instantText(instantOf(timeZone, y, m, d, h, min));
}

/** Presets and a custom range over named view state entries (kn-dev spec p2/43). */
export function DateRangeInput(props: DateRangeInputProps): ReactNode {
  const {
    presets = DEFAULT_KEYS,
    custom = true,
    granularity = 'datetime',
    inlinePresets = 5,
    label,
    testId = 'kn-date-range',
  } = props;
  const t = useT();
  const port = useContext(ViewStateContext);
  const sources = useViewSource();
  const targets = dateRangeTargets(props as unknown as Readonly<Record<string, unknown>>);
  const offered = presets.map((key) => presetByKey(key)).filter((preset): preset is Preset => preset !== undefined);
  const presetValue = props.presetState === undefined ? undefined : port?.value(props.presetState);
  const [chosen, setChosen] = useState<string>(() =>
    typeof presetValue === 'string' ? presetValue : ((targets === null ? undefined : startPreset(targets))?.key ?? ''),
  );
  const selected = typeof presetValue === 'string' ? presetValue : chosen;
  const [editing, setEditing] = useState(false);
  const clock = port?.clock() ?? deviceClock();
  const [fromText, setFromText] = useState('');
  const [toText, setToText] = useState('');
  const [problem, setProblem] = useState<string | null>(null);
  const fromId = useId();
  const toId = useId();
  const menuId = useId();

  if (targets === null) {
    return null;
  }
  // A preset's label is the view's data copy (`core.ui-messages`), read like a `$message`.
  const presetText = (preset: Preset): string => {
    const text = sources?.resolve({ $message: preset.label });
    return text?.kind === 'value' && typeof text.value === 'string'
      ? text.value
      : t('blocks.dateRange.presetKey', { key: preset.key });
  };
  const names = dateRangeEntries(props as unknown as Readonly<Record<string, unknown>>);

  function write(choice: Preset | CustomRange, key: string): boolean {
    const now = port?.clock() ?? deviceClock();
    const entries = targets === null ? null : rangeEntries(targets, choice, now);
    if (entries === null) return false;
    if (port !== null && !port.writeAll(entries)) return false;
    setChosen(key);
    return true;
  }

  function choosePreset(preset: Preset): void {
    setProblem(null);
    write(preset, preset.key);
  }

  function openCustom(): void {
    const from = port?.value(targets?.fromState ?? '');
    const to = port?.value(targets?.toState ?? '');
    setFromText(inputText(typeof from === 'string' ? from : null, granularity, clock.timeZone));
    setToText(inputText(typeof to === 'string' ? to : null, granularity, clock.timeZone));
    setProblem(null);
    setEditing((current) => !current);
  }

  function apply(): void {
    const from = boundOf(fromText, granularity, clock.timeZone);
    const to = boundOf(toText, granularity, clock.timeZone);
    // A range whose from is not before its to writes nothing (R32).
    if (from === null || to === null || !customRangeValid(from, to, clock.timeZone)) {
      setProblem('blocks.dateRange.order');
      return;
    }
    if (write({ custom: { from, to } }, CUSTOM)) {
      setProblem(null);
      setEditing(false);
    }
  }

  function refresh(): void {
    const preset = presetByKey(selected);
    if (preset !== undefined) {
      write(preset, preset.key);
    }
    port?.refresh(names);
  }

  const inline = offered.slice(0, Math.max(0, inlinePresets));
  const more = offered.slice(inline.length);
  const inMenu = more.some((preset) => preset.key === selected);
  const inputType = granularity === 'date' ? 'date' : 'datetime-local';

  return (
    <fieldset
      data-testid={testId}
      aria-label={label ?? t('blocks.dateRange.label')}
      className="flex flex-col gap-2 border-0 p-0"
    >
      <div className="flex flex-wrap items-center gap-2">
        <div className="inline-flex flex-wrap rounded-md border border-border">
          {inline.map((preset) => (
            <button
              key={preset.key}
              type="button"
              data-testid={`kn-date-range-preset-${preset.key}`}
              aria-pressed={selected === preset.key}
              onClick={() => choosePreset(preset)}
              className="px-2 py-1 text-sm aria-pressed:bg-primary aria-pressed:text-primary-fg"
            >
              {presetText(preset)}
            </button>
          ))}
        </div>
        {more.length === 0 ? null : (
          <>
            <label htmlFor={menuId} className="sr-only">
              {t('blocks.dateRange.more')}
            </label>
            <select
              id={menuId}
              data-testid={`${testId}-more`}
              value={inMenu ? selected : ''}
              onChange={(event) => {
                const preset = presetByKey(event.target.value);
                if (preset !== undefined) choosePreset(preset);
              }}
              className="rounded-md border border-input-border bg-bg px-2 py-1 text-sm"
            >
              <option value="">{t('blocks.dateRange.more')}</option>
              {more.map((preset) => (
                <option key={preset.key} value={preset.key} data-testid={`kn-date-range-preset-${preset.key}`}>
                  {presetText(preset)}
                </option>
              ))}
            </select>
          </>
        )}
        {custom ? (
          <Button
            testId="kn-date-range-custom"
            variant="secondary"
            size="sm"
            aria-expanded={editing}
            aria-pressed={selected === CUSTOM}
            onClick={openCustom}
          >
            {t('blocks.dateRange.custom')}
          </Button>
        ) : null}
        <Button testId="kn-date-range-refresh" variant="ghost" size="sm" onClick={refresh}>
          {t('blocks.dateRange.refresh')}
        </Button>
      </div>
      {editing ? (
        <div data-testid={`${testId}-custom-range`} className="flex flex-wrap items-end gap-2">
          <div className="flex flex-col gap-1">
            <label htmlFor={fromId} className="text-muted-fg text-xs">
              {t('blocks.dateRange.from')}
            </label>
            <input
              id={fromId}
              data-testid={`${testId}-from`}
              type={inputType}
              value={fromText}
              onChange={(event) => setFromText(event.target.value)}
              className="rounded-md border border-input-border bg-bg px-2 py-1 text-sm"
            />
          </div>
          <div className="flex flex-col gap-1">
            <label htmlFor={toId} className="text-muted-fg text-xs">
              {t('blocks.dateRange.to')}
            </label>
            <input
              id={toId}
              data-testid={`${testId}-to`}
              type={inputType}
              value={toText}
              onChange={(event) => setToText(event.target.value)}
              className="rounded-md border border-input-border bg-bg px-2 py-1 text-sm"
            />
          </div>
          <Button testId={`${testId}-apply`} size="sm" onClick={apply}>
            {t('blocks.dateRange.apply')}
          </Button>
          {problem === null ? null : (
            <span role="alert" data-testid={`${testId}-problem`} className="text-danger text-sm">
              {t(problem)}
            </span>
          )}
        </div>
      ) : null}
    </fieldset>
  );
}
