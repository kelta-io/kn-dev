import { describe, expect, it } from 'vitest';

import { buildInfo, releaseVersion } from './build.ts';

const COMMIT = '0123456789abcdef0123456789abcdef01234567';

describe('versions (spec p5/19 C28)', () => {
  it('tag version and commit', () => {
    expect(releaseVersion({ tags: ['v1.2.3', 'other'], commit: COMMIT, packageVersion: '1.2.3' })).toBe('1.2.3');
    expect(() => releaseVersion({ tags: ['v1.2.3'], commit: COMMIT, packageVersion: '1.2.4' })).toThrow(/differs/);
    expect(() => releaseVersion({ tags: ['v1.2.3', 'v1.2.4'], commit: COMMIT, packageVersion: '1.2.3' })).toThrow(
      /several/,
    );
  });

  it('untagged is 0.0.0-dev+<commit>', () => {
    expect(releaseVersion({ tags: [], commit: COMMIT, packageVersion: '1.2.3' })).toBe(`0.0.0-dev+${COMMIT}`);
    expect(releaseVersion({ tags: ['v1.2'], commit: COMMIT, packageVersion: '1.2.3' })).toBe(`0.0.0-dev+${COMMIT}`);
    // A source run is not a release
    expect(buildInfo({ platform: 'linux', arch: 'x64' })).toEqual({
      version: '0.0.0-dev+unknown',
      commit: 'unknown',
      target: 'linux-x64',
      release: false,
    });
  });
});
