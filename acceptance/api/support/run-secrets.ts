/** Register dynamic test credentials in the runner's private, excluded scan inventory. */
import { closeSync, constants, fstatSync, openSync, writeSync } from 'node:fs';

export function registerRunSecret(secret: string): void {
  const fixtures = process.env.KN_GATE_SECRETS;
  if (!fixtures) return; // Standalone local runs have no retained gate output.
  if (!secret || /[\r\n\0]/.test(secret)) throw new Error('invalid run secret registration');
  const fd = openSync(`${fixtures}.minted`,
    constants.O_WRONLY | constants.O_APPEND | constants.O_CREAT | constants.O_NOFOLLOW, 0o600);
  try {
    const info = fstatSync(fd);
    if (!info.isFile() || info.uid !== process.getuid?.() || (info.mode & 0o777) !== 0o600 || info.nlink !== 1) {
      throw new Error('run secret inventory must be a private owned regular file');
    }
    const bytes = Buffer.from(`${secret}\n`);
    if (writeSync(fd, bytes) !== bytes.length) throw new Error('run secret registration was incomplete');
  } finally { closeSync(fd); }
}
