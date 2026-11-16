/**
 * Builds the `kelta` binaries and the files the image serves (spec p5/19 C21, C22, C28):
 *
 *   <out>/manifest.json                      kn-protocol schemas/cli/manifest.v1.schema.json
 *   <out>/SHA256SUMS                         `<sha256>  kelta-<target>`, one line per target
 *   <out>/releases/<version>/kelta-<target>  the single-file binaries
 *
 * The version is the commit's `v<semver>` tag (it must equal package.json's version), else
 * `0.0.0-dev+<commit>`; `builtAt` is the commit's time, so a rebuild of a commit names the same
 * build. Run with the pinned Bun: `bun scripts/binaries.ts --out dist/cli [--host | --target <t>…]`.
 */
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { releaseVersion, TARGETS, type Target, targetOf } from '../src/build.ts';

function git(...args: string[]): string {
  return execFileSync('git', args, { encoding: 'utf-8' }).trim();
}

function parseArgs(argv: string[]): { out: string; targets: Target[] } {
  let out = 'dist/cli';
  const targets: Target[] = [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--out') out = argv[++i] ?? out;
    else if (arg === '--host') {
      const host = targetOf(process.platform, process.arch);
      if (!(TARGETS as readonly string[]).includes(host)) throw new Error(`no target for this host: ${host}`);
      targets.push(host as Target);
    } else if (arg === '--target') {
      const target = argv[++i] ?? '';
      if (!(TARGETS as readonly string[]).includes(target)) throw new Error(`unknown target: ${target}`);
      targets.push(target as Target);
    } else throw new Error(`unknown argument: ${arg}`);
  }
  return { out, targets: targets.length === 0 ? [...TARGETS] : targets };
}

const { out, targets } = parseArgs(process.argv.slice(2));
// Bun builds the Linux targets for the host's libc; the served binaries are glibc ones.
const report = (process.report?.getReport() ?? {}) as { header?: { glibcVersionRuntime?: string } };
if (process.platform === 'linux' && report.header?.glibcVersionRuntime === undefined) {
  throw new Error('build the binaries on a glibc host: on musl, Bun builds musl binaries');
}
const commit = git('rev-parse', 'HEAD');
const tags = git('tag', '--points-at', 'HEAD').split('\n').filter(Boolean);
const packageVersion = (JSON.parse(readFileSync('package.json', 'utf-8')) as { version: string }).version;
const version = releaseVersion({ tags, commit, packageVersion });
const builtAt = new Date(git('show', '-s', '--format=%cI', 'HEAD')).toISOString().replace(/\.\d{3}Z$/, 'Z');

rmSync(out, { recursive: true, force: true });
const releaseDir = path.join(out, 'releases', version);
mkdirSync(releaseDir, { recursive: true });

const entries: Record<string, { path: string; sha256: string; size: number }> = {};
const sums: string[] = [];
for (const target of [...targets].sort()) {
  const name = `kelta-${target}`;
  const file = path.join(releaseDir, name);
  execFileSync(
    process.execPath,
    [
      'build',
      'src/main.ts',
      '--compile',
      `--target=bun-${target}`,
      '--minify',
      '--define',
      `KN_CLI_VERSION=${JSON.stringify(version)}`,
      '--define',
      `KN_CLI_COMMIT=${JSON.stringify(commit)}`,
      '--define',
      `KN_CLI_TARGET=${JSON.stringify(target)}`,
      '--outfile',
      file,
    ],
    { stdio: ['ignore', 'ignore', 'inherit'] },
  );
  const sha256 = createHash('sha256').update(readFileSync(file)).digest('hex');
  entries[target] = { path: `/cli/releases/${version}/${name}`, sha256, size: statSync(file).size };
  sums.push(`${sha256}  ${name}`);
}

const manifest = { manifestVersion: 1, version, commit, builtAt, targets: entries };
writeFileSync(path.join(out, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
writeFileSync(path.join(out, 'SHA256SUMS'), `${sums.join('\n')}\n`);
process.stdout.write(`${JSON.stringify({ version, commit, targets: Object.keys(entries) })}\n`);
