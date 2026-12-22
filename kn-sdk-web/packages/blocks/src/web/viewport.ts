/** The viewport's size class (kn-dev spec p8/28 R9): a drawer sits above the page, so not its container's. */
import { useLayoutEffect, useState } from 'react';
import { type SizeClass, sizeClass } from '../layout/size-class.ts';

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
