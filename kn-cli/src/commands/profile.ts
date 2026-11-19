/**
 * `kelta profile list|show|use|rename|remove` (spec p5/19 R5, C7, C8).
 *
 * `rename` changes only the config: the store is keyed by the profile id, so no secret moves.
 * `remove` signs the profile out as `auth logout` does (its session revoked on the server), then
 * deletes it.
 */
import { signOut } from '../auth/logout.ts';
import type { CommandDefinition } from '../command.ts';
import { profileOrFail } from '../config/resolve.ts';
import { checkProfileName, loadConfig, saveConfig } from '../config/store.ts';
import { storeOf } from '../credentials/stores.ts';
import { CliError } from '../errors.ts';

export const list: CommandDefinition = {
  group: 'profile',
  name: 'list',
  summary: 'List the profiles; the active one is marked',
  arguments: [],
  options: [],
  dangerous: false,
  requiresSession: false,
  examples: [{ command: 'kelta profile list', description: 'every profile, the default marked' }],
  async run(ctx) {
    const config = loadConfig(ctx.rt);
    const rows = Object.entries(config.profiles)
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([name, p]) => ({
        name,
        baseUrl: p.baseUrl,
        method: p.method,
        store: p.store,
        active: name === config.defaultProfile,
      }));
    const text =
      rows.length === 0
        ? 'No profiles. Sign in with kelta auth login --base-url <origin>/<slug>.'
        : rows.map((r) => `${r.active ? '*' : ' '} ${r.name}\t${r.baseUrl}\t${r.method}\t${r.store}`).join('\n');
    return { data: rows, text };
  },
};

export const show: CommandDefinition = {
  group: 'profile',
  name: 'show',
  summary: 'Show one profile (default: the active one)',
  arguments: [{ name: 'name', description: 'the profile', required: false }],
  options: [],
  dangerous: false,
  requiresSession: false,
  examples: [{ command: 'kelta profile show <profile>', description: "one profile's base URL, issuer and store" }],
  async run(ctx, args) {
    const config = loadConfig(ctx.rt);
    const name = args[0] ?? ctx.profile ?? config.defaultProfile;
    if (name === null || name === undefined) throw new CliError('PROFILE_NOT_FOUND', 'no profile is active');
    const p = profileOrFail(config, name);
    const data = { name, ...p, active: name === config.defaultProfile };
    const text = [
      `name:      ${name}${data.active ? ' (active)' : ''}`,
      `base URL:  ${p.baseUrl}`,
      `issuer:    ${p.issuer ?? '-'}`,
      `client:    ${p.clientId ?? '-'}`,
      `method:    ${p.method}`,
      `store:     ${p.store}`,
    ].join('\n');
    return { data, text };
  },
};

export const use: CommandDefinition = {
  group: 'profile',
  name: 'use',
  summary: 'Make a profile the default',
  arguments: [{ name: 'name', description: 'the profile', required: true }],
  options: [],
  dangerous: false,
  requiresSession: false,
  examples: [{ command: 'kelta profile use <profile>', description: 'make a profile the default' }],
  async run(ctx, args) {
    const name = args[0] as string;
    const config = loadConfig(ctx.rt);
    profileOrFail(config, name);
    config.defaultProfile = name;
    saveConfig(ctx.rt, config);
    return { data: { defaultProfile: name }, text: `The default profile is ${name}.` };
  },
};

export const rename: CommandDefinition = {
  group: 'profile',
  name: 'rename',
  summary: 'Rename a profile; its session stays',
  arguments: [
    { name: 'from', description: 'the profile', required: true },
    { name: 'to', description: 'its new name', required: true },
  ],
  options: [],
  dangerous: false,
  requiresSession: false,
  examples: [{ command: 'kelta profile rename <profile> <new-name>', description: 'rename a profile' }],
  async run(ctx, args) {
    const [from, to] = args as [string, string];
    const config = loadConfig(ctx.rt);
    const profile = profileOrFail(config, from);
    checkProfileName(to);
    if (config.profiles[to] !== undefined) throw new CliError('PROFILE_EXISTS', `a profile named ${to} exists`);
    delete config.profiles[from];
    config.profiles[to] = profile;
    if (config.defaultProfile === from) config.defaultProfile = to;
    saveConfig(ctx.rt, config);
    return { data: { from, to }, text: `Renamed ${from} to ${to}.` };
  },
};

export const remove: CommandDefinition = {
  group: 'profile',
  name: 'remove',
  summary: 'Sign a profile out (revoking its session) and delete it',
  arguments: [{ name: 'name', description: 'the profile', required: true }],
  options: [],
  dangerous: false,
  requiresSession: false,
  examples: [{ command: 'kelta profile remove <profile>', description: 'remove a profile and its stored session' }],
  async run(ctx, args) {
    const name = args[0] as string;
    const config = loadConfig(ctx.rt);
    const profile = profileOrFail(config, name);
    let failure: unknown = null;
    try {
      await signOut(ctx.rt, ctx.verbose, { name, profile, store: storeOf(ctx.rt, profile.store), revokePat: false });
    } catch (error) {
      // The local record is gone either way (C6); the profile goes too, and the failure is reported.
      if (!(error instanceof CliError && error.code === 'REVOCATION_FAILED')) throw error;
      failure = error;
    }
    delete config.profiles[name];
    if (config.defaultProfile === name) config.defaultProfile = null;
    saveConfig(ctx.rt, config);
    if (failure !== null) throw failure;
    return { data: { removed: name }, text: `Removed the profile ${name}.` };
  },
};
