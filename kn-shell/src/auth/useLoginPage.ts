import { useCallback, useEffect, useRef, useState } from 'react';
import type { ShellConfig } from '../boot/config.ts';
import { loginMode, type SignInDeps, startSignIn } from './login.ts';
import type { IssuerFailure } from './oidc.ts';

export type LoginPageState =
  /** Sign-in is starting (the browser is leaving). */
  | { readonly kind: 'starting' }
  /** Signed out: Sign in only. */
  | { readonly kind: 'signed-out' }
  /** `?error=<code>`: its fixed message and Sign in. */
  | { readonly kind: 'error'; readonly messageKey: string }
  /** No live assignment (kn-dev spec p9/02 §5 Q1): its message and Sign out, no Sign in. */
  | { readonly kind: 'no-assignment'; readonly messageKey: string }
  /** The loop guard refused an automatic trip: "Your session could not be started" and Sign in. */
  | { readonly kind: 'refused' }
  /** Discovery failed: bootstrap-error with Retry; no trip was recorded. */
  | { readonly kind: 'failed'; readonly failure: IssuerFailure };

/**
 * The login page's logic: starts sign-in at once unless signed out or showing an error (R6),
 * through the loop guard; `signIn()` is the Sign in button, a manual trip that is never refused.
 */
export function useLoginPage(
  config: ShellConfig,
  slug: string,
  search: string,
  deps: SignInDeps,
): { state: LoginPageState; signIn: () => void; retry: () => void } {
  const mode = loginMode(search, deps.sessionStorage, slug);
  const [state, setState] = useState<LoginPageState>(() =>
    mode.kind === 'auto' ? { kind: 'starting' } : mode.kind === 'signed-out' ? { kind: 'signed-out' } : mode,
  );
  const started = useRef(false);
  const lastKind = useRef<'automatic' | 'manual'>('automatic');

  const run = useCallback(
    (kind: 'automatic' | 'manual') => {
      lastKind.current = kind;
      setState({ kind: 'starting' });
      void startSignIn(config, slug, kind, deps).then((result) => {
        if (result.kind === 'refused') {
          setState({ kind: 'refused' });
        } else if (result.kind === 'failed') {
          setState({ kind: 'failed', failure: result.error.failure });
        }
      });
    },
    [config, slug, deps],
  );

  useEffect(() => {
    if (mode.kind === 'auto' && !started.current) {
      started.current = true;
      run('automatic');
    }
  }, [mode.kind, run]);

  const signIn = useCallback(() => run('manual'), [run]);
  const retry = useCallback(() => run(lastKind.current), [run]);
  return { state, signIn, retry };
}
