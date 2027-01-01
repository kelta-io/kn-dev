/**
 * The first hour of a new developer (spec: kn-dev/specs/ops/dev-quickstart.md, §6): clone, one
 * command, sign in with what it printed. It runs the real command on a real stack of its own.
 *
 * It starts and deletes containers, so it runs only when KN_QUICKSTART=1 (README.md).
 */
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { expect, test, type Page } from '@playwright/test';

const ROOT = resolve(fileURLToPath(new URL('.', import.meta.url)), '../../..');
/** What is cloned: this checkout, or a repository address. */
const SOURCE = process.env.KN_QUICKSTART_SOURCE ?? `file://${ROOT}`;
const PROJECT = `kn-quickstart-${process.pid}`;

interface Printed {
  address: string;
  username: string;
  password: string;
}

let work = '';
let clone = '';
let env: NodeJS.ProcessEnv = {};
let printed: Printed = { address: '', username: '', password: '' };

const freePort = (): Promise<string> =>
  new Promise((done, failed) => {
    const server = createServer();
    server.once('error', failed);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      server.close(() => done(String(typeof address === 'object' && address !== null ? address.port : 0)));
    });
  });

function dev(...args: string[]): { status: number | null; output: string; stdout: string } {
  const run = spawnSync('./dev', args, { cwd: clone, env, encoding: 'utf8', timeout: 9 * 60_000 });
  return { status: run.status, stdout: run.stdout, output: `${run.stdout}\n${run.stderr}` };
}

/** What a person reads: the value beside each word. */
function read(stdout: string): Printed {
  const value = (word: string): string => new RegExp(`^\\s*${word}\\s+(\\S+)`, 'm').exec(stdout)?.[1] ?? '';
  return { address: value('Address'), username: value('Username'), password: value('Password') };
}

const opened = (): string[] =>
  existsSync(join(work, 'opened')) ? readFileSync(join(work, 'opened'), 'utf8').trim().split('\n') : [];

async function signIn(page: Page, { address, username, password }: Printed): Promise<void> {
  await page.goto(address);
  await page.getByLabel('Email or username').fill(username);
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign In' }).click();
  await expect(page).toHaveURL(new RegExp(`^${address}app/home`));
  await expect(page.getByRole('heading', { name: 'Home', level: 1 })).toBeVisible();
}

test.describe.serial('quick start', () => {
  test.skip(process.env.KN_QUICKSTART !== '1', 'starts a whole stack: set KN_QUICKSTART=1 (README.md)');

  test.beforeAll(async () => {
    work = mkdtempSync(join(tmpdir(), 'kn-quickstart-'));
    clone = join(work, 'kn-dev');
    execFileSync('git', ['clone', '--quiet', '--filter=blob:none', SOURCE, clone], { stdio: 'inherit' });
    // Tests of a command that is not in the clone yet (README.md).
    if (process.env.KN_DEV_COMMAND !== undefined) {
      copyFileSync(process.env.KN_DEV_COMMAND, join(clone, 'dev'));
      chmodSync(join(clone, 'dev'), 0o755);
    }
    // The opener is the one thing replaced: it writes the address down.
    const bin = join(work, 'bin');
    mkdirSync(bin);
    for (const name of ['open', 'xdg-open', 'wslview']) {
      writeFileSync(join(bin, name), `#!/bin/sh\necho "$1" >> '${join(work, 'opened')}'\n`, { mode: 0o755 });
    }
    env = {
      ...process.env,
      PATH: `${bin}:${process.env.PATH ?? ''}`,
      COMPOSE_PROJECT_NAME: PROJECT,
      KN_DEV_HTTP_PORT: await freePort(),
      KN_DEV_POSTGRES_PORT: await freePort(),
      KN_DEV_NATS_PORT: await freePort(),
    };
  });

  test.afterAll(() => {
    if (clone !== '') dev('reset', '--yes');
    if (work !== '') rmSync(work, { recursive: true, force: true });
  });

  test('one command on a fresh clone prints a sign-in that works', async ({ page }) => {
    const run = dev();
    expect(run.status, run.output).toBe(0);
    printed = read(run.stdout);
    expect(printed.address).toMatch(/^http:\/\/localhost:\d+\/dev\/$/);
    expect(printed.username).toContain('@');
    expect(opened()).toEqual([printed.address]);
    // At once, with no wait and no form between the password and Home.
    await signIn(page, printed);
  });

  test('a second run is quick and keeps the account', async ({ page }) => {
    const before = Date.now();
    const run = dev('--no-open');
    expect(run.status, run.output).toBe(0);
    expect(Date.now() - before).toBeLessThan(60_000);
    expect(read(run.stdout)).toEqual(printed);
    expect(opened()).toHaveLength(1);
    await signIn(page, printed);
  });

  test('stop and start keep the data', async ({ page }) => {
    expect(dev('stop').status).toBe(0);
    const run = dev('--no-open');
    expect(run.status, run.output).toBe(0);
    await signIn(page, printed);
  });

  test('another port on the same data still signs in', async ({ page }) => {
    expect(dev('stop').status).toBe(0);
    env = { ...env, KN_DEV_HTTP_PORT: await freePort() };
    const run = dev('--no-open');
    expect(run.status, run.output).toBe(0);
    const moved = read(run.stdout);
    expect(moved.address).toContain(`:${env.KN_DEV_HTTP_PORT}/`);
    await signIn(page, moved);
  });

  test('reset leaves no container and no volume', () => {
    const run = dev('reset', '--yes');
    expect(run.status, run.output).toBe(0);
    const label = `label=com.docker.compose.project=${PROJECT}`;
    expect(execFileSync('docker', ['ps', '-aq', '--filter', label], { encoding: 'utf8' })).toBe('');
    expect(execFileSync('docker', ['volume', 'ls', '-q', '--filter', label], { encoding: 'utf8' })).toBe('');
  });
});
