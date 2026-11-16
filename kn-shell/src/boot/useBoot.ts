import { useCallback, useEffect, useState } from 'react';
import { type BootDeps, type BootState, runBoot } from './machine.ts';

/** Runs boot once per mount (and again on `retry`); a stale run never overwrites a newer one. */
export function useBoot(deps: BootDeps): { state: BootState; retry: () => void } {
  const [state, setState] = useState<BootState>({ kind: 'loading' });
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    // `attempt` re-runs boot on Retry.
    void attempt;
    const controller = new AbortController();
    setState({ kind: 'loading' });
    runBoot(deps, controller.signal).then(
      (next) => {
        if (!controller.signal.aborted) {
          setState(next);
        }
      },
      () => {
        if (!controller.signal.aborted) {
          setState({ kind: 'bootstrap-error', reason: 'unexpected', requestId: null });
        }
      },
    );
    return () => controller.abort();
  }, [deps, attempt]);
  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  return { state, retry };
}
