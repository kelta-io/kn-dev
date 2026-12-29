/** A setup write on metadata owned by the current fixture. */
interface MetadataWriteReply {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Record<string, unknown>;
}

const RETRY_BUDGET_MS = 15_000;
const MAX_RETRIES = 2;

function databaseBusy(reply: MetadataWriteReply): boolean {
  const errors = reply.body.errors;
  if (reply.status !== 503 || !Array.isArray(errors) || errors.length !== 1) return false;
  const error = errors[0];
  return typeof error === 'object' && error !== null && 'code' in error && error.code === 'DATABASE_BUSY';
}

/** Repeat only the documented rollback response (p1/08 C23), respecting Retry-After.
 * Used for positive fixture setup only. Direct API contract cases still see every first response.
 */
export async function retryOwnedMetadataWrite<T extends MetadataWriteReply>(send: () => Promise<T>): Promise<T> {
  let reply = await send();
  const deadline = Date.now() + RETRY_BUDGET_MS;
  for (let retry = 0; retry < MAX_RETRIES && databaseBusy(reply); retry += 1) {
    const after = reply.headers['retry-after'];
    if (after === undefined || !/^[1-9]\d*$/.test(after)) break;
    const delay = Number(after) * 1000;
    if (!Number.isFinite(delay) || Date.now() + delay >= deadline) break;
    await new Promise((resolve) => setTimeout(resolve, delay));
    if (Date.now() >= deadline) break;
    reply = await send();
  }
  return reply;
}
