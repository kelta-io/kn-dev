/** Bounded real public-PKCE fixture command. No Playwright runtime dependency or token logs. */
import { spawn } from 'node:child_process';
import path from 'node:path';
import { beginRunSecretCapture, markRunSecretCaptureIncomplete, registerRunSecret } from '../identity/support/run-secrets';

export interface PublicToken { readonly accessToken: string; readonly idToken: string }
export async function mintPublicToken(input: {
  readonly issuer: string; readonly username: string; readonly password: string; readonly clientId: string;
  readonly script?: string;
}): Promise<PublicToken> {
  if ([input.issuer, input.username, input.password, input.clientId].some(value => !value || Buffer.byteLength(value) > 16_384))
    throw new Error('public credential fixture is incomplete');
  const complete = beginRunSecretCapture();
  const seen = new Set<string>();
  let stdout = '', capture = '', total = 0, failed = false;
  const save = (value: string): void => {
    if (!value || Buffer.byteLength(value) > 64 * 1024 || /[\r\n\0]/.test(value) || seen.size >= 64) throw new Error('credential capture limit');
    seen.add(value); registerRunSecret(value); registerRunSecret(encodeURIComponent(value));
  };
  save(input.password);
  const child = spawn('bash', [input.script ?? path.resolve(process.env.KN_GATE_PLATFORM_DIR ?? path.join(process.cwd(), '../platform'), 'identity-token.sh')], {
    env: {...process.env, ISSUER: input.issuer, USERNAME: input.username, PASSWORD: input.password,
      CLIENT_ID: input.clientId, KN_GATE_CAPTURE_FD: '3'},
    detached: true, stdio: ['ignore', 'pipe', 'pipe', 'pipe'],
  });
  const fail = (): void => {
    failed = true; markRunSecretCaptureIncomplete();
    // Only this newly created process group: a timed-out curl may otherwise outlive bash.
    if (child.pid !== undefined) { try { process.kill(-child.pid, 'SIGKILL'); } catch { /* Already closed. */ } }
  };
  if (!child.stdout || !child.stderr) { fail(); throw new Error('credential capture unavailable'); }
  const timer = setTimeout(fail, 60_000);
  const captured = new Set<string>();
  child.stdout.on('error', fail); child.stderr.on('error', fail);
  child.stdout.on('data', (bytes: Buffer) => {
    total += bytes.length; if (total > 256 * 1024) { fail(); return; } stdout += bytes.toString('utf8');
  });
  // Discard diagnostics instead of reflecting an upstream error body or failed secret argument.
  child.stderr.on('data', (bytes: Buffer) => { total += bytes.length; if (total > 256 * 1024) fail(); });
  const secretPipe = child.stdio[3];
  if (!secretPipe || !('on' in secretPipe)) { clearTimeout(timer); fail(); throw new Error('credential capture unavailable'); }
  secretPipe.on('error', fail);
  secretPipe.on('data', (bytes: Buffer) => {
    total += bytes.length; if (total > 256 * 1024) { fail(); return; }
    capture += bytes.toString('utf8');
    if (Buffer.byteLength(capture) > 64 * 1024) { fail(); return; }
    while (capture.includes('\n')) {
      const end = capture.indexOf('\n'), line = capture.slice(0, end); capture = capture.slice(end + 1);
      try {
        const entry: unknown = JSON.parse(line);
        if (!entry || typeof entry !== 'object' || !('kind' in entry) || !('value' in entry) ||
            typeof entry.kind !== 'string' || typeof entry.value !== 'string' ||
            !['code','verifier','access_token','id_token','refresh_token','kn_rt'].includes(entry.kind)) throw new Error('capture');
        save(entry.value); captured.add(entry.kind);
      } catch { fail(); }
    }
  });
  try {
    const status = await new Promise<number | null>((resolve, reject) => {
      child.once('error', () => reject(new Error('credential command failed')));
      child.once('close', resolve);
    });
    if (status !== 0 || failed || capture || !['code','verifier','access_token','id_token'].every(kind => captured.has(kind)))
      throw new Error('credential command failed');
    const values = new Map(stdout.trim().split('\n').map(line => {
      const separator = line.indexOf('='); return [line.slice(0, separator), line.slice(separator + 1)] as const;
    }));
    const accessToken = values.get('ACCESS_TOKEN'), idToken = values.get('ID_TOKEN');
    if (!accessToken || !idToken || !seen.has(accessToken) || !seen.has(idToken)) throw new Error('credential capture incomplete');
    complete(); return {accessToken, idToken};
  } catch {
    markRunSecretCaptureIncomplete(); throw new Error('public credential fixture failed');
  } finally { clearTimeout(timer); }
}
