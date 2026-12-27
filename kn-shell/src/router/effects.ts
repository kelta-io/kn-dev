// Titles and focus (spec p1/11 → Router → Titles and focus; Accessibility): on every navigation
// the shell sets `document.title` to `<route title> · <workspace name>`, moves focus to the
// page's `h1` and announces the title in a polite live region. The first page of a load keeps
// the browser's focus, so the skip link stays the first Tab stop. A replace that changes only the
// query of the same path (a list's sort, filter, page or mode, kn-dev spec p2/28) is the same page
// in a new state, not a navigation: focus stays where the user is. The shell never resets scroll.
import { type Translate, useT } from '@kn/ui';
import { useEffect, useRef, useState } from 'react';
import { type UIMatch, useLocation, useMatches, useNavigationType } from 'react-router';
import { useShell } from '../shell/context.tsx';
import type { RouteHandle } from './navigation.ts';
import { isRebuilt } from './rebuild.ts';

/**
 * The query without a drawer's two parameters (kn-dev spec p8/28 R13): a change of only `panel` and
 * `panelValue` on one path is the same page in a new state, whichever way the entry changed (push,
 * back, forward).
 */
export function withoutPanel(search: string): string {
  const query = new URLSearchParams(search);
  query.delete('panel');
  query.delete('panelValue');
  return query.toString();
}

/** The page's title: the deepest route row's `title` (else its name), or the not-found title. */
export function routeTitle(matches: readonly UIMatch[], t: Translate): string {
  for (let i = matches.length - 1; i >= 0; i -= 1) {
    const handle = matches[i]?.handle as RouteHandle | undefined;
    if (handle?.notFound === true) {
      return t('shell.notFound.page');
    }
    if (handle?.row !== undefined) {
      return handle.row.title ?? handle.row.name;
    }
  }
  return t('app.name');
}

/** How long a page may take to render its `h1` before the shell stops waiting for it. */
export const HEADING_WAIT_MS = 10_000;

/**
 * Focuses the `h1` inside `main` as soon as there is one (a block renders it after its data
 * loads). Returns a cleanup that stops waiting.
 */
export function focusHeadingWhenReady(document: Document, waitMs = HEADING_WAIT_MS): () => void {
  const find = (): HTMLElement | null => document.querySelector<HTMLElement>('main h1');
  const focus = (heading: HTMLElement): void => {
    // A lazy page heading may arrive after the user has opened a modal. Keep the modal's focus
    // trap in control; a closing dialog must not suppress normal navigation focus.
    if (
      document.activeElement?.closest('[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"]')
    ) {
      return;
    }
    if (!heading.hasAttribute('tabindex')) {
      heading.setAttribute('tabindex', '-1');
    }
    heading.focus();
  };
  const found = find();
  if (found !== null) {
    focus(found);
    return () => undefined;
  }
  const observer = new MutationObserver(() => {
    const heading = find();
    if (heading !== null) {
      stop();
      focus(heading);
    }
  });
  const timer = setTimeout(() => observer.disconnect(), waitMs);
  function stop(): void {
    observer.disconnect();
    clearTimeout(timer);
  }
  observer.observe(document.body, { childList: true, subtree: true });
  return stop;
}

/** Runs the title, focus and announcement on each navigation; returns the announcement. */
export function useRouteEffects(): string {
  const t = useT();
  const { workspace } = useShell();
  const location = useLocation();
  const title = routeTitle(useMatches(), t);
  const [announcement, setAnnouncement] = useState('');
  // A page is its path and query: a change of the hash alone (a skip link) moves nothing.
  const page = `${location.pathname}${location.search}`;
  const lastPage = useRef<string | null>(null);
  const lastPath = useRef<string | null>(null);
  const lastBase = useRef<string | null>(null);
  const navigationType = useNavigationType();
  // A rebuild that moved the URL is not a navigation: the mounted page keeps focus (spec p2/33 R29).
  const rebuilt = isRebuilt(location.state);
  useEffect(() => {
    document.title = t('shell.documentTitle', { page: title, workspace: workspace.name });
    const previous = lastPage.current;
    const previousPath = lastPath.current;
    lastPage.current = page;
    lastPath.current = location.pathname;
    const base = withoutPanel(location.search);
    const previousBase = lastBase.current;
    lastBase.current = base;
    // Only a drawer's `panel` and `panelValue` changed on one path (kn-dev spec p8/28 R13).
    const panelOnly = previousPath === location.pathname && previousBase === base;
    // Same route, same params (one path), only the query changed, in place: the page's own state.
    const queryOnly = navigationType === 'REPLACE' && previousPath === location.pathname;
    if (previous === null || previous === page || rebuilt || queryOnly || panelOnly) {
      return undefined;
    }
    setAnnouncement(title);
    return focusHeadingWhenReady(document);
  }, [page, location.pathname, location.search, navigationType, title, t, workspace.name, rebuilt]);
  return announcement;
}
