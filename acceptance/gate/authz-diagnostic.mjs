// Closed diagnostic facts only: no log lines, routes, identities, filenames or exception text.
import { constants, openSync, closeSync, fstatSync, readSync, readdirSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const REASONS = [
  'tenant policy transport disconnected', 'tenant policy state lock unavailable',
  'tenant policy entry missing', 'tenant policy snapshot missing',
  'tenant policy snapshot unusable', 'tenant policy principal inactive',
  'tenant policy current principal profile missing', 'tenant policy request binding refused',
  'platform route policy snapshot unavailable', 'invalid tenant lifecycle binding',
  'authorization revision has no tenant', 'authorization input has no tenant',
  'authorization revision tenant mismatch', 'obsolete or below-watermark tenant policy reply',
];
const CORE_REASONS = [
  'active system metadata is not served by this registry', 'unknown system-grant profile',
  'unknown object-grant profile', 'missing user collection definition',
  'invalid durable authorization revision', 'authorization input missing tenant binding',
  'authorization revision missing tenant binding', 'authorization follower unavailable',
  'authorization transport disconnected', 'authorization publication invalidated during resynchronization',
];
export function classifyAuthorizationLogs(text) {
  const reasons = REASONS.filter(reason => text.includes(reason));
  const coreReasons = CORE_REASONS.filter(reason => text.includes(reason));
  const corePolicyStatuses = [...text.matchAll(/\/internal\/tenants\/[0-9a-f-]{36}\/edge-route-policies(?:\?minGeneration=\d+)? answered ([45]\d{2})/g)].slice(-20).map(match => Number(match[1]));
  const states = [];
  const pattern = /tenant policy snapshot unusable: ready=(true|false), usable=(true|false), installed=(\d+), minimum=(\d+), tenant_epoch=(\d+), follower_epoch=(\d+)/g;
  for (const match of text.matchAll(pattern)) {
    const numbers = match.slice(3).map(Number);
    if (!numbers.every(Number.isSafeInteger)) continue;
    states.push({ ready: match[1] === 'true', usable: match[2] === 'true', installed: numbers[0], minimum: numbers[1], tenantEpoch: numbers[2], followerEpoch: numbers[3] });
    if (states.length > 20) states.shift();
  }
  return { kind: 'authorization-failure-diagnostic', reasons, states, coreReasons, corePolicyStatuses,
    reloadFailures: [...text.matchAll(/broadcast handler failed; it reloads next/g)].length,
    deniedEvents: [...text.matchAll(/authz\.denied/g)].length,
    errorEvents: [...text.matchAll(/authz\.error/g)].length };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let text = '';
  let available = false;
  try {
    const names = readdirSync('/out/logs').filter(name => name.endsWith('.log')).sort();
    if (names.length > 32) throw new Error('bound');
    for (const name of names) {
      let fd;
      try {
        fd = openSync('/out/logs/' + name, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
        const info = fstatSync(fd);
        if (!info.isFile()) throw new Error('unsafe');
        const bytes = Buffer.alloc(64 * 1024);
        const length = readSync(fd, bytes, 0, bytes.length, Math.max(0, info.size - bytes.length));
        text += '\n' + bytes.subarray(0, length).toString('utf8');
      } finally { if (fd !== undefined) closeSync(fd); }
    }
    available = true;
  } catch { text = ''; }
  process.stdout.write(JSON.stringify({ ...classifyAuthorizationLogs(text), available }) + '\n');
}
