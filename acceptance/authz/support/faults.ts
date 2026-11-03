/** Trusted disposable-stack controls for P2/14; no production debug endpoints. */
import { spawn, execFile, exec } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { promisify } from 'node:util';
import assert from 'node:assert/strict';
import { connect, credsAuthenticator, DeliverPolicy, type JsMsg, type NatsConnection } from 'nats';

const args = ['-X', '-q', '-A', '-t', '-v', 'ON_ERROR_STOP=1'];
export async function sql(statement: string, variables: Record<string, string> = {}): Promise<string[]> {
  const bind = Object.entries(variables).flatMap(([name, value]) => ['-v', `${name}=${value}`]);
  return new Promise((resolve, reject) => {
    const child = execFile('psql', [...args, ...bind], { timeout: 10_000, maxBuffer: 64 * 1024 }, (error, stdout) => {
      if (error) reject(error);
      else resolve(stdout.trim().split('\n').filter(Boolean));
    });
    // psql interpolates its quoted variables on stdin, rather than the server-only -c path.
    child.stdin?.end(statement + '\n');
  });
}

/** Holds only relay partition locks. API writers allocate their event in outbox without
 * touching this table; the test requires actual201 plus the matching queued row while held. */
export async function pauseRelay(): Promise<() => Promise<void>> {
  const child = spawn('psql', args, { stdio: ['pipe', 'pipe', 'pipe'] });
  let output = '';
  let errors = '';
  child.stderr.on('data', (chunk: Buffer) => { errors = (errors + chunk.toString()).slice(-8192); });
  const exited = new Promise<number | null>((resolve, reject) => {
    child.on('error', reject);
    child.on('exit', resolve);
  });
  const locked = new Promise<void>((resolve, reject) => {
    child.stdout.on('data', (chunk: Buffer) => {
      output += chunk.toString();
      if (output.includes('relay-paused')) resolve();
    });
    void exited.then((code) => reject(new Error(`relay lock exited before release: ${code}; ${errors}`)), reject);
  });
  child.stdin.write("BEGIN; SELECT partition FROM outbox_partition ORDER BY partition FOR UPDATE; SELECT 'relay-paused';\n");
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    await Promise.race([locked, new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error('relay partition lock not acquired in 10s')), 10_000);
    })]);
  } catch (error) {
    child.kill('SIGTERM');
    await exited;
    throw error;
  } finally { clearTimeout(timer); }
  return async () => {
    child.stdin.end('ROLLBACK;\n\\q\n');
    const kill = setTimeout(() => child.kill('SIGTERM'), 10_000);
    try {
      const code = await exited;
      if (code !== 0) throw new Error(`relay partition release failed: ${code}; ${errors}`);
    } finally { clearTimeout(kill); }
  };
}

// Raw JetStream transport, without importing another suite's Playwright runner instance.
export const RECORDS_STREAM = 'KELTA_RECORDS';
export const RECOVER_TIMEOUT_MS = Number(process.env.RECOVER_TIMEOUT_MS ?? '180000');
export const NATS_KILL_CMD = process.env.NATS_KILL_CMD ?? null;
export const NATS_RECOVER_CMD = process.env.NATS_RECOVER_CMD ?? null;
const execAsync = promisify(exec);
export async function run(command: string): Promise<void> { await execAsync(command, { timeout: 120_000 }); }
function object(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
async function withNats<T>(read: (connection: NatsConnection) => Promise<T>): Promise<T> {
  if (!process.env.NATS_URL) throw new Error('NATS_URL is required by the disposable runtime fault fixture');
  const credentials = process.env.NATS_CREDS_FILE;
  const connection = await connect({ servers: process.env.NATS_URL, name: 'kn-acceptance-p2-14',
    authenticator: credentials ? credsAuthenticator(readFileSync(credentials)) : undefined,
    user: process.env.NATS_USER, pass: process.env.NATS_PASS, token: process.env.NATS_TOKEN,
    maxReconnectAttempts: 10 });
  try { return await read(connection); }
  finally { await connection.drain().catch(() => connection.close()); }
}
export async function nextSeq(stream: string): Promise<number> {
  return withNats(async (connection) => (await (await connection.jetstreamManager()).streams.info(stream)).state.last_seq + 1);
}
export async function waitForNats(stream: string, timeoutMs: number): Promise<void> {
  const until = Date.now() + timeoutMs;
  while (Date.now() < until) {
    try { await nextSeq(stream); return; }
    catch { await new Promise((resolve) => setTimeout(resolve, 1000)); }
  }
  throw new Error('NATS stream did not recover within the existing recovery bound');
}
export interface Captured {
  readonly subject: string;
  readonly body: Record<string, unknown>;
  readonly headers: Readonly<Record<string, string>>;
}
function captured(message: JsMsg): Captured {
  const value: unknown = message.json();
  if (!object(value)) throw new Error('record event envelope must be an object');
  const headers: Record<string, string> = {};
  for (const name of message.headers?.keys() ?? []) headers[name.toLowerCase()] = message.headers!.get(name);
  return { subject: message.subject, body: value, headers };
}
export function recordFilter(collection: string): string { return `kelta.record.changed.*.${collection}`; }
export function eventsFor(messages: readonly Captured[], recordId: string): Captured[] {
  return messages.filter(({ body }) => object(body.payload) && body.payload.recordId === recordId);
}
export async function collect(stream: string, filter: string, sequence: number, options: { expected: number }): Promise<Captured[]> {
  return withNats(async (connection) => {
    const consumer = await connection.jetstream().consumers.get(stream, {
      filterSubjects: [filter], deliver_policy: DeliverPolicy.StartSequence, opt_start_seq: sequence,
    });
    const messages = await consumer.consume({ max_messages: 256 });
    const out: Captured[] = [];
    const started = Date.now(); let last = started;
    const idle = Number(process.env.SETTLE_MS ?? '2000');
    const bound = Number(process.env.EVENT_TIMEOUT_MS ?? '60000');
    const timer = setInterval(() => {
      if ((out.length >= options.expected && Date.now() - last >= idle) || Date.now() - started >= bound) messages.stop();
    }, 100);
    try { for await (const message of messages) { out.push(captured(message)); last = Date.now(); } }
    finally { clearInterval(timer); }
    return out;
  });
}
export function expectRecordEvent(message: Captured, tenant: string, collection: string): void {
  assert.equal(message.subject, `kelta.record.changed.${tenant}.${collection}`);
  assert.equal(message.body.tenantId, tenant);
  assert.equal(message.body.eventType, 'record.created');
  assert.equal(message.headers['nats-msg-id'], message.body.eventId);
  assert.equal(message.headers['x-tenant-id'], tenant);
  assert.match(message.headers['kelta-outbox-seq'] ?? '', /^\d+$/);
  assert.match(String(message.body.eventId), /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i);
  assert.ok(object(message.body.payload));
  assert.equal(message.body.payload.collectionName, collection);
  assert.equal(message.body.payload.changeType, 'CREATED');
}
