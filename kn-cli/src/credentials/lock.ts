/**
 * The per-profile refresh lock (spec p5/19 C16). Security path.
 *
 * `<config dir>/locks/<profile id>.lock`, created exclusively, holding its owner's hostname, pid
 * and process start time. A lock older than 30 s, or one from this host whose pid is gone, is
 * stale; another host's lock is live until it is stale. A stale lock is taken over by writing a
 * new lock file and renaming it over the stale one, then reading it back: the waiter proceeds only
 * when it reads its own pid and start time. A waiter gives up after 30 s with `PROFILE_BUSY`.
 */
import { randomBytes } from 'node:crypto';
import {
  closeSync,
  constants,
  fchmodSync,
  openSync,
  readFileSync,
  renameSync,
  statSync,
  unlinkSync,
  writeSync,
} from 'node:fs';
import path from 'node:path';

import { configDir, LOCKS_DIR } from '../config/paths.ts';
import { CliError } from '../errors.ts';
import type { Runtime } from '../runtime.ts';
import { ensurePrivateDir } from './safeFs.ts';

export const LOCK_STALE_MS = 30_000;
export const LOCK_WAIT_MS = 30_000;
const POLL_MS = 50;

interface Owner {
  host: string;
  pid: number;
  startedAt: number;
}

export interface LockOptions {
  staleMs?: number;
  waitMs?: number;
}

function ownerOf(rt: Pick<Runtime, 'process'>): Owner {
  return { host: rt.process.hostname(), pid: rt.process.pid, startedAt: rt.process.startedAt };
}

function readOwner(file: string): Owner | null {
  try {
    const raw = JSON.parse(readFileSync(file, 'utf-8')) as Partial<Owner>;
    if (typeof raw.host === 'string' && typeof raw.pid === 'number' && typeof raw.startedAt === 'number') {
      return { host: raw.host, pid: raw.pid, startedAt: raw.startedAt };
    }
  } catch {
    // missing, half-written or not JSON
  }
  return null;
}

function same(a: Owner | null, b: Owner): boolean {
  return a !== null && a.host === b.host && a.pid === b.pid && a.startedAt === b.startedAt;
}

function writeNew(file: string, owner: Owner): void {
  const fd = openSync(file, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600);
  try {
    fchmodSync(fd, 0o600);
    writeSync(fd, JSON.stringify(owner));
  } finally {
    closeSync(fd);
  }
}

/** The lock's age in ms, or null when it is gone. */
function ageOf(file: string, now: number): number | null {
  try {
    return now - statSync(file).mtimeMs;
  } catch {
    return null;
  }
}

export interface HeldLock {
  release(): void;
}

/** Takes the profile's lock, waiting up to 30 s. */
export async function acquireLock(
  rt: Pick<Runtime, 'env' | 'process' | 'now' | 'sleep'>,
  profileId: string,
  options: LockOptions = {},
): Promise<HeldLock> {
  const staleMs = options.staleMs ?? LOCK_STALE_MS;
  const waitMs = options.waitMs ?? LOCK_WAIT_MS;
  const dir = path.join(configDir(rt), LOCKS_DIR);
  ensurePrivateDir(configDir(rt), rt.process.uid());
  ensurePrivateDir(dir, rt.process.uid());
  const file = path.join(dir, `${profileId}.lock`);
  const me = ownerOf(rt);
  const deadline = rt.now() + waitMs;
  const held: HeldLock = {
    release() {
      if (same(readOwner(file), me)) {
        try {
          unlinkSync(file);
        } catch {
          // taken over as stale meanwhile
        }
      }
    },
  };

  for (;;) {
    try {
      writeNew(file, me);
      return held;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EEXIST') throw error;
    }
    const age = ageOf(file, rt.now());
    if (age !== null) {
      const holder = readOwner(file);
      const dead = holder !== null && holder.host === me.host && !rt.process.pidAlive(holder.pid);
      if (age > staleMs || dead) {
        const fresh = path.join(dir, `.${profileId}.${randomBytes(8).toString('hex')}.lock`);
        writeNew(fresh, me);
        renameSync(fresh, file);
        // Another waiter may have renamed its own over ours: only the last rename holds it.
        await rt.sleep(POLL_MS);
        if (same(readOwner(file), me)) return held;
      }
    }
    if (rt.now() >= deadline) {
      throw new CliError('PROFILE_BUSY', 'another kelta command is refreshing this profile; retry when it ends');
    }
    await rt.sleep(POLL_MS);
  }
}
