/**
 * `kn.tabs` and `kn.tab`, the web renderers (kn-dev spec p2/44 R10–R14): the WAI-ARIA tabs
 * pattern with manual activation. The core decides the visible tabs and the selection
 * (`render-models/kn.tabs.v1`) and puts only the selected tab's panel in the tree; a block only
 * moves focus and sends `select {key}`. Without a model (the builder's canvas, R8) every panel
 * shows under its label.
 */
import type { RenderModelTab, RenderModelTabs } from '@kn/protocol';
import { cn, Icon, NativeSelect } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useId, useRef } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { rovingIndex } from './keys.ts';
import { useSizeClass } from './useSizeClass.ts';

/** At compact, more tabs than this become one select (R13). */
const SELECT_PAST = 5;

const tabId = (node: string) => `kn-tab-${node}`;
const panelId = (node: string) => `kn-tab-${node}-panel`;

const isRtl = (element: Element): boolean => element.closest('[dir]')?.getAttribute('dir') === 'rtl';

/** `kn.tabs` in a view. */
export function TabsNode({ props, model, slots, dispatch }: ViewComponentProps<RenderModelTabs>): ReactNode {
  const [ref, size] = useSizeClass<HTMLDivElement>();
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const selectId = useId();
  const label = typeof props.label === 'string' ? props.label : '';
  if (model === undefined) {
    return (
      <div data-testid="kn-tabs" className="flex flex-col gap-3">
        {slots.tabs}
      </div>
    );
  }
  const tabs = model.tabs;
  const onKey = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const next = rovingIndex(event.key, index, tabs.length, 'horizontal', isRtl(event.currentTarget));
    if (next === null) return;
    event.preventDefault();
    buttons.current[next]?.focus();
  };
  const asSelect = size === 'compact' && tabs.length > SELECT_PAST;
  return (
    <div ref={ref} data-testid="kn-tabs" className="flex flex-col gap-3">
      {asSelect ? (
        <label htmlFor={selectId} className="flex items-center gap-2 text-sm">
          <span>{model.selectLabel}</span>
          <NativeSelect
            id={selectId}
            testId="kn-tabs-select"
            aria-label={label}
            value={model.selected ?? ''}
            onChange={(event) => dispatch('select', { key: event.target.value })}
          >
            {tabs.map((tab) => (
              <option key={tab.key} value={tab.key}>
                {tab.label ?? tab.key}
              </option>
            ))}
          </NativeSelect>
        </label>
      ) : (
        <div
          role="tablist"
          aria-label={label}
          className={cn('flex gap-4 border-border border-b', size === 'compact' ? 'overflow-x-auto' : 'flex-wrap')}
        >
          {tabs.map((tab, index) => (
            <button
              key={tab.key}
              ref={(element) => {
                buttons.current[index] = element;
              }}
              type="button"
              role="tab"
              id={tabId(tab.node)}
              data-testid="kn-tabs-tab"
              data-key={tab.key}
              aria-selected={tab.selected}
              aria-controls={panelId(tab.node)}
              tabIndex={tab.selected || (model.selected === null && index === 0) ? 0 : -1}
              onKeyDown={(event) => onKey(event, index)}
              onClick={() => {
                if (!tab.selected) dispatch('select', { key: tab.key });
              }}
              className={cn(
                // Kn-dev spec ops/ui-ledger R13: underline tabs; the active one fg, semibold, 2 px primary.
                '-mb-px flex items-center gap-1.5 whitespace-nowrap border-b-2 px-0.5 py-2 text-sm',
                props.fit === 'fill' && size !== 'compact' ? 'flex-1 justify-center' : '',
                tab.selected
                  ? 'border-primary font-semibold text-fg'
                  : 'border-transparent font-medium text-muted-fg hover:text-fg',
              )}
            >
              {tab.icon === null ? null : <Icon name={tab.icon} />}
              <span>{tab.label ?? tab.key}</span>
              {tab.badge === null || tab.badge === '' ? null : (
                <span className="tone-neutral inline-flex h-5 min-w-5 items-center justify-center rounded-full px-1.5 font-medium text-xs tabular-nums leading-none">
                  {tab.badge}
                </span>
              )}
            </button>
          ))}
        </div>
      )}
      {slots.tabs}
    </div>
  );
}

/** `kn.tab` in a view: its panel when selected; nothing otherwise. */
export function TabNode({ nodeId, props, model, slots }: ViewComponentProps<RenderModelTab>): ReactNode {
  if (model === undefined) {
    return (
      <section
        data-testid="kn-tabs-panel"
        className="flex flex-col gap-2 rounded-md border border-border border-dashed p-2"
      >
        <h3 className="font-medium text-sm">{typeof props.label === 'string' ? props.label : ''}</h3>
        {slots.children}
      </section>
    );
  }
  if (!model.selected) return null;
  return (
    <div
      role="tabpanel"
      id={panelId(nodeId)}
      aria-labelledby={tabId(nodeId)}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the pattern makes the panel a tab stop (R12).
      tabIndex={0}
      data-testid="kn-tabs-panel"
      className="flex flex-col gap-3 focus-visible:outline-2 focus-visible:outline-primary"
    >
      {slots.children}
    </div>
  );
}
