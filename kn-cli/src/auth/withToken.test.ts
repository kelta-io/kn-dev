import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { cli, storedRecord } from '../testing/seed.ts';
import { identifyPat } from './withToken.ts';

describe('--with-token (spec p5/19 C5)', () => {
  it('reads one line from stdin', async () => {
    const platform = new FakePlatform();
    platform.pats.set('p1', { id: 'tok-1', token: 'klt_Ab3xSECRETVALUE' });
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    rt.stdin = 'klt_Ab3xSECRETVALUE\nignored second line\n';
    expect(await cli(rt, ['auth', 'login', '--base-url', BASE, '--with-token'])).toBe(0);
    expect(storedRecord(rt)).toEqual({ kind: 'pat', token: 'klt_Ab3xSECRETVALUE', tokenId: 'tok-1' });
    expect(rt.captured.out + rt.captured.err).not.toContain('SECRETVALUE');
    // A token that is refused stores nothing
    const other = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    other.stdin = 'klt_wrongtoken\n';
    expect(await cli(other, ['auth', 'login', '--base-url', BASE, '--with-token', '--output', 'json'])).toBe(3);
    expect(other.captured.err).toContain('TOKEN_INVALID');
    expect(storedRecord(other)).toBeNull();
  });

  it('does not echo on a terminal', async () => {
    // The terminal path reads in raw mode and writes only the prompt and a newline
    // (platform/node.ts readSecretLine); the command never prints the line it read.
    const platform = new FakePlatform();
    platform.pats.set('p1', { id: 'tok-1', token: 'klt_EchoTESTVALUE' });
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    rt.tty.stdin = true;
    rt.stdin = 'klt_EchoTESTVALUE\n';
    expect(await cli(rt, ['auth', 'login', '--base-url', BASE, '--with-token'])).toBe(0);
    expect(rt.captured.out + rt.captured.err).not.toContain('EchoTESTVALUE');
  });

  it('matches exactly one prefix', () => {
    const rows = [
      { id: 'a', attributes: { tokenPrefix: 'klt_Ab3x' } },
      { id: 'b', attributes: { tokenPrefix: 'klt_Q9zP' } },
    ];
    expect(identifyPat(rows, 'klt_Ab3xrest')).toBe('a');
    expect(identifyPat(rows, 'klt_NONErest')).toBeNull();
    expect(identifyPat([...rows, { id: 'c', attributes: { tokenPrefix: 'klt_Ab3x' } }], 'klt_Ab3xrest')).toBeNull();
  });
});
