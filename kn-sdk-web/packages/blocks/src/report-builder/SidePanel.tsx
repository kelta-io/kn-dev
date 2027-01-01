/** The right side of a builder screen (kn-dev spec p11/04 R34): beside the page, or over it where there is less room. */
import { Button, cn, Icon } from '@kn/ui';
import { type ReactNode, useEffect, useRef } from 'react';
import { useViewportAtLeast } from '../web/viewport.ts';
import { useBuilderT } from './context.tsx';

/** From this width both side panels stand open. */
const BOTH = 1280;

export interface SidePanelProps {
  readonly label: string;
  /** Something is selected: over the page, the panel shows only then. */
  readonly open: boolean;
  readonly onClose: () => void;
  readonly children: ReactNode;
}

export function SidePanel({ label, open, onClose, children }: SidePanelProps): ReactNode {
  const t = useBuilderT();
  const beside = useViewportAtLeast(BOTH);
  const panel = useRef<HTMLElement>(null);
  const over = !beside && open;
  useEffect(() => {
    if (!over) return;
    const close = (event: KeyboardEvent): void => {
      if (event.key === 'Escape' && !event.defaultPrevented && panel.current?.contains(event.target as Node)) onClose();
    };
    window.addEventListener('keydown', close);
    return () => window.removeEventListener('keydown', close);
  }, [over, onClose]);
  if (!beside && !open) return null;
  return (
    <aside
      ref={panel}
      aria-label={label}
      data-testid="kn-report-builder-side"
      data-over={over}
      className={cn(
        'flex w-72 shrink-0 flex-col gap-3 overflow-y-auto rounded-md border border-border bg-surface p-3',
        over && 'absolute inset-y-0 right-0 z-10 shadow-lg',
      )}
    >
      {over ? (
        <Button size="sm" variant="ghost" className="self-end" onClick={onClose}>
          <Icon name="x" />
          {t('blocks.reportBuilder.close')}
        </Button>
      ) : null}
      {children}
    </aside>
  );
}
