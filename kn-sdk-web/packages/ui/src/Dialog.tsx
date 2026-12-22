import { AlertDialog as RadixAlertDialog, Dialog as RadixDialog } from 'radix-ui';
import { type PointerEvent, type ReactNode, useRef, useState } from 'react';
import { Button } from './Button.tsx';
import { cn } from './cn.ts';
import { Icon } from './Icon.tsx';
import { useT } from './i18n.tsx';

const overlay = 'fixed inset-0 z-40 bg-fg/40 backdrop-blur-sm';
const panel =
  'fixed top-1/2 left-1/2 z-50 flex max-h-[90vh] w-[min(32rem,calc(100vw-2rem))] -translate-x-1/2 -translate-y-1/2 flex-col gap-4 overflow-auto rounded-lg border border-border bg-surface p-6 text-fg shadow-e3';

const drawerBase =
  'fixed z-50 flex flex-col gap-4 overflow-hidden border-border bg-surface text-fg shadow-e3 outline-none';
const DRAWER_WIDTH = { sm: 'w-[min(22rem,100vw)]', md: 'w-[min(32rem,100vw)]', lg: 'w-[min(48rem,100vw)]' } as const;
/** How far a downward drag on a sheet's title bar closes it, in pixels. */
const SWIPE_CLOSE = 80;

export interface DialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly title: string;
  readonly description?: string;
  readonly children?: ReactNode;
  /** Buttons at the bottom. */
  readonly footer?: ReactNode;
  readonly testId?: string | undefined;
  readonly className?: string;
  /**
   * `drawer` (kn-dev spec p8/28 R9, R21): a panel from the inline end at `size`, or with `sheet` a
   * full-height sheet with its own title bar; the same Radix dialog underneath.
   */
  readonly presentation?: 'dialog' | 'drawer';
  /** A drawer's width. */
  readonly size?: 'sm' | 'md' | 'lg';
  /** A drawer drawn as a full-height sheet (compact); a downward swipe on its title bar closes it. */
  readonly sheet?: boolean;
}

/** The page's heading: where focus lands when a drawer opened with nothing focused (a deep link). */
function focusPageHeading(): void {
  const heading = document.querySelector<HTMLElement>('main h1, h1, [role="heading"][aria-level="1"]');
  if (heading === null) return;
  if (!heading.hasAttribute('tabindex')) heading.setAttribute('tabindex', '-1');
  heading.focus();
}

/**
 * A modal dialog (Radix Dialog). Keyboard: focus moves in and is trapped; Escape closes; focus
 * returns to the opener. ARIA: `role="dialog"`, `aria-modal`, labelled by its title and
 * described by its description.
 */
