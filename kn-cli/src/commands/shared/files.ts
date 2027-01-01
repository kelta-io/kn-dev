/**
 * New files: a credential's (kn-dev spec p5/21 C23), created exclusively with mode `0600`, and a
 * download's (kn-dev spec p11/07 R21), which appears under its name only when it is whole. An
 * existing path is `FILE_EXISTS` and is left as it was.
 */
import { randomBytes } from 'node:crypto';
import {
  accessSync,
  closeSync,
  constants,
  fchmodSync,
  lstatSync,
  openSync,
  renameSync,
  unlinkSync,
  writeSync,
} from 'node:fs';
import path from 'node:path';

import { CliError } from '../../errors.ts';

export function writeNewPrivateFile(path: string, content: string): void {
  let fd: number;
  try {
    fd = openSync(path, 'wx', 0o600);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === 'EEXIST') throw new CliError('FILE_EXISTS', `${path} exists; pass a new path`);
    throw new CliError('INVALID_ARGUMENTS', `${path} cannot be created (${code ?? 'error'})`);
  }
  try {
    fchmodSync(fd, 0o600);
    writeSync(fd, content);
  } finally {
    closeSync(fd);
  }
}

function exists(file: string): boolean {
  return lstatSync(file, { throwIfNoEntry: false }) !== undefined;
}

/** `file` can be created: nothing is there, and its directory takes a new file. */
export function checkNewFile(file: string): void {
  let code = 'error';
  try {
    if (exists(file)) throw new CliError('FILE_EXISTS', `${file} exists; pass a new path`);
    accessSync(path.dirname(file), constants.W_OK | constants.X_OK);
    return;
  } catch (error) {
    if (error instanceof CliError) throw error;
    code = (error as NodeJS.ErrnoException).code ?? code;
  }
  throw new CliError('INVALID_ARGUMENTS', `${file} cannot be created (${code})`);
}

/** A failure of the disk, named with the file. */
function onDisk<T>(file: string, work: () => T): T {
  try {
    return work();
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code ?? 'error';
    throw new CliError('FILE_NOT_WRITTEN', `${file} could not be written (${code})`);
  }
}

/**
 * Writes what `fill` hands over to a hidden file beside `file`, mode `0600`, and renames it when
 * `fill` is done. When anything fails, neither file is left.
 */
export async function writeWholeFile(
  file: string,
  fill: (write: (chunk: Uint8Array) => void) => Promise<void>,
): Promise<void> {
  checkNewFile(file);
  const temporary = path.join(path.dirname(file), `.kelta-${randomBytes(8).toString('hex')}.tmp`);
  const fd = onDisk(file, () => openSync(temporary, 'wx', 0o600));
  let open = true;
  try {
    await fill((chunk) =>
      onDisk(file, () => {
        for (let at = 0; at < chunk.byteLength; ) at += writeSync(fd, chunk, at);
      }),
    );
    open = false;
    onDisk(file, () => closeSync(fd));
    // Someone may have made the file while this one arrived.
    checkNewFile(file);
    onDisk(file, () => renameSync(temporary, file));
  } catch (error) {
    if (open) closeSync(fd);
    try {
      unlinkSync(temporary);
    } catch {
      // already gone
    }
    throw error;
  }
}
