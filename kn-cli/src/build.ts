/**
 * The build's identity (spec p5/19 R14, C28). A release binary is compiled with
 * `--define KN_CLI_VERSION="<semver>" --define KN_CLI_COMMIT="<sha>" --define KN_CLI_TARGET="<target>"`
 * (`scripts/binaries.ts --release`, which the image's build runs); its version is the commit's own
 * (`releaseVersion`). Any other build is `0.0.0-dev+<commit>` and is not a release; source runs
 * (tests, `bun src/main.ts`) are `0.0.0-dev+unknown`.
 */

declare const KN_CLI_VERSION: string | undefined;
declare const KN_CLI_COMMIT: string | undefined;
declare const KN_CLI_TARGET: string | undefined;

export const TARGETS = ['linux-x64', 'linux-arm64', 'darwin-arm64'] as const;
export type Target = (typeof TARGETS)[number];

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const COMMIT = /^[0-9a-f]{40}$/;

export interface BuildInfo {
  version: string;
  commit: string;
  target: string;
  /** A compiled release: a plain semantic version (`releaseVersion`) and a full commit. */
  release: boolean;
}

/** `<os>-<arch>` of a platform, or `<platform>-<arch>` when no target names it. */
export function targetOf(platform: string, arch: string): string {
  const os = platform === 'darwin' ? 'darwin' : platform;
  return `${os}-${arch}`;
}

export function isRelease(version: string): boolean {
  return SEMVER.test(version);
}

export function buildInfo(runtime: { platform: string; arch: string }): BuildInfo {
  const version = typeof KN_CLI_VERSION === 'string' ? KN_CLI_VERSION : '0.0.0-dev+unknown';
  const commit = typeof KN_CLI_COMMIT === 'string' ? KN_CLI_COMMIT : 'unknown';
  const target = typeof KN_CLI_TARGET === 'string' ? KN_CLI_TARGET : targetOf(runtime.platform, runtime.arch);
  return { version, commit, target, release: isRelease(version) && COMMIT.test(commit) };
}

/**
 * The version of a release build (C28): `0.<YYYYMMDD>.<HHMMSS>` of the commit's committer time in
 * UTC, each part a plain number (`2026-11-19T09:05:07Z` is `0.20261119.90507`). It comes from the
 * commit alone: every build of a commit names the same version, a later main commit a higher one,
 * and a shallow checkout is enough. kn-cli has no tags of its own (the platform version names a
 * release, spec ops/monorepo); the manifest's `commit` names the exact build.
 */
export function releaseVersion(input: { commit: string; committedAt: string }): string {
  if (!COMMIT.test(input.commit)) throw new Error(`not a full commit: ${input.commit}`);
  const at = new Date(input.committedAt);
  if (Number.isNaN(at.getTime())) throw new Error(`not a commit time: ${input.committedAt}`);
  const day = at.getUTCFullYear() * 10_000 + (at.getUTCMonth() + 1) * 100 + at.getUTCDate();
  const time = at.getUTCHours() * 10_000 + at.getUTCMinutes() * 100 + at.getUTCSeconds();
  const version = `0.${day}.${time}`;
  if (!SEMVER.test(version)) throw new Error(`not a release version: ${version}`);
  return version;
}

/** The version of a build that is not a release (C28). */
export function devVersion(commit: string): string {
  return `0.0.0-dev+${commit}`;
}
