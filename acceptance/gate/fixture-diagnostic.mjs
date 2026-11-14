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
    ['platform authorization readiness', 'platform-authorization'],
    ['setting value identity.direct-login.enabled', 'setting-direct-login'],
    ['setting value notify.smtp.host', 'setting-smtp-host'],
    ['setting value notify.smtp.port', 'setting-smtp-port'],
    ['setting value notify.smtp.tls', 'setting-smtp-tls'],
    ['setting value notify.from.address', 'setting-smtp-from'],
    ['setting value edge.cors.allowed-origin-patterns', 'setting-edge-cors'],
    ['setting value identity.clients', 'setting-identity-clients'],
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
  let category = /Authorization unavailable|authorization snapshot unavailable/i.test(text) ? 'authorization-unavailable'
    : /Insufficient permissions/i.test(text) ? 'insufficient-permissions'
    : /Access denied/.test(text) ? 'access-denied'
    : /(?:error while interpolating|required variable|variable .* is not set)/i.test(text) ? 'compose-environment'
    : /(?:Cannot connect to the Docker daemon|permission denied.*docker.sock)/i.test(text) ? 'docker-transport'
    : /(?:Could not resolve host|Failed to connect)/i.test(text) ? 'network'
    : /no .* container: start the test stack/.test(text) ? 'bootstrap-container'
    : /kn bootstrap .* failed/.test(text) ? 'bootstrap-run'
    : /(?:no claim link|holds no claim link)/.test(text) ? 'claim-link'
    : /(?:claim page)/.test(text) ? 'claim-page'
    : /(?:the claim answered)/.test(text) ? 'claim-redemption'
    : text.includes('credential inventory incomplete') ? 'credential-inventory'
    : /(?:command not found|No such file or directory|Cannot find module|ERR_MODULE_NOT_FOUND)/.test(text) ? 'missing-tool-or-file'
    : text.includes('could not sign in') ? 'sign-in'
    : /(?:first access|first-access)/.test(text) ? 'first-access'
    : text.includes('not on a tmpfs') ? 'private-storage'
    : 'unclassified';
  // Only fixed three-digit HTTP values can leave the runner; never return raw lines.
  const status = text.match(/(?:answered|HTTP|status|got)\s+(4\d\d|5\d\d)\b/);
  let httpStatus = status ? Number(status[1]) : null;
  for (const line of text.split('\n')) {
    if (!line.startsWith('fixtures-cause: ')) continue;
    try {
      const cause = JSON.parse(line.slice('fixtures-cause: '.length));
      const categories = ['compose-environment', 'docker-transport', 'network', 'bootstrap-container', 'bootstrap-run', 'claim-link', 'claim-page', 'claim-redemption', 'missing-tool-or-file', 'sign-in', 'first-access', 'private-storage'];
      if (cause.kind === 'fixture-failure' && categories.includes(cause.category)) category = cause.category;
      if (Number.isInteger(cause.httpStatus) && cause.httpStatus >= 400 && cause.httpStatus <= 599) httpStatus = cause.httpStatus;
    } catch { /* Untrusted text never becomes diagnostics. */ }
  }
  // A refused claim's password rules, as closed codes: kn-identity's fixed policy messages
  // (crates/kn-identity/src/password/policy.rs, pages.rs PASSWORDS_DIFFER), never the page's text.
  const rules = [
    [/Password must be at least \d{1,4} characters/, 'min-length'],
    [/Password must be at most \d{1,4} characters/, 'max-length'],
    [/Password is too common/, 'dictionary'],
    [/Password must not contain your name or email/, 'personal-data'],
    [/New passwords do not match\./, 'confirm-differs'],
  ];
  const policy = category === 'claim-redemption'
    ? rules.filter(([pattern]) => pattern.test(text)).map(([, code]) => code)
    : [];
  // register-secret.mjs's fixed word for how a supervised command ended, when it did not end well.
  const supervised = text.match(/(?:^|: )supervised: (exit \d{1,3}|signal SIG[A-Z0-9]{1,12}|spawn|capture)$/m)?.[1];
  return { kind: 'fixture-failure', stage, category, httpStatus, ...(policy.length ? { policy } : {}), ...(supervised ? { supervised } : {}) };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let result = { kind: 'fixture-failure', stage: 'unavailable', category: 'unavailable', httpStatus: null };
  let fd;
  try {
    fd = openSync(process.argv[2] ?? '/out/fixtures.log', constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
    const info = fstatSync(fd);
    if (!info.isFile()) throw new Error('unsafe');
    const bytes = Buffer.alloc(64 * 1024);
    const length = readSync(fd, bytes, 0, bytes.length, Math.max(0, info.size - bytes.length));
    result = classifyFixtureFailure(bytes.subarray(0, length).toString('utf8'));
  } catch { /* Closed static diagnosis; raw logs remain private. */ }
  finally { if (fd !== undefined) closeSync(fd); }
  process.stdout.write(JSON.stringify(result) + '\n');
}
