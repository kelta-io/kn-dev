/**
 * A whole platform of the suite's own (spec specs/p8/44-data-safety.md, slices 44a and 44b): the
 * all-in-one stack of a published commit, with its own compose project, volumes and free ports.
 * Not a test file.
 *
 * Each release runs with its own commit's compose files, as an operator's would: an older `kn`
 * refuses a variable it does not know. Both releases share the project, so the newer one finds the
 * older one's volumes.
 */
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(fileURLToPath(new URL('.', import.meta.url)), '../../..');
const JSON_API = 'application/vnd.api+json';
const TENANT = 'dev';
const REDIRECT = `http://127.0.0.1:53682/${TENANT}/auth/callback`;
/** compose.yaml's own dev login: a stack on this machine only. */
const ADMIN = { username: 'admin@example.test', password: 'kn-dev-correct-horse-battery' };

/** True when this run may start stacks (README.md). */
export const enabled = process.env.KN_OPERATE === '1';

/** The commit named by `variable`, whose images are published. */
export function commitOf(variable: 'KN_OPERATE_FROM' | 'KN_OPERATE_TO'): string {
  const value = process.env[variable] ?? '';
  if (!/^[0-9a-f]{40}$/.test(value)) throw new Error(`${variable} must be a full commit id with published images (README.md)`);
  return value;
}

export interface Ran {
  readonly status: number | null;
  readonly output: string;
}

export interface Answer {
  /** 0 when nothing answered in time. */
  readonly status: number;
  readonly body: Record<string, unknown>;
}

interface Resource {
  readonly id: string;
  readonly attributes: Record<string, unknown>;
}

const freePort = (): Promise<string> =>
  new Promise((done, failed) => {
    const server = createServer();
    server.once('error', failed);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      server.close(() => done(String(typeof address === 'object' && address !== null ? address.port : 0)));
    });
  });

