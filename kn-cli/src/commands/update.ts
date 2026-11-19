/**
 * `kelta update [--check] [--base-url <url>] [--yes]` (spec p5/19 R15, C26).
 *
 * Installs the build the platform serves (its `/cli/manifest.json`), newer or older: the
 * platform's pin is the build that matches its API. The origin is the active profile's, or
 * `--base-url`'s. Threat model: the binary is as trusted as that origin over TLS. An install from
 * an origin no configured profile names asks on a terminal, and with no terminal and no `--yes` is
 * refused before any request. A dev build refuses to install.
 */
import { type CommandDefinition, confirm, stringOption } from '../command.ts';
import { readBaseUrl } from '../config/baseUrl.ts';
import { select } from '../config/resolve.ts';
import { loadConfig } from '../config/store.ts';
import { CliError } from '../errors.ts';
import { compareVersions, fetchManifest } from '../update/manifest.ts';
import { binaryPath, checkWritable, download, replaceFile } from '../update/selfUpdate.ts';

export const update: CommandDefinition = {
  group: null,
  name: 'update',
  summary: 'Install the kelta build the platform serves',
  arguments: [],
  options: [
    { flags: '--check', description: 'only report whether the served build differs' },
    { flags: '--base-url <url>', description: 'the platform, <origin>/<slug> (default: the active profile’s)' },
    { flags: '--yes', description: 'install from an origin no profile names without asking' },
  ],
  dangerous: true,
  requiresSession: false,
  examples: [
    { command: 'kelta update --check', description: 'whether the platform serves another build' },
    { command: 'kelta update', description: "install the build the active profile's platform serves" },
    {
      command: 'kelta update --base-url https://<host>/<slug> --yes',
      description: 'install from a platform no profile names',
    },
  ],
  asks: (_args, options) => options.check !== true && options.baseUrl !== undefined,
  async run(ctx, _args, options) {
    const { rt, build } = ctx;
    const check = options.check === true;
    const config = loadConfig(rt);
    const flag = stringOption(options, 'baseUrl');
    let origin: string;
    if (flag !== undefined) {
      origin = readBaseUrl(flag).origin;
    } else {
      const selection = select(rt.env, config, ctx.profile);
      if (selection.kind === 'none')
        throw new CliError('INVALID_ARGUMENTS', 'pass --base-url <origin>/<slug>, or sign in first');
      const raw = selection.kind === 'environment' ? selection.baseUrl : config.profiles[selection.name]?.baseUrl;
      if (raw === undefined)
        throw new CliError(
          'PROFILE_NOT_FOUND',
          `no profile named ${selection.kind === 'profile' ? selection.name : ''}`,
        );
      origin = readBaseUrl(raw).origin;
    }
    if (!check) {
      if (!build.release) {
        throw new CliError(
          'NOT_A_RELEASE_BINARY',
          `this is a development build (${build.version}); install a served build with install.sh`,
        );
      }
      const known = Object.values(config.profiles).some((p) => {
        try {
          return readBaseUrl(p.baseUrl).origin === origin;
        } catch {
          return false;
        }
      });
      if (!known)
        await confirm(
          ctx,
          options.yes === true,
          `Install the kelta build served by ${origin}, which no profile names?`,
        );
    }
    const manifest = await fetchManifest(rt, origin);
    const same = manifest.version === build.version && manifest.commit === build.commit;
    if (check) {
      const data = { current: build.version, served: manifest.version, updateAvailable: !same, target: build.target };
      const text = same
        ? `kelta ${build.version} is the build ${origin} serves.`
        : `${origin} serves kelta ${manifest.version}; this is ${build.version}. Run kelta update.`;
      return { data, text };
    }
    if (same) {
      return {
        data: { current: build.version, served: manifest.version, updated: false },
        text: `kelta ${build.version} is the build ${origin} serves; nothing to do.`,
      };
    }
    const file = binaryPath(rt.process.execPath);
    checkWritable(file);
    const bytes = await download(rt, origin, manifest, build.target);
    replaceFile(file, bytes);
    const direction = compareVersions(manifest.version, build.version) < 0 ? 'older' : 'newer';
    return {
      data: { current: build.version, served: manifest.version, updated: true, older: direction === 'older' },
      text: `Installed kelta ${manifest.version} from ${origin} (${direction} than ${build.version}) at ${file}.`,
    };
  },
};
