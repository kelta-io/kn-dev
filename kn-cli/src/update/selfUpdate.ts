/**
 * The binary that replaces itself (spec p5/19 R15, C26). Security path.
 *
 * Downloads the target's file from the platform's origin (no `Authorization`, no redirect),
 * checks its size and SHA-256 against the manifest, writes it to `<binary>.new` (created
 * exclusively, no symlink followed, `0755`), flushes it, and renames it over the binary. A
 * symlinked binary is resolved first and its target replaced. A mismatch leaves the binary as it
 * was.
 */
import { createHash } from 'node:crypto';
import {
  accessSync,
  closeSync,
  constants,
  fchmodSync,
  fsyncSync,
  openSync,
  realpathSync,
  renameSync,
  unlinkSync,
  writeSync,
} from 'node:fs';
import path from 'node:path';

import { CliError } from '../errors.ts';
import { exchange, LostAnswer } from '../http/fetch.ts';
import type { Runtime } from '../runtime.ts';
import { checkReleasePath, type Manifest } from './manifest.ts';

export const DOWNLOAD_TIMEOUT_MS = 300_000;

/** The file to replace: the running binary with every symlink resolved. */
export function binaryPath(execPath: string): string {
  return realpathSync(execPath);
}

export function checkWritable(file: string): void {
  try {
    accessSync(path.dirname(file), constants.W_OK);
  } catch {
    throw new CliError(
      'UPDATE_NOT_WRITABLE',
      `${path.dirname(file)} is not writable; install the served build there yourself`,
    );
  }
}

/** Writes `bytes` to `<file>.new` exclusively and renames it over `file`. */
export function replaceFile(file: string, bytes: Uint8Array): void {
  const fresh = `${file}.new`;
  try {
    unlinkSync(fresh); // a leftover (or a link someone placed): removed, never followed
  } catch {
    // none
  }
  const fd = openSync(fresh, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o755);
  try {
    try {
      fchmodSync(fd, 0o755);
      let written = 0;
      while (written < bytes.length) written += writeSync(fd, bytes, written);
      fsyncSync(fd);
    } finally {
      closeSync(fd);
    }
    renameSync(fresh, file);
  } catch (error) {
    try {
      unlinkSync(fresh);
    } catch {
      // renamed already
    }
    throw error;
  }
}

/** Downloads the target's file and checks it; nothing is written on a mismatch. */
export async function download(
  rt: Pick<Runtime, 'fetch'>,
  origin: string,
  manifest: Manifest,
  target: string,
): Promise<Uint8Array> {
  const entry = manifest.targets[target];
  if (entry === undefined) {
    throw new CliError('TARGET_NOT_PUBLISHED', `${origin} serves kelta ${manifest.version} without a ${target} binary`);
  }
  const url = `${origin}${checkReleasePath(entry.path)}`;
  let answer: Awaited<ReturnType<typeof exchange>>;
  try {
    answer = await exchange(rt, url, {
      method: 'GET',
      headers: { Accept: 'application/octet-stream' },
      timeoutMs: DOWNLOAD_TIMEOUT_MS,
    });
  } catch (error) {
    if (error instanceof LostAnswer) throw new CliError('NETWORK_ERROR', `${url}: ${error.message}`);
    throw error;
  }
  if (answer.status !== 200) throw new CliError('INVALID_RESPONSE', `${url} answered ${answer.status}`);
  const digest = createHash('sha256').update(answer.body).digest('hex');
  if (answer.body.byteLength !== entry.size || digest !== entry.sha256) {
    throw new CliError(
      'DIGEST_MISMATCH',
      `${url} does not match the manifest's size and SHA-256; the binary is unchanged`,
    );
  }
  return answer.body;
}
