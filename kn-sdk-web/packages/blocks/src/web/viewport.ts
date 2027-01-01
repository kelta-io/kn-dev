/** The viewport's size class (kn-dev spec p8/28 R9): a drawer sits above the page, so not its container's. */
import { useLayoutEffect, useState } from 'react';
import { type SizeClass, sizeClass } from '../layout/size-class.ts';

/** Whether the window is `px` wide or more; a host without a window is. */
export function useViewportAtLeast(px: number): boolean {
  const [wide, setWide] = useState(() => typeof window === 'undefined' || window.innerWidth >= px);
  useLayoutEffect(() => {
    const measure = (): void => setWide(window.innerWidth >= px);
    measure();
    window.addEventListener('resize', measure);
    return () => window.removeEventListener('resize', measure);
  }, [px]);
  return wide;
}

/** Building a report needs this much room (kn-dev spec p11/04 R34): a host without it does not offer it. */
export const REPORT_BUILDER_WIDTH = 1024;

export function useViewportSizeClass(): SizeClass {
  const [size, setSize] = useState<SizeClass>(() =>
    typeof window === 'undefined' ? 'expanded' : sizeClass(window.innerWidth),
  );
  useLayoutEffect(() => {
    const measure = (): void => setSize(sizeClass(window.innerWidth));
    measure();
    window.addEventListener('resize', measure);
    return () => window.removeEventListener('resize', measure);
  }, []);
  return size;
}
