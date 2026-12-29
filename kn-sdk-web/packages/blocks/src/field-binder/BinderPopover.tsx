import { Dialog, Popover } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { MEDIUM_FROM } from '../layout/size-class.ts';

/** A popover beside its trigger; at the compact size class a sheet (kn-dev spec p8/40 R9). */
export function BinderPopover({
  trigger,
  label,
  open,
  onOpenChange,
  children,
}: {
  /** One button: it opens the popover, and gets the focus back when it closes. */
  readonly trigger: (toggle: () => void) => ReactNode;
  readonly label: string;
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly children: ReactNode;
}): ReactNode {
  // Decided as it opens: turning the device does not move an open binder.
  const [sheet, setSheet] = useState(false);
  const change = (next: boolean): void => {
    if (next) setSheet(window.innerWidth < MEDIUM_FROM);
    onOpenChange(next);
  };
  if (sheet) {
    return (
      <>
        {trigger(() => change(!open))}
        {open ? (
          <Dialog open onOpenChange={change} title={label} presentation="drawer" sheet testId="field-binder-sheet">
            <div className="py-4">{children}</div>
          </Dialog>
        ) : null}
      </>
    );
  }
  return (
    <Popover
      trigger={trigger(() => {})}
      open={open}
      onOpenChange={change}
      label={label}
      testId="field-binder-popover"
      className="w-[min(28rem,calc(100vw-2rem))]"
    >
      {children}
    </Popover>
  );
}
