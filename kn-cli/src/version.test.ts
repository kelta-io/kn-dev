import { describe, expect, it } from 'vitest';

import { buildInfo, devVersion, isRelease, releaseVersion } from './build.ts';
import { compareVersions } from './update/manifest.ts';

const COMMIT = '0123456789abcdef0123456789abcdef01234567';

describe('versions (spec p5/19 C28)', () => {
  it('a release is the commit time as 0.<YYYYMMDD>.<HHMMSS>', () => {
    expect(releaseVersion({ commit: COMMIT, committedAt: '2026-11-19T14:30:05Z' })).toBe('0.20261119.143005');
    // UTC, whatever the commit's offset; each part a plain number
    expect(releaseVersion({ commit: COMMIT, committedAt: '2026-01-02T01:00:07+02:00' })).toBe('0.20260101.230007');
    expect(releaseVersion({ commit: COMMIT, committedAt: '2026-03-04T00:00:05Z' })).toBe('0.20260304.5');
    expect(isRelease(releaseVersion({ commit: COMMIT, committedAt: '2026-03-04T00:00:00Z' }))).toBe(true);
    expect(() => releaseVersion({ commit: 'abc', committedAt: '2026-11-19T14:30:05Z' })).toThrow(/full commit/);
    expect(() => releaseVersion({ commit: COMMIT, committedAt: 'yesterday' })).toThrow(/commit time/);
  });

  it('a later commit is a higher version', () => {
    const times = ['2026-11-19T23:59:59Z', '2026-11-20T00:00:00Z', '2026-11-20T00:00:01Z', '2027-01-01T00:00:00Z'];
    const versions = times.map((committedAt) => releaseVersion({ commit: COMMIT, committedAt }));
    for (let i = 1; i < versions.length; i += 1) {
      expect(compareVersions(versions[i - 1] ?? '', versions[i] ?? '')).toBe(-1);
    }
  });

  it('any other build is 0.0.0-dev+<commit>, not a release', () => {
    expect(devVersion(COMMIT)).toBe(`0.0.0-dev+${COMMIT}`);
    expect(isRelease(devVersion(COMMIT))).toBe(false);
    // A source run is not a release
    expect(buildInfo({ platform: 'linux', arch: 'x64' })).toEqual({
      version: '0.0.0-dev+unknown',
      commit: 'unknown',
      target: 'linux-x64',
      release: false,
    });
  });
});
