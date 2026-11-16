/**
 * The build's identity (spec p5/19 R14, C28). A release binary is compiled with
 * `--define KN_CLI_VERSION="<semver>" --define KN_CLI_COMMIT="<sha>" --define KN_CLI_TARGET="<target>"`
 * (scripts/binaries.ts). A build from an untagged commit is `0.0.0-dev+<commit>` and is not a
 * release; source runs (tests, `bun src/main.ts`) are `0.0.0-dev+unknown`.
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
  /** A compiled release: a plain semantic version from a `v*` tag. */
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
 * The version of a build (C28): the one `v<semver>` tag on the commit, which must equal the
 * package version; else `0.0.0-dev+<commit>`.
 */
export function releaseVersion(input: { tags: readonly string[]; commit: string; packageVersion: string }): string {
  if (!COMMIT.test(input.commit)) throw new Error(`not a full commit: ${input.commit}`);
  const versions = input.tags
    .map((tag) => /^v(.+)$/.exec(tag)?.[1])
    .filter((v): v is string => v !== undefined && SEMVER.test(v));
  if (versions.length > 1) throw new Error(`several release tags on ${input.commit}: ${versions.join(', ')}`);
  const [version] = versions;
  if (version === undefined) return `0.0.0-dev+${input.commit}`;
  if (version !== input.packageVersion) {
    throw new Error(`tag v${version} differs from package.json's version ${input.packageVersion}`);
  }
  return version;
}
