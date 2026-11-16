import { describe, expect, it } from 'vitest';

import { fakeRuntime } from '../testing/fakes.ts';
import { childEnv, openBrowser } from './browser.ts';

describe('the browser opener (spec p5/19 R2, C15)', () => {
  it('spawns the opener without a shell, the URL as one argument', () => {
    const rt = fakeRuntime({ env: { KN_API_TOKEN: 'klt_secret', PATH: '/usr/bin' } });
    const url = 'https://kelta.example/auth/acme/oauth2/authorize?a=1&b=$(rm -rf ~);x';
    expect(openBrowser(rt, url)).toBe(true);
    expect(rt.spawned).toHaveLength(1);
    expect(rt.spawned[0]?.command).toBe('xdg-open');
    expect(rt.spawned[0]?.args).toEqual([url]);
    expect(rt.spawned[0]?.env.KN_API_TOKEN).toBeUndefined();
    expect(rt.spawned[0]?.env.PATH).toBe('/usr/bin');
  });

  it('a child gets no KN_API_TOKEN', () => {
    expect(childEnv({ KN_API_TOKEN: 'x', HOME: '/h' })).toEqual({ HOME: '/h' });
  });
});
