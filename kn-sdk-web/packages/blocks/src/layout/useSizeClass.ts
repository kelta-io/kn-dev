/** The size class of an element's own width, through the web host's `ResizeObserver` (spec p2/44 R2). */
import { type RefObject, useLayoutEffect, useRef, useState } from 'react';
import { type SizeClass, sizeClass } from './size-class.ts';

/** Before the container is measured, and in a host with no `ResizeObserver`: the widest layout. */
const UNMEASURED: SizeClass = 'expanded';

export function useSizeClass<T extends HTMLElement>(): [RefObject<T | null>, SizeClass] {
  const ref = useRef<T | null>(null);
  const [size, setSize] = useState<SizeClass>(UNMEASURED);
  useLayoutEffect(() => {
    const element = ref.current;
    if (element === null || typeof ResizeObserver === 'undefined') {
      return;
    }
    const observer = new ResizeObserver(([entry]) => {
      const width = entry?.contentRect.width ?? 0;
      if (width > 0) setSize(sizeClass(width));
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, size];
}
