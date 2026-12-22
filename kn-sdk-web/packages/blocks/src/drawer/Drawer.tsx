/**
 * `kn.drawer`, the web renderer (kn-dev spec p8/28). The core decides whether it is open and
 * projects it with a `dialog` member (`presentation: drawer`); `CoreView`'s `DialogNode` draws the
 * panel (a side panel, or a full-height sheet at compact) with the title bar, the close button and
 * the focus rules. This component only places the drawer's content and its footer buttons.
 */
import type { ReactNode } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

/** `kn.drawer` in a view. */
export function DrawerNode({ slots }: ViewComponentProps): ReactNode {
  return (
    <div data-testid="kn-drawer" className="flex min-h-full flex-col gap-4 pb-4">
      <div className="flex min-w-0 flex-1 flex-col gap-4">{slots.children}</div>
      {slots.footer === undefined ? null : (
        <div data-testid="kn-drawer-footer" className="flex justify-end gap-2">
          {slots.footer}
        </div>
      )}
    </div>
  );
}
