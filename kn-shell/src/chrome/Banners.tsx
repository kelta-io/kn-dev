// The banners above the whole frame (kn-dev spec p8/36 R10): impersonation, then safe mode. They
// stay at the top of the window, and their height moves the frame's sticky parts down
// (`--kn-banner-height`), so the sidebar's last entry is never pushed out of view.
import { type ReactNode, useLayoutEffect, useRef } from 'react';
import { useShell } from '../shell/context.tsx';
import { ImpersonationBanner } from './ImpersonationBanner.tsx';
import { SafeModeBanner } from './safeMode.tsx';

const HEIGHT = '--kn-banner-height';

export function Banners(): ReactNode {
  const { safeMode } = useShell();
  const element = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const banners = element.current;
    if (banners === null) return undefined;
    const root = document.documentElement.style;
    const measure = (): void => root.setProperty(HEIGHT, `${banners.offsetHeight}px`);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(banners);
    return () => {
      observer.disconnect();
      root.removeProperty(HEIGHT);
    };
  }, []);
  return (
    <div ref={element} data-testid="banners" className="sticky top-0 z-30">
      <ImpersonationBanner />
      {safeMode ? <SafeModeBanner /> : null}
    </div>
  );
}
