// This is safe to export even when incomplete credential capture prohibits raw logs.
import { constants, openSync, closeSync, fstatSync, readSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export function classifyFixtureFailure(text) {
  let stage = 'inputs';
  const stages = [
    ['first access: the platform admin', 'platform-first-access'],
    ['the stack origin ', 'stack-origin'],
    ['first access: tenants ', 'tenant-first-access'],
    ['platform settings: ', 'platform-settings'],
    ['expired token: ', 'expired-token'],
    ['the body-refresh client ', 'refresh-client'],
    ['tenant gate-a: ', 'tenant-users'],
    ['the forced-change accounts', 'forced-change'],
    ['writing ', 'fixture-file'],
    ['done', 'complete'],
  ];
  for (const line of text.split('\n')) {
    for (const [prefix, value] of stages) {
      if (line.startsWith('fixtures: ' + prefix)) stage = value;
    }
  }
  const category = text.includes('credential inventory incomplete') ? 'credential-inventory'
    : /(?:command not found|No such file or directory|Cannot find module|ERR_MODULE_NOT_FOUND)/.test(text) ? 'missing-tool-or-file'
    : text.includes('could not sign in') ? 'sign-in'
    : /(?:first access|first-access)/.test(text) ? 'first-access'
    : text.includes('not on a tmpfs') ? 'private-storage'
    : 'unclassified';
  // Only fixed three-digit HTTP values can leave the runner; never return raw lines.
  const status = text.match(/(?:answered|HTTP|status)\s+(4\d\d|5\d\d)\b/);
  return { kind: 'fixture-failure', stage, category, httpStatus: status ? Number(status[1]) : null };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let result = { kind: 'fixture-failure', stage: 'unavailable', category: 'unavailable', httpStatus: null };
  let fd;
  try {
    fd = openSync('/out/fixtures.log', constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
    const info = fstatSync(fd);
    if (!info.isFile()) throw new Error('unsafe');
    const bytes = Buffer.alloc(64 * 1024);
    const length = readSync(fd, bytes, 0, bytes.length, Math.max(0, info.size - bytes.length));
    result = classifyFixtureFailure(bytes.subarray(0, length).toString('utf8'));
  } catch { /* Closed static diagnosis; raw logs remain private. */ }
  finally { if (fd !== undefined) closeSync(fd); }
  process.stdout.write(JSON.stringify(result) + '\n');
}
