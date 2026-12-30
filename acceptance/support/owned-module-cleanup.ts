/** Retry a fresh plan/apply for cleanup of an install owned by the current fixture. */
interface CleanupReply {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Record<string, unknown>;
}

const RETRY_BUDGET_MS = 15_000;
const MAX_RETRIES = 2;

function retryDelay(reply: CleanupReply): number | null {
  const errors = reply.body.errors;
  if (!Array.isArray(errors) || errors.length !== 1) return null;
  const error = errors[0];
  if (typeof error !== 'object' || error === null || !('code' in error)) return null;
  if (reply.status === 409 && error.code === 'PLAN_STALE') return 250;
  if (reply.status !== 503 || error.code !== 'DATABASE_BUSY') return null;
  const after = reply.headers['retry-after'];
  if (after === undefined || !/^[1-9]\d*$/.test(after)) return null;
  const delay = Number(after) * 1000;
  return Number.isFinite(delay) ? delay : null;
}

/** Both refusals mean this attempt did not apply. Never retry an unknown transport outcome,
 * or reuse a plan digest: `planAndApply` must reacquire the current plan on each invocation.
 */
export async function retryOwnedModuleCleanup<T extends CleanupReply>(planAndApply: () => Promise<T>): Promise<T> {
  let reply = await planAndApply();
  const deadline = Date.now() + RETRY_BUDGET_MS;
  for (let retry = 0; retry < MAX_RETRIES; retry += 1) {
    const delay = retryDelay(reply);
    if (delay === null || Date.now() + delay >= deadline) break;
    await new Promise((resolve) => setTimeout(resolve, delay));
    if (Date.now() >= deadline) break;
    reply = await planAndApply();
  }
  return reply;
}
