// Automatic retries of the issuer calls boot makes (discovery, refresh): at most 3, exponential
// backoff, `Retry-After` honored, every wait capped at 10 s (spec p1/11 → Boot, Retries). The
// API client of `@kn/sdk` applies the same policy to reads.

export const MAX_RETRIES = 3;
export const MAX_WAIT_MS = 10_000;
const BASE_WAIT_MS = 500;

export interface RetryDeps {
  sleep: (ms: number) => Promise<void>;
}

export interface Retryable {
  /** `true` for a 503, a timeout or a network failure. */
  readonly retryable: boolean;
  /** `Retry-After` in ms, when the answer sent one. */
  readonly retryAfterMs: number | null;
}

/** The wait before retry `attempt` (0-based). */
export function backoffMs(attempt: number, retryAfterMs: number | null): number {
  const exponential = BASE_WAIT_MS * 2 ** attempt;
  return Math.min(MAX_WAIT_MS, retryAfterMs ?? exponential);
}

/** Parses `Retry-After` (seconds or an HTTP date) into ms; null when absent or unreadable. */
export function parseRetryAfter(value: string | null, now: number = Date.now()): number | null {
  if (value === null || value.trim() === '') {
    return null;
  }
  if (/^\d+$/.test(value.trim())) {
    return Number(value.trim()) * 1000;
  }
  const date = Date.parse(value);
  return Number.isNaN(date) ? null : Math.max(0, date - now);
}

/**
 * Runs `call`; on an error `classify` marks retryable, waits and tries again, at most
 * `MAX_RETRIES` more times. The last error is thrown.
 */
export async function withRetries<T>(
  call: () => Promise<T>,
  classify: (error: unknown) => Retryable,
  deps: RetryDeps,
): Promise<T> {
  for (let attempt = 0; ; attempt += 1) {
    try {
      return await call();
    } catch (error) {
      const { retryable, retryAfterMs } = classify(error);
      if (!retryable || attempt >= MAX_RETRIES) {
        throw error;
      }
      await deps.sleep(backoffMs(attempt, retryAfterMs));
    }
  }
}

export const realSleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));
