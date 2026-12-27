/**
 * `kn.record-pager`, the web renderer (kn-dev spec p8/30): Previous, the position and Next. The core
 * decides where each goes, turns the list's page and asks before unsaved work is lost; this file
 * draws two buttons, maps the keys the model names while focus is in the split view (or in the pager)
 * outside text entry, keeps focus where it was and says the step in a live region. Events: `next`,
 * `previous`, and `open` for the link to the record's own page in a split list (kn-dev spec p8/36 R25).
 */
import type { RenderModelRecordPager } from '@kn/protocol';
import { Button, cn, Icon } from '@kn/ui';
import { type ReactNode, useEffect, useRef } from 'react';
import { useBlocks } from '../context.tsx';
import { plainClick } from '../plain-click.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

const EMPTY: RenderModelRecordPager = {
  previous: { label: '', disabled: true },
  next: { label: '', disabled: true },
  busy: false,
  keys: { next: 'j', previous: 'k' },
};

const TYPING =
  'input,textarea,select,[contenteditable]:not([contenteditable="false"]),[role="textbox"],[role="combobox"]';

export function RecordPagerNode({ model = EMPTY, dispatch }: ViewComponentProps<RenderModelRecordPager>): ReactNode {
  const { navigation } = useBlocks();
  const root = useRef<HTMLDivElement>(null);
  // Focus was in the pager's scope when a step was asked: put it back should the step remove it.
  const held = useRef(false);
  const latest = useRef(model);
  latest.current = model;

  function scope(): HTMLElement | null {
    return root.current?.closest<HTMLElement>('[data-testid="kn-split-view"]') ?? root.current;
  }
  function step(direction: 'next' | 'previous'): void {
    if (latest.current[direction].disabled) return;
    held.current = scope()?.contains(document.activeElement) === true;
    dispatch(direction);
  }
  const stepped = useRef(step);
  stepped.current = step;

  useEffect(() => {
    const area = scope();
    if (area === null) return undefined;
    const pressed = (event: KeyboardEvent): void => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
      if (!(event.target instanceof Element) || event.target.closest(TYPING) !== null) return;
      const { keys } = latest.current;
      const direction = event.key === keys.next ? 'next' : event.key === keys.previous ? 'previous' : null;
      if (direction === null) return;
      event.preventDefault();
      stepped.current(direction);
    };
    area.addEventListener('keydown', pressed);
    return () => area.removeEventListener('keydown', pressed);
  });

  useEffect(() => {
    if (!held.current || model.busy) return;
    if (document.activeElement === null || document.activeElement === document.body) root.current?.focus();
  });

  const button = (direction: 'next' | 'previous'): ReactNode => {
    const { label, disabled } = model[direction];
    const key = model.keys[direction];
    return (
      // `aria-disabled`, not `disabled`: a button at an end keeps the focus it has.
      <Button
        variant="secondary"
        size="sm"
        testId={`kn-record-pager-${direction}`}
        aria-disabled={disabled || undefined}
        aria-keyshortcuts={key}
        className="aria-disabled:opacity-50"
        onClick={() => step(direction)}
      >
        {direction === 'previous' ? <Icon name="arrow-left" /> : null}
        {label}
        <span aria-hidden="true" className="rounded border border-border px-1 text-xs [@media(pointer:coarse)]:hidden">
          {key}
        </span>
        {direction === 'next' ? <Icon name="arrow-right" /> : null}
      </Button>
    );
  };

  return (
    <div
      ref={root}
      data-testid="kn-record-pager"
      tabIndex={-1}
      aria-busy={model.busy || undefined}
      className={cn('flex flex-wrap items-center gap-2 outline-none', model.fullPage !== undefined && 'kn-record-bar')}
    >
      {button('previous')}
      <span data-testid="kn-record-pager-position" className="text-muted-fg text-sm tabular-nums">
        {model.reason ?? model.position ?? ''}
      </span>
      {button('next')}
      {model.fullPage === undefined ? null : (
        <a
          data-testid="kn-record-pager-full-page"
          href={navigation.href(model.fullPage.link.route, model.fullPage.link.params)}
          className="ms-auto text-primary text-sm underline-offset-2 hover:underline"
          onClick={(event) => {
            if (!plainClick(event)) return;
            event.preventDefault();
            dispatch('open');
          }}
        >
          {model.fullPage.label}
        </a>
      )}
      <span role="status" aria-live="polite" className="sr-only">
        {model.announce ?? ''}
      </span>
    </div>
  );
}
