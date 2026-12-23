/**
 * The pointer gesture of a move (kn-dev spec p8/31 R21): a mouse or pen drags after 5px; a touch
 * drags after a long press, so a swipe still scrolls and a tap still opens or selects. A drag
 * never also clicks. This reports where the pointer was released; the block maps it to `to`.
 */
import { type DragEvent, type MouseEvent, type PointerEvent, useEffect, useRef } from 'react';

/** How long a touch is held before it drags, in milliseconds. */
export const LONG_PRESS_MS = 400;
/** A mouse or pen drags after this many pixels. */
const MOUSE_SLOP = 5;
/** A touch that moves this far before the long press is a swipe. */
const TOUCH_SLOP = 10;
/** How long after a drop a `click` of the same gesture is swallowed. */
const CLICK_GUARD_MS = 350;

export interface Drop {
  readonly key: string;
  /** How far the pointer moved. */
  readonly dx: number;
  readonly dy: number;
  /** The dragged element, where it started. */
  readonly source: HTMLElement;
  /** The element under the pointer, the dragged one aside. */
  readonly target: Element | null;
}

export interface DragProps {
  readonly onPointerDown: (event: PointerEvent<HTMLElement>) => void;
  readonly onDragStart: (event: DragEvent<HTMLElement>) => void;
  readonly onContextMenu: (event: MouseEvent<HTMLElement>) => void;
  readonly style: { readonly WebkitTouchCallout: 'none'; readonly userSelect: 'none' };
  readonly 'data-draggable': true;
}

function swallow(event: Event): void {
  event.preventDefault();
  event.stopPropagation();
}

/** The click a release produces follows nothing and selects nothing. */
function guardClick(): void {
  const remove = (): void => {
    window.clearTimeout(timer);
    window.removeEventListener('click', swallow, true);
    window.removeEventListener('pointerdown', remove, true);
  };
  const timer = window.setTimeout(remove, CLICK_GUARD_MS);
  window.addEventListener('click', swallow, true);
  window.addEventListener('pointerdown', remove, true);
}

/** The props that make an item of `key` draggable. */
export function useDrag(onDrop: (drop: Drop) => void): (key: string) => DragProps {
  const drop = useRef(onDrop);
  drop.current = onDrop;
  const active = useRef(false);
  const cancel = useRef<(() => void) | null>(null);

  useEffect(() => {
    // Registered before any touch starts: a listener added mid-gesture cannot stop the scroll.
    const hold = (event: TouchEvent): void => {
      if (active.current && event.cancelable) event.preventDefault();
    };
    window.addEventListener('touchmove', hold, { passive: false });
    return () => {
      window.removeEventListener('touchmove', hold);
      cancel.current?.();
    };
  }, []);

  function start(key: string, down: PointerEvent<HTMLElement>): void {
    if (!down.isPrimary || down.button !== 0) return;
    if ((down.target as Element).closest('[data-no-drag]') !== null) return;
    cancel.current?.();
    const item = down.currentTarget;
    const { clientX: fromX, clientY: fromY, pointerId } = down;
    const touch = down.pointerType === 'touch';
    let timer: number | undefined;
    let moved = false;

    const lift = (): void => {
      active.current = true;
      item.dataset.dragging = 'true';
      item.style.position = item.style.position === '' ? 'relative' : item.style.position;
      item.style.zIndex = '20';
      item.style.opacity = '0.85';
    };
    const settle = (): void => {
      window.clearTimeout(timer);
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', end);
      window.removeEventListener('keydown', onKey, true);
      cancel.current = null;
      if (!active.current) return;
      active.current = false;
      delete item.dataset.dragging;
      for (const property of ['translate', 'z-index', 'opacity', 'pointer-events']) {
        item.style.removeProperty(property);
      }
    };
    const end = (event: globalThis.PointerEvent): void => {
      if (event.pointerId === pointerId) settle();
    };
    const move = (event: globalThis.PointerEvent): void => {
      if (event.pointerId !== pointerId) return;
      const dx = event.clientX - fromX;
      const dy = event.clientY - fromY;
      const distance = Math.hypot(dx, dy);
      if (!active.current) {
        if (touch) {
          if (distance > TOUCH_SLOP) settle();
          return;
        }
        if (distance <= MOUSE_SLOP) return;
        lift();
      }
      moved = moved || distance > MOUSE_SLOP;
      item.style.translate = `${dx}px ${dy}px`;
      item.style.pointerEvents = 'none';
    };
    const up = (event: globalThis.PointerEvent): void => {
      if (event.pointerId !== pointerId) return;
      if (!active.current) {
        settle();
        return;
      }
      guardClick();
      // The dragged item is still transparent to the pointer here.
      item.style.pointerEvents = 'none';
      const target = document.elementFromPoint?.(event.clientX, event.clientY) ?? null;
      settle();
      if (moved) {
        drop.current({ key, dx: event.clientX - fromX, dy: event.clientY - fromY, source: item, target });
      }
    };
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape' || !active.current) return;
      swallow(event);
      guardClick();
      settle();
    };

    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', end);
    window.addEventListener('keydown', onKey, true);
    cancel.current = settle;
    if (touch) timer = window.setTimeout(lift, LONG_PRESS_MS);
  }

  return (key) => ({
    onPointerDown: (event) => start(key, event),
    // The browser's own drag of a link would cancel the pointer.
    onDragStart: (event) => event.preventDefault(),
    onContextMenu: (event) => {
      if (active.current) event.preventDefault();
    },
    style: { WebkitTouchCallout: 'none', userSelect: 'none' },
    'data-draggable': true,
  });
}
