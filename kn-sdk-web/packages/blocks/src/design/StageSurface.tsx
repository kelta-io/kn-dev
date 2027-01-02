/**
 * The page a builder edits, drawn by the core, with the stage's marks over it (kn-dev spec p8/45 R14). A
 * pointer selects here; the keyboard selects in the `Outline`.
 */
import { cn } from '@kn/ui';
import { type MouseEvent, type ReactNode, useEffect, useRef, useSyncExternalStore } from 'react';
import type { StageHost } from './host.ts';
import { StageOverlay } from './StageOverlay.tsx';
import { locate } from './tree.ts';

const NODE = '[data-testid^="view-node-"]';
const SELECTED = 'data-layout-selected';

/** The node of the edited tree that `target` is drawn by: one the page brings itself gives way to its holder. */
function nodeOver(target: Element, host: StageHost): string | null {
  for (let at = target.closest(NODE); at !== null; at = at.parentElement?.closest(NODE) ?? null) {
    const id = at.getAttribute('data-testid')?.slice('view-node-'.length) ?? '';
    if (locate(host.definition, id) !== undefined) return id;
  }
  return null;
}

export interface StageSurfaceProps {
  readonly host: StageHost;
  /** Off, the page is only shown: nothing is selected or marked. */
  readonly designing?: boolean;
  readonly className?: string | undefined;
  /** After a pointer selected a node, with what it hit. */
  readonly onPick?: ((id: string, target: Element) => void) | undefined;
  readonly children: ReactNode;
}

export function StageSurface({ host, designing = true, className, onPick, children }: StageSurfaceProps): ReactNode {
  const surface = useRef<HTMLDivElement>(null);
  const selected = useSyncExternalStore(host.subscribe, () => host.selected);
  useEffect(() => {
    const root = surface.current;
    if (!designing || root === null || selected === null) return;
    const clear = (): void => {
      for (const old of root.querySelectorAll(`[${SELECTED}]`)) old.removeAttribute(SELECTED);
    };
    // The page draws on its own schedule: the mark follows the node it draws.
    const mark = (): void => {
      const node = root.querySelector(`[data-testid="view-node-${CSS.escape(selected)}"]`);
      if (node?.hasAttribute(SELECTED) === true) return;
      clear();
      node?.setAttribute(SELECTED, '');
    };
    mark();
    const observer = new MutationObserver(mark);
    observer.observe(root, { childList: true, subtree: true });
    return () => {
      observer.disconnect();
      clear();
    };
  }, [designing, selected]);
  const pick = (event: MouseEvent): void => {
    const { target } = event;
    if (!designing || !(target instanceof Element)) return;
    // The marks are in the surface too: their toolbar and text field take their own clicks.
    if (target.closest('[data-testid="builder-stage-overlay"]') !== null) return;
    const id = nodeOver(target, host);
    // What stands outside every node works as it will for the reader; only the nodes are edited.
    if (id === null) return;
    event.preventDefault();
    event.stopPropagation();
    host.select(id);
    onPick?.(id, target);
  };
  return (
    <div
      ref={surface}
      data-designing={designing}
      className={cn('layout-record relative w-full', className)}
      onClickCapture={pick}
    >
      {children}
      {designing ? <StageOverlay surface={surface} host={host} /> : null}
    </div>
  );
}
