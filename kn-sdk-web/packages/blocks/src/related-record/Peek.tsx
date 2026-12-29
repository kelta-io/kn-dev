/**
 * The peek (kn-dev spec p8/29): a card with the chosen fields of a referenced record, inline or in
 * a popover that a chip opens on hover or focus. The core builds the card (`PeekModel`) and reads
 * the target; this draws it and keeps the timing, the pointer and the focus (R12, R13, R16).
 */
import { Popover, Skeleton, useT } from '@kn/ui';
import {
  type FocusEvent,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
} from 'react';
import { RouteLink } from '../context.tsx';
import { ModelValue } from '../record-page.tsx';
import type { PeekModel } from './model.ts';

/** Hover opens after this (R12); focus opens at once. */
export const PEEK_OPEN_MS = 400;
/** The popover closes this long after the pointer and the focus have left both parts (R12). */
export const PEEK_CLOSE_MS = 150;

/** The one open peek's close, so a second opening closes the first (R12: only one is open). */
let activePeek: (() => void) | undefined;

const FOCUSABLE = 'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"])';

/** The card: the title, the value with its icon, each chosen field, and Open (R5), or its loading and unavailable states (R7, R14). */
export function PeekCard({
  peek,
  testId = 'related-record-card',
}: {
  readonly peek: PeekModel;
  readonly testId?: string;
}): ReactNode {
  const t = useT();
  if (peek.status === 'loading') {
    return (
      <div
        data-testid={`${testId}-loading`}
        role="status"
        aria-label={peek.loadingLabel ?? t('blocks.relatedRecord.loading')}
        className="flex w-64 max-w-full flex-col gap-2"
      >
        <Skeleton className="h-3 w-1/3" />
        <Skeleton className="h-4 w-2/3" />
        <Skeleton className="h-3 w-full" />
        <Skeleton className="h-3 w-5/6" />
      </div>
    );
  }
  if (peek.status === 'empty') {
    return (
      <div data-testid={testId} className="flex w-64 max-w-full flex-col gap-1">
        <p className="m-0 font-medium text-muted-fg text-xs">{peek.title}</p>
        {peek.value === undefined ? (
          <span className="text-muted-fg">{t('blocks.relatedRecord.none')}</span>
        ) : (
          <ModelValue value={peek.value} linked={false} />
        )}
      </div>
    );
  }
  const rows = peek.rows ?? [];
  return (
    <div data-testid={testId} className="flex w-64 max-w-full flex-col gap-2">
      <p className="m-0 font-medium text-muted-fg text-xs">{peek.title}</p>
      {peek.value === undefined ? null : (
        <div data-testid={`${testId}-value`} className="font-medium text-fg">
          <ModelValue value={peek.value} linked={false} />
        </div>
      )}
      {rows.length === 0 ? null : (
        <dl data-testid={`${testId}-rows`} className="m-0 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm">
          {rows.map((row, index) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: one field may be listed twice (kn-dev spec p8/40 R23)
            <div key={`${index}:${row.field}`} className="contents">
              <dt className="text-muted-fg text-xs">{row.label}</dt>
              <dd className="m-0 min-w-0 text-fg">
                <ModelValue value={row.value} />
              </dd>
            </div>
          ))}
        </dl>
      )}
      {peek.status === 'ready' && peek.open !== undefined ? (
        <RouteLink
          route={peek.open.route}
          params={peek.open.params}
          query={peek.open.query}
          testId={`${testId}-open`}
          className="self-start text-primary text-sm underline-offset-4 hover:underline"
        >
          {peek.openLabel ?? t('blocks.relatedRecord.open')}
        </RouteLink>
      ) : null}
    </div>
  );
}

interface Held {
  chipPointer: boolean;
  cardPointer: boolean;
  chipFocus: boolean;
  cardFocus: boolean;
}

/**
 * A chip (a reference value drawn as a link) that opens its card on hover after 400 ms or at once
 * on focus (R10, R12, R13). It stays while the pointer is over the chip or the card or focus is in
 * either, closes 150 ms after both have left, and closes on `Escape` before anything under it.
 * Opening sends `peek {field}`, closing `peekClose {field}` (R14, R16). A click follows the link as
 * it always did; touch has no hover, so a tap opens nothing (R15). `children` draws the chip and
 * gets the id of the open card for `aria-describedby`.
 */