export function Dialog({
  open,
  onOpenChange,
  title,
  description,
  children,
  footer,
  testId,
  className,
  presentation = 'dialog',
  size = 'md',
  sheet = false,
}: DialogProps): ReactNode {
  const t = useT();
  // The element that had focus when the panel mounted (R7): it gets focus back on close.
  const [opener] = useState<Element | null>(() => (typeof document === 'undefined' ? null : document.activeElement));
  const drag = useRef<number | null>(null);
  if (presentation === 'drawer') {
    const swipe = {
      onPointerDown: (event: PointerEvent) => {
        if (sheet) drag.current = event.clientY;
      },
      onPointerMove: (event: PointerEvent) => {
        if (drag.current !== null && event.clientY - drag.current > SWIPE_CLOSE) {
          drag.current = null;
          onOpenChange(false);
        }
      },
      onPointerUp: () => {
        drag.current = null;
      },
      onPointerCancel: () => {
        drag.current = null;
      },
    };
    return (
      <RadixDialog.Root open={open} onOpenChange={onOpenChange}>
        <RadixDialog.Portal>
          <RadixDialog.Overlay className={overlay} />
          <RadixDialog.Content
            data-testid={testId}
            data-presentation={sheet ? 'sheet' : 'drawer'}
            data-size={size}
            {...(description === undefined ? { 'aria-describedby': undefined } : {})}
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              if (opener instanceof HTMLElement && opener !== document.body && opener.isConnected) opener.focus();
              else focusPageHeading();
            }}
            className={cn(
              drawerBase,
              sheet ? 'inset-0 h-dvh w-screen' : cn('inset-y-0 end-0 h-dvh border-s', DRAWER_WIDTH[size]),
              className,
            )}
          >
            <div
              data-testid={testId === undefined ? undefined : `${testId}-bar`}
              style={sheet ? { touchAction: 'none' } : undefined}
              className="flex items-start justify-between gap-4 border-border border-b p-4"
              {...swipe}
            >
              <RadixDialog.Title className="font-semibold text-lg">{title}</RadixDialog.Title>
              <RadixDialog.Close asChild>
                <Button variant="ghost" size="icon" aria-label={t('ui.dialog.close')}>
                  <Icon name="x" />
                </Button>
              </RadixDialog.Close>
            </div>
            {description === undefined ? null : (
              <RadixDialog.Description className="px-4 text-muted-fg text-sm">{description}</RadixDialog.Description>
            )}
            <div className="min-h-0 flex-1 overflow-auto px-4">{children}</div>
            {footer === undefined ? null : (
              <div className="flex justify-end gap-2 border-border border-t p-4">{footer}</div>
            )}
          </RadixDialog.Content>
        </RadixDialog.Portal>
      </RadixDialog.Root>
    );
  }
  return (
    <RadixDialog.Root open={open} onOpenChange={onOpenChange}>
      <RadixDialog.Portal>
        <RadixDialog.Overlay className={overlay} />
        <RadixDialog.Content
          data-testid={testId}
          className={cn(panel, className)}
          {...(description === undefined ? { 'aria-describedby': undefined } : {})}
        >
          <div className="flex items-start justify-between gap-4">
            <RadixDialog.Title className="font-semibold text-lg">{title}</RadixDialog.Title>
            <RadixDialog.Close asChild>
              <Button variant="ghost" size="icon" aria-label={t('ui.dialog.close')}>
                <Icon name="x" />
              </Button>
            </RadixDialog.Close>
          </div>
          {description === undefined ? null : (
            <RadixDialog.Description className="text-muted-fg text-sm">{description}</RadixDialog.Description>
          )}
          {children}
          {footer === undefined ? null : <div className="flex justify-end gap-2">{footer}</div>}
        </RadixDialog.Content>
      </RadixDialog.Portal>
    </RadixDialog.Root>
  );
}

export interface AlertDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly title: string;
  readonly description: string;
  readonly confirmLabel: string;
  readonly cancelLabel?: string;
  readonly onConfirm: () => void;
  /** `danger` for a destructive action. */
  readonly tone?: 'danger' | 'primary';
  readonly busy?: boolean;
  readonly confirmTestId?: string | undefined;
  readonly testId?: string | undefined;
  readonly children?: ReactNode;
}

/**
 * A confirmation (Radix AlertDialog). Keyboard: focus starts on Cancel; Escape cancels; Enter
 * activates the focused button. ARIA: `role="alertdialog"`, labelled by its title and described
 * by its description.
 */
export function AlertDialog({
  open,
  onOpenChange,
  title,
  description,
  confirmLabel,
  cancelLabel,
  onConfirm,
  tone = 'danger',
  busy = false,
  confirmTestId,
  testId,
  children,
}: AlertDialogProps): ReactNode {
  const t = useT();
  return (
    <RadixAlertDialog.Root open={open} onOpenChange={onOpenChange}>
      <RadixAlertDialog.Portal>
        <RadixAlertDialog.Overlay className={overlay} />
        <RadixAlertDialog.Content data-testid={testId} className={panel}>
          <RadixAlertDialog.Title className="font-semibold text-lg">{title}</RadixAlertDialog.Title>
          <RadixAlertDialog.Description className="text-muted-fg text-sm">{description}</RadixAlertDialog.Description>
          {children}
          <div className="flex justify-end gap-2">
            <RadixAlertDialog.Cancel asChild>
              <Button variant="secondary">{cancelLabel ?? t('ui.dialog.cancel')}</Button>
            </RadixAlertDialog.Cancel>
            <Button
              variant={tone}
              testId={confirmTestId}
              disabled={busy}
              aria-busy={busy || undefined}
              onClick={(event) => {
                event.preventDefault();
                onConfirm();
              }}
            >
              {confirmLabel}
            </Button>
          </div>
        </RadixAlertDialog.Content>
      </RadixAlertDialog.Portal>
    </RadixAlertDialog.Root>
  );
}
