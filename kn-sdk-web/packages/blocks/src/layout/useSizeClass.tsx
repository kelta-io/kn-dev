import { type RefObject, useLayoutEffect, useState } from 'react';
import { type SizeClass, sizeClass } from './size-class.ts';

/**
 * The web host's size port (kn-dev spec p2/44 R2, p2/43 R22): the size class of the element
 * `ref` points at, from a `ResizeObserver`. Before it is measured, and in a host with no
 * `ResizeObserver`, it is `fallback`.
 */
export function useSizeClass(ref: RefObject<HTMLElement | null>, fallback: SizeClass = 'expanded'): SizeClass {
  const [current, setCurrent] = useState<SizeClass>(fallback);
  useLayoutEffect(() => {
    const element = ref.current;
    if (element === null) return undefined;
    const measure = (width: number) => setCurrent(sizeClass(width));
    measure(element.getBoundingClientRect().width || Number.POSITIVE_INFINITY);
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(([entry]) => {
      if (entry !== undefined) measure(entry.contentRect.width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return current;
}