export function PeekAnchor({
  peek,
  field,
  name,
  dispatch,
  children,
}: {
  readonly peek: PeekModel;
  readonly field: string;
  /** The display value: the card's accessible name. */
  readonly name: string;
  readonly dispatch: (event: string, payload?: unknown) => void;
  readonly children: (describedBy: string | undefined) => ReactNode;
}): ReactNode {
  const id = useId();
  const [open, setOpen] = useState(false);
  const isOpen = useRef(false);
  /** `peek` was sent for the open card: its `peekClose` follows (R14). */
  const asked = useRef(false);
  const status = useRef(peek.status);
  status.current = peek.status;
  const held = useRef<Held>({ chipPointer: false, cardPointer: false, chipFocus: false, cardFocus: false });
  const openTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const chip = useRef<HTMLSpanElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const sent = useRef({ field, dispatch });
  sent.current = { field, dispatch };

  const close = useCallback((): void => {
    clearTimeout(openTimer.current);
    clearTimeout(closeTimer.current);
    held.current.cardPointer = false;
    held.current.cardFocus = false;
    if (!isOpen.current) return;
    isOpen.current = false;
    setOpen(false);
    if (activePeek === close) activePeek = undefined;
    if (asked.current) {
      asked.current = false;
      sent.current.dispatch('peekClose', { field: sent.current.field });
    }
  }, []);

  const show = useCallback((): void => {
    clearTimeout(openTimer.current);
    clearTimeout(closeTimer.current);
    if (isOpen.current) return;
    if (activePeek !== undefined && activePeek !== close) activePeek();
    activePeek = close;
    isOpen.current = true;
    setOpen(true);
    // The core reads only a target the page does not hold, and only for a peek that is open (R14).
    if (status.current === 'loading') {
      asked.current = true;
      sent.current.dispatch('peek', { field: sent.current.field });
    }
  }, [close]);

  /** Closes 150 ms after nothing holds it open; a still-pending open is dropped. */
  const settle = useCallback((): void => {
    const now = held.current;
    if (now.chipPointer || now.cardPointer || now.chipFocus || now.cardFocus) {
      clearTimeout(closeTimer.current);
      return;
    }
    clearTimeout(openTimer.current);
    if (isOpen.current) {
      clearTimeout(closeTimer.current);
      closeTimer.current = setTimeout(close, PEEK_CLOSE_MS);
    }
  }, [close]);

  // Escape closes this peek without moving focus, before anything under it: a drawer's own
  // Escape never sees the key (R12). The window's capture phase runs before any document listener.
  useEffect(() => {
    if (!open) return;
    function onKey(event: globalThis.KeyboardEvent): void {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      event.preventDefault();
      // Focus inside the card would be lost with it: it goes back to the chip, nothing else moves.
      if (card.current?.contains(document.activeElement) === true) {
        chip.current?.querySelector<HTMLElement>(FOCUSABLE)?.focus();
      }
      close();
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, close]);

  useEffect(
    () => () => {
      clearTimeout(openTimer.current);
      clearTimeout(closeTimer.current);
      if (isOpen.current) {
        isOpen.current = false;
        if (activePeek === close) activePeek = undefined;
      }
    },
    [close],
  );

  // A peek the core no longer offers (the record changed) closes.
  const offered = peek.status !== 'empty';
  useEffect(() => {
    if (!offered) close();
  }, [offered, close]);

  if (!offered) return children(undefined);

  const describedBy = open ? id : undefined;
  const hover = (value: boolean, part: 'chipPointer' | 'cardPointer') => (event: PointerEvent) => {
    if (event.pointerType === 'touch') return;
    held.current[part] = value;
    if (value) {
      clearTimeout(closeTimer.current);
      if (part === 'chipPointer' && !isOpen.current) {
        clearTimeout(openTimer.current);
        openTimer.current = setTimeout(show, PEEK_OPEN_MS);
      }
    } else {
      settle();
    }
  };
  const focus = (value: boolean, part: 'chipFocus' | 'cardFocus') => (_event: FocusEvent) => {
    held.current[part] = value;
    if (value) {
      if (part === 'chipFocus') show();
      else clearTimeout(closeTimer.current);
    } else {
      settle();
    }
  };
  function onChipKey(event: KeyboardEvent): void {
    // Tab from the chip reaches the card, which sits at the end of the document (R13).
    if (event.key !== 'Tab' || event.shiftKey || !isOpen.current) return;
    const first = card.current?.querySelector<HTMLElement>(FOCUSABLE);
    if (first !== null && first !== undefined) {
      event.preventDefault();
      first.focus();
    }
  }
  function onCardKey(event: KeyboardEvent): void {
    if (event.key !== 'Tab' || !event.shiftKey) return;
    const first = card.current?.querySelector<HTMLElement>(FOCUSABLE);
    if (first === document.activeElement || document.activeElement === card.current) {
      event.preventDefault();
      chip.current?.querySelector<HTMLElement>(FOCUSABLE)?.focus();
    }
  }

  return (
    <Popover
      anchor
      open={open}
      label={name}
      testId="related-record-peek"
      contentRef={card}
      contentProps={{
        id,
        tabIndex: -1,
        onPointerEnter: hover(true, 'cardPointer'),
        onPointerLeave: hover(false, 'cardPointer'),
        onFocus: focus(true, 'cardFocus'),
        onBlur: focus(false, 'cardFocus'),
        onKeyDown: onCardKey,
      }}
      onOpenChange={(next) => {
        if (!next) close();
      }}
      trigger={
        // biome-ignore lint/a11y/noStaticElementInteractions: the link inside is the control; this only listens to its pointer, focus and Tab
        <span
          ref={chip}
          data-testid="related-record-chip"
          className="inline-flex min-w-0"
          onPointerEnter={hover(true, 'chipPointer')}
          onPointerLeave={hover(false, 'chipPointer')}
          onFocus={focus(true, 'chipFocus')}
          onBlur={focus(false, 'chipFocus')}
          onKeyDown={onChipKey}
        >
          {children(describedBy)}
        </span>
      }
    >
      <PeekCard peek={peek} />
    </Popover>
  );
}
