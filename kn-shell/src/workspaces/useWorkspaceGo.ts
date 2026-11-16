// Going to another workspace from the chooser or the switcher (spec p1/11 → Workspaces; R16,
// finding 11): the slug check first; only a found workspace loads `/{slug}/app` (a full page
// load: another tenant's shell). Not found and unavailable stay on the page.
import { useCallback, useEffect, useRef, useState } from 'react';
import type { PageNavigation } from '../auth/navigation.ts';
import type { ApiFactory } from '../boot/ports.ts';
import { shellPaths } from '../boot/tenant.ts';
import { checkSlug } from './slugCheck.ts';

export type GoState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'checking'; readonly slug: string }
  | { readonly kind: 'invalid' }
  | { readonly kind: 'not-found'; readonly slug: string }
  | { readonly kind: 'unavailable'; readonly slug: string }
  | { readonly kind: 'leaving'; readonly slug: string };

export function useWorkspaceGo(
  apiFor: ApiFactory,
  navigation: PageNavigation,
): { readonly state: GoState; go(input: string): void; reset(): void } {
  const [state, setState] = useState<GoState>({ kind: 'idle' });
  const controller = useRef<AbortController | null>(null);
  useEffect(() => () => controller.current?.abort(), []);
  const go = useCallback(
    (input: string) => {
      controller.current?.abort();
      const current = new AbortController();
      controller.current = current;
      setState({ kind: 'checking', slug: input });
      void checkSlug(input, apiFor, current.signal).then(
        (result) => {
          if (current.signal.aborted) {
            return;
          }
          if (result.kind === 'found') {
            setState({ kind: 'leaving', slug: result.slug });
            navigation.assign(shellPaths.app(result.slug));
          } else {
            setState(result);
          }
        },
        () => {
          if (!current.signal.aborted) {
            setState({ kind: 'unavailable', slug: input });
          }
        },
      );
    },
    [apiFor, navigation],
  );
  const reset = useCallback(() => setState({ kind: 'idle' }), []);
  return { state, go, reset };
}
