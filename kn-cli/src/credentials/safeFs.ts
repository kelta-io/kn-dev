/**
 * Private files, checked like an SSH key (spec p5/19 C14). Security path.
 *
 * - A directory is created `0700` and a file `0600` whatever the umask (an explicit chmod after
 *   create).
 * - A write goes to a new file in the same directory (exclusive create, no symlink followed),
 *   is flushed, then renamed over the old one.
 * - A read refuses (`CREDENTIAL_STORE_UNSAFE`) a path that is a symbolic link, is not owned by the
 *   user, or grants any permission to group or others. Nothing is repaired.
 */
import { randomBytes } from 'node:crypto';
import {
  chmodSync,
  closeSync,
  constants,
  fchmodSync,
  fstatSync,
  fsyncSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  renameSync,
  type Stats,
  unlinkSync,
  writeSync,
} from 'node:fs';
import path from 'node:path';

import { CliError } from '../errors.ts';

function isMissing(error: unknown): boolean {
  return (error as NodeJS.ErrnoException | null)?.code === 'ENOENT';
}

function unsafe(file: string, why: string): CliError {
  return new CliError(
    'CREDENTIAL_STORE_UNSAFE',
    `${file} ${why}; fix it (chmod go-rwx, owned by you, not a link) and retry`,
  );
}

function checkStats(file: string, stats: Stats, uid: number): void {
  if (stats.isSymbolicLink()) throw unsafe(file, 'is a symbolic link');
  if (uid >= 0 && stats.uid !== uid) throw unsafe(file, 'is not owned by you');
  if ((stats.mode & 0o077) !== 0)
    throw unsafe(file, `grants permissions to group or others (mode ${(stats.mode & 0o777).toString(8)})`);
}

/** Checks an existing path (lstat: a link is refused, not followed). `false` when it does not exist. */
export function checkPrivate(file: string, uid: number): boolean {
  let stats: Stats;
  try {
    stats = lstatSync(file);
  } catch (error) {
    if (isMissing(error)) return false;
    throw error;
  }
  checkStats(file, stats, uid);
  return true;
}

/** Creates `dir` `0700` (its parents as the umask says), or checks the existing one. */
export function ensurePrivateDir(dir: string, uid: number): void {
  if (checkPrivate(dir, uid)) return;
  mkdirSync(path.dirname(dir), { recursive: true });
  try {
    mkdirSync(dir, { mode: 0o700 });
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'EEXIST') throw error;
  }
  chmodSync(dir, 0o700);
  checkPrivate(dir, uid);
}

/**
 * Reads `dir/name` after checking each directory in `dirs` (outermost first) and the file.
 * `null` when a directory or the file does not exist.
 */
export function readPrivateFile(dirs: readonly string[], name: string, uid: number): string | null {
  for (const dir of dirs) if (!checkPrivate(dir, uid)) return null;
  const file = path.join(dirs[dirs.length - 1] ?? '.', name);
  if (!checkPrivate(file, uid)) return null;
  let fd: number;
  try {
    fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW);
  } catch (error) {
    if (isMissing(error)) return null;
    if ((error as NodeJS.ErrnoException).code === 'ELOOP') throw unsafe(file, 'is a symbolic link');
    throw error;
  }
  try {
    checkStats(file, fstatSync(fd), uid);
    return readFileSync(fd, 'utf-8');
  } finally {
    closeSync(fd);
  }
}

/** Writes `dir/name` `0600` by a new exclusive file and a rename; `dir` must exist and be private. */
export function writePrivateFile(dir: string, name: string, content: string, uid: number): void {
  if (!checkPrivate(dir, uid)) throw new Error(`${dir} does not exist`);
  const temporary = path.join(dir, `.${name}.${randomBytes(8).toString('hex')}.tmp`);
  const fd = openSync(
    temporary,
    constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW,
    0o600,
  );
  try {
    try {
      fchmodSync(fd, 0o600);
      const bytes = Buffer.from(content, 'utf-8');
      let written = 0;
      while (written < bytes.length) written += writeSync(fd, bytes, written);
      fsyncSync(fd);
    } finally {
      closeSync(fd);
    }
    renameSync(temporary, path.join(dir, name));
  } catch (error) {
    try {
      unlinkSync(temporary);
    } catch {
      // already renamed or never created
    }
    throw error;
  }
}

/** Deletes `file` (a link itself, never its target). `false` when it did not exist. */
export function removeFile(file: string): boolean {
  try {
    unlinkSync(file);
    return true;
  } catch (error) {
    if (isMissing(error)) return false;
    throw error;
  }
}
