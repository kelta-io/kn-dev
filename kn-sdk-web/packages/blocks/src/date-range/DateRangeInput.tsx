/**
 * `kn.date-range-input`, the web renderer (kn-dev spec p2/43 R27–R32, p2/46 R25): presets and a
 * custom range drawn from the core's model. The core resolves a preset, checks a hand-set range,
 * writes every named entry in one commit and rereads on refresh; this block sends `choose
 * {preset}`, `applyCustom {from, to}` (the editor's texts) and `refresh`. Whether the editor is
 * open and what is typed in it are the block's own; the rest is the model's. There is no timer.
 */
import type { RenderModelDateRangeInput } from '@kn/protocol';
import { Button, useT } from '@kn/ui';
import { type ReactNode, useEffect, useId, useState } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import type { Granularity } from './model.ts';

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
}

const CUSTOM = 'custom';
const TEST_ID = 'kn-date-range';

type Preset = RenderModelDateRangeInput['presets'][number];

/** Presets and a custom range over named view state entries (kn-dev spec p2/43). */
export function DateRangeInputNode({
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelDateRangeInput>): ReactNode {
  const t = useT();
  const { label } = props as unknown as DateRangeInputProps;
  const [editing, setEditing] = useState(false);
  // The model's problem is shown after this editor's own apply, as the block did before.
  const [applied, setApplied] = useState(false);
  const [fromText, setFromText] = useState('');
  const [toText, setToText] = useState('');
  const fromId = useId();
  const toId = useId();
  const menuId = useId();
  const problem = applied ? (model?.problem ?? null) : null;
  const succeeded = applied && model !== undefined && model.problem === null && model.selected === CUSTOM;

  // A refused range keeps the editor open; an accepted one closes it.
  useEffect(() => {
    if (succeeded) {
      setEditing(false);
      setApplied(false);
    }
  }, [succeeded]);

  if (model === undefined) {
    return null;
  }
  const presetText = (preset: Preset): string => preset.text ?? t('blocks.dateRange.presetKey', { key: preset.key });
  const selected = model.selected;

  function choosePreset(key: string): void {
    setApplied(false);
    dispatch('choose', { preset: key });
  }

  function openCustom(): void {
    setFromText(model?.from ?? '');
    setToText(model?.to ?? '');
    setApplied(false);
    setEditing((current) => !current);
  }

  function apply(): void {
    setApplied(true);
    dispatch('applyCustom', { from: fromText, to: toText });
  }

  const inline = model.presets.slice(0, model.inline);
  const more = model.presets.slice(inline.length);
  const inMenu = more.some((preset) => preset.key === selected);
  const inputType = model.granularity === 'date' ? 'date' : 'datetime-local';

  return (
    <fieldset
      data-testid={TEST_ID}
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
              aria-pressed={preset.selected}
              onClick={() => choosePreset(preset.key)}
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
              data-testid={`${TEST_ID}-more`}
              value={inMenu && selected !== null ? selected : ''}
              onChange={(event) => {
                if (more.some((preset) => preset.key === event.target.value)) choosePreset(event.target.value);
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
        {model.custom ? (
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
        <Button testId="kn-date-range-refresh" variant="ghost" size="sm" onClick={() => dispatch('refresh')}>
          {t('blocks.dateRange.refresh')}
        </Button>
      </div>
      {editing ? (
        <div data-testid={`${TEST_ID}-custom-range`} className="flex flex-wrap items-end gap-2">
          <div className="flex flex-col gap-1">
            <label htmlFor={fromId} className="text-muted-fg text-xs">
              {t('blocks.dateRange.from')}
            </label>
            <input
              id={fromId}
              data-testid={`${TEST_ID}-from`}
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
              data-testid={`${TEST_ID}-to`}
              type={inputType}
              value={toText}
              onChange={(event) => setToText(event.target.value)}
              className="rounded-md border border-input-border bg-bg px-2 py-1 text-sm"
            />
          </div>
          <Button testId={`${TEST_ID}-apply`} size="sm" onClick={apply}>
            {t('blocks.dateRange.apply')}
          </Button>
          {problem === null ? null : (
            <span role="alert" data-testid={`${TEST_ID}-problem`} className="text-danger text-sm">
              {t(problem)}
            </span>
          )}
        </div>
      ) : null}
    </fieldset>
  );
}

/** The descriptor's `codeExport` name (`@kn/blocks` `DateRangeInput`): the view path is the only one. */
export { DateRangeInputNode as DateRangeInput };