const unescape = (text: string): string =>
  text
    .replace(/&#x2f;|&#47;/gi, '/')
    .replace(/&quot;/g, '"')
    .replace(/&#x27;|&#39;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');

export class Stack {
  private readonly checkouts = new Map<string, string>();
  private password = ADMIN.password;
  private token = '';

  private constructor(
    private readonly project: string,
    private readonly work: string,
    private readonly env: NodeJS.ProcessEnv,
    /** Another compose file for every command, such as a NATS cluster. */
    private readonly overlay: string | null,
  ) {}

  static async create(name: string, overlay: string | null = null): Promise<Stack> {
    const work = mkdtempSync(join(tmpdir(), `kn-operate-${name}-`));
    const env: NodeJS.ProcessEnv = {
      ...process.env,
      GH_TOKEN: 'unused',
      KN_DEV_HTTP_PORT: await freePort(),
      KN_DEV_POSTGRES_PORT: await freePort(),
      KN_DEV_NATS_PORT: await freePort(),
    };
    let file: string | null = null;
    if (overlay !== null) {
      file = join(work, 'overlay.yaml');
      writeFileSync(file, overlay);
    }
    return new Stack(`kn-operate-${name}-${process.pid}`, work, env, file);
  }

  get origin(): string {
    return `http://localhost:${this.env.KN_DEV_HTTP_PORT ?? ''}`;
  }

  /** The folder with `commit`'s own compose files, and its published `kn` image in them. */
  private checkout(commit: string): string {
    const known = this.checkouts.get(commit);
    if (known !== undefined) return known;
    const dir = join(this.work, commit.slice(0, 12));
    mkdirSync(dir);
    const files = execFileSync('git', ['-C', ROOT, 'archive', commit, 'compose.yaml', 'compose'], { maxBuffer: 256 * 1024 * 1024 });
    execFileSync('tar', ['-x', '-C', dir], { input: files });
    const image = `ghcr.io/kelta-io/kn:${commit}`;
    const services = ['kn-migrate', 'kn-bootstrap', 'kn'].map((service) => `  ${service}:\n    image: ${image}\n`).join('');
    writeFileSync(join(dir, 'image.yaml'), `services:\n${services}`);
    this.checkouts.set(commit, dir);
    return dir;
  }

  compose(commit: string, args: readonly string[], input?: string): Ran {
    const dir = this.checkout(commit);
    const files = ['-f', 'compose.yaml', '-f', 'image.yaml', ...(this.overlay === null ? [] : ['-f', this.overlay])];
    const run = spawnSync('docker', ['compose', '-p', this.project, ...files, ...args], {
      cwd: dir,
      env: this.env,
      encoding: 'utf8',
      input,
      timeout: 9 * 60_000,
      maxBuffer: 64 * 1024 * 1024,
    });
    return { status: run.status, output: `${run.stdout}\n${run.stderr}` };
  }

  private must(ran: Ran): Ran {
    if (ran.status !== 0) throw new Error(`exit ${String(ran.status)}: ${ran.output.slice(-2_000)}`);
    return ran;
  }

  /** An empty platform of `commit`: infrastructure, migrate, bootstrap, serve. */
  start(commit: string): void {
    this.must(this.compose(commit, ['up', '-d', '--no-build', '--wait', '--wait-timeout', '300', 'kn']));
  }

  /** `kn <args>` of `commit` in a container of its own, with the migrate job's environment. */
  kn(commit: string, args: readonly string[], volume?: string): Ran {
    const mount = volume === undefined ? [] : ['--volume', `${volume}:/operate`];
    return this.compose(commit, ['run', '--rm', '--no-deps', ...mount, 'kn-migrate', ...args]);
  }

  migrate(commit: string): void {
    this.must(this.kn(commit, ['migrate']));
  }

  /** Replaces the pod by one of `commit`, without waiting for it. */
  serve(commit: string): void {
    this.must(this.compose(commit, ['up', '-d', '--no-build', '--no-deps', '--force-recreate', 'kn']));
  }

  /** The same pod again, as after a crash or a moved node. */
  restart(commit: string): void {
    this.must(this.compose(commit, ['restart', 'kn']));
  }

  stop(commit: string): void {
    this.must(this.compose(commit, ['stop', 'kn']));
  }

  postgres(commit: string, command: readonly string[], input?: string): string {
    return this.must(this.compose(commit, ['exec', '-T', 'postgres', ...command], input)).output;
  }

  remove(): void {
    for (const commit of this.checkouts.keys()) {
      this.compose(commit, ['down', '-v', '--remove-orphans', '--timeout', '5']);
      break;
    }
    rmSync(this.work, { recursive: true, force: true });
  }

  async fetch(url: string, init: RequestInit = {}): Promise<Response | null> {
    try {
      return await fetch(url, { redirect: 'manual', signal: AbortSignal.timeout(15_000), ...init });
    } catch {
      return null;
    }
  }

  async readiness(): Promise<number> {
    return (await this.fetch(`${this.origin}/actuator/health/readiness`))?.status ?? 0;
  }

  /** One API request as the signed-in admin. */
  async api(method: string, path: string, body?: unknown, token: string = this.token): Promise<Answer> {
    const response = await this.fetch(`${this.origin}/${TENANT}/api/${path}`, {
      method,
      headers: { Accept: JSON_API, Authorization: `Bearer ${token}`, ...(body === undefined ? {} : { 'Content-Type': JSON_API }) },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    if (response === null) return { status: 0, body: {} };
    const text = await response.text();
    return { status: response.status, body: text === '' ? {} : (JSON.parse(text) as Record<string, unknown>) };
  }

  /** Creates a resource and answers it; anything but 201 is an error. */
  async create(type: string, attributes: Record<string, unknown>, relationships: Record<string, unknown> = {}): Promise<Resource> {
    const answer = await this.api('POST', type, { data: { type, attributes, relationships } });
    if (answer.status !== 201) throw new Error(`POST ${type}: ${answer.status} ${JSON.stringify(answer.body).slice(0, 500)}`);
    return answer.body.data as Resource;
  }

  get accessToken(): string {
    return this.token;
  }

  /** Signs the admin in with a code flow and PKCE, changing the first password when asked to. */
  async signIn(): Promise<void> {
    const issuer = `${this.origin}/auth/${TENANT}`;
    const jar = new Map<string, string>();
    const visit = async (url: string, form?: Record<string, string>): Promise<{ status: number; text: string; location: string | null }> => {
      const response = await this.fetch(new URL(url, this.origin).toString(), {
        method: form === undefined ? 'GET' : 'POST',
        headers: {
          Accept: 'text/html',
          Cookie: [...jar].map(([name, value]) => `${name}=${value}`).join('; '),
          ...(form === undefined ? {} : { Origin: this.origin, 'Content-Type': 'application/x-www-form-urlencoded' }),
        },
        ...(form === undefined ? {} : { body: new URLSearchParams(form).toString() }),
      });
      if (response === null) throw new Error('the sign-in did not answer');
      for (const cookie of response.headers.getSetCookie()) {
        const [pair = ''] = cookie.split(';');
        const at = pair.indexOf('=');
        jar.set(pair.slice(0, at), pair.slice(at + 1));
      }
      return { status: response.status, text: await response.text(), location: response.headers.get('location') };
    };
    const submit = (page: string, values: Record<string, string>) => {
      const action = /<form method="post" action="([^"]*)"/.exec(page)?.[1];
      if (action === undefined) throw new Error('the page has no form');
      const hidden = [...page.matchAll(/<input type="hidden" name="([^"]*)" value="([^"]*)"/g)].map((m) => [m[1] ?? '', unescape(m[2] ?? '')]);
      return visit(unescape(action), { ...(Object.fromEntries(hidden) as Record<string, string>), ...values });
    };
    const verifier = randomBytes(32).toString('base64url');
    const nonce = randomBytes(16).toString('base64url');
    const query = new URLSearchParams({
      response_type: 'code', client_id: 'kelta-cli', redirect_uri: REDIRECT, scope: 'openid profile email', state: nonce, nonce,
      code_challenge: createHash('sha256').update(verifier).digest('base64url'), code_challenge_method: 'S256',
    });
    const start = await visit(`${issuer}/oauth2/authorize?${query.toString()}`);
    if (start.location === null) throw new Error(`authorize answered ${start.status}`);
    let page = await submit((await visit(start.location)).text, { username: ADMIN.username, password: this.password });
    if (page.text.includes('name="currentPassword"')) {
      const next = `kn-${randomBytes(18).toString('base64url')}`;
      page = await submit(page.text, { currentPassword: this.password, newPassword: next, confirmPassword: next });
      this.password = next;
    }
    const code = page.location === null ? null : new URL(page.location).searchParams.get('code');
    if (code === null) throw new Error(`the sign-in answered ${page.status} without a code`);
    const tokens = await this.fetch(`${issuer}/oauth2/token`, {
      method: 'POST',
      headers: { Accept: 'application/json', 'Content-Type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({ grant_type: 'authorization_code', code, redirect_uri: REDIRECT, client_id: 'kelta-cli', code_verifier: verifier }).toString(),
    });
    if (tokens?.status !== 200) throw new Error(`the token request answered ${tokens?.status ?? 0}`);
    this.token = ((await tokens.json()) as { access_token: string }).access_token;
  }

  /** The stack's one collection, with the text fields `fields`. */
  async collection(name: string, fields: readonly Record<string, unknown>[]): Promise<void> {
    const made = await this.create('collections', { name, displayName: name, idPrefix: 'zqx' });
    for (const field of fields) {
      await this.create('fields', { displayName: field.name, fieldType: 'STRING', ...field }, { collectionId: { data: { type: 'collections', id: made.id } } });
    }
  }
}
