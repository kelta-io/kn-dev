/**
 * A credential written to a file (kn-dev spec p5/21 C23): a new file, created exclusively with mode
 * `0600`; an existing path is `FILE_EXISTS` and is left as it was.
 */
import { closeSync, fchmodSync, openSync, writeSync } from 'node:fs';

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
