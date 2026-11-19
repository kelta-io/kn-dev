/**
 * `kelta auth login|logout|status` (spec p5/19 R1–R4, R8, R9, C1–C10).
 */
import { browserLogin } from '../auth/login.ts';
import { signOut } from '../auth/logout.ts';
import { readToken, tokenLogin } from '../auth/withToken.ts';
import { type CommandDefinition, type Context, intOption, stringOption } from '../command.ts';
import { readBaseUrl } from '../config/baseUrl.ts';
import { profileOrFail, resolveConnection, select } from '../config/resolve.ts';
import { loadConfig } from '../config/store.ts';
import type { SecretRecord } from '../credentials/record.ts';
import { chooseStore, storeOf, storePreference } from '../credentials/stores.ts';
import { ApiFailure, CliError } from '../errors.ts';
import { getJson } from '../http/api.ts';
import { bindProfile } from '../profiles/binding.ts';

function explicitProfile(ctx: Context): string | undefined {
  if (ctx.profile !== undefined) return ctx.profile;
  const env = ctx.rt.env.KN_PROFILE?.trim();
  return env === undefined || env === '' ? undefined : env;
}

export const login: CommandDefinition = {
  group: 'auth',
  name: 'login',
  summary: 'Sign in to a tenant in the browser (or store a token from stdin with --with-token)',
  arguments: [],
  options: [
    { flags: '--base-url <url>', description: 'the tenant, <origin>/<slug> (default: the profile’s)' },
    { flags: '--no-browser', description: 'print the sign-in URL instead of opening a browser' },
    { flags: '--with-token', description: 'read a personal access token from standard input' },
    { flags: '--issuer <url>', description: 'the issuer (default: from <origin>/cli/config.json)' },
    { flags: '--client-id <id>', description: 'the OAuth client (default: from <origin>/cli/config.json)' },
    { flags: '--timeout <seconds>', description: 'how long to wait for the sign-in, 10-1800 (default 300)' },
    { flags: '--port <port>', description: 'the loopback port, 1024-65535 (default: one the OS picks)' },
  ],
  dangerous: false,
  requiresSession: false,
  examples: [
    {
      command: 'kelta auth login --base-url https://<host>/<slug>',
      description: 'sign in through the browser; the profile is named after the slug',
    },
    {
      command: 'kelta auth login --base-url https://<host>/<slug> --with-token',
      description: 'store a personal access token read from standard input',
    },
  ],
  async run(ctx, _args, options) {
    const { rt } = ctx;
    const timeoutSeconds = intOption(options, 'timeout', '--timeout', 10, 1800, 300);
    const port = intOption(options, 'port', '--port', 1024, 65535, 0);
    const config = loadConfig(rt);
    const explicit = explicitProfile(ctx);
    const rawBase =
      stringOption(options, 'baseUrl') ?? (explicit === undefined ? undefined : config.profiles[explicit]?.baseUrl);
    if (rawBase === undefined) throw new CliError('INVALID_ARGUMENTS', 'pass --base-url <origin>/<slug>');
    const base = readBaseUrl(rawBase);
    const binding = bindProfile(config, explicit, base);
    const preference = storePreference(rt.env, config.credentialStore);
    const choose = () => chooseStore(rt, preference);
    if (options.withToken === true) {
      const token = await readToken(rt);
      const done = await tokenLogin(rt, ctx.verbose, config, { base, binding, token, choose });
      return {
        data: { ...done, method: 'pat' },
        text: `Stored the token for ${done.baseUrl} as profile ${done.profile} (store: ${done.store}).`,
      };
    }
    const done = await browserLogin(rt, ctx.verbose, config, {
      base,
      binding,
      issuer: stringOption(options, 'issuer'),
      clientId: stringOption(options, 'clientId'),
      noBrowser: options.browser === false,
      timeoutSeconds,
      port,
      choose,
    });
    const ends = done.refreshable
      ? ''
      : ` The issuer sent no refresh token: the session ends at ${done.accessExpiresAt}.`;
    return {
      data: { ...done, method: 'oauth' },
      text: `Signed in to ${done.baseUrl} as profile ${done.profile} (store: ${done.store}).${ends}`,
    };
  },
};

export const logout: CommandDefinition = {
  group: 'auth',
  name: 'logout',
  summary: 'Sign out: revoke the session on the server, then delete it here',
  arguments: [],
  options: [{ flags: '--revoke', description: 'for a token profile: also revoke the personal access token' }],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta auth logout', description: 'sign the active profile out and end its session' },
    { command: 'kelta auth logout --revoke', description: 'also revoke the stored personal access token' },
  ],
  async run(ctx, _args, options) {
    const { rt } = ctx;
    const config = loadConfig(rt);
    const selection = select(rt.env, config, ctx.profile);
    if (selection.kind === 'none') throw new CliError('AUTH_REQUIRED', selection.reason);
    if (selection.kind === 'environment') {
      throw new CliError(
        'INVALID_ARGUMENTS',
        'KN_BASE_URL and KN_API_TOKEN are a connection with nothing stored; unset them to sign out',
      );
    }
    const profile = profileOrFail(config, selection.name);
    const outcome = await signOut(rt, ctx.verbose, {
      name: selection.name,
      profile,
      store: storeOf(rt, profile.store),
      revokePat: options.revoke === true,
    });
    const text = outcome.hadSession
      ? `Signed out of ${profile.baseUrl} (profile ${selection.name})${outcome.revoked ? '; the server revoked the session' : ''}.`
      : `The profile ${selection.name} had no session.`;
    return { data: { profile: selection.name, ...outcome }, text };
  },
};

interface Me {
  data?: { attributes?: { email?: unknown } };
}

export const status: CommandDefinition = {
  group: 'auth',
  name: 'status',
  summary: 'Show the profile, its tenant, issuer, method and store, and whether it is signed in',
  arguments: [],
  options: [{ flags: '--offline', description: 'do not ask the server who you are' }],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta auth status', description: 'who the active profile is signed in as' },
    { command: 'kelta auth status --offline --output json', description: 'what is stored, without a request' },
  ],
  async run(ctx, _args, options) {
    const { rt } = ctx;
    const config = loadConfig(rt);
    const selection = select(rt.env, config, ctx.profile);
    if (selection.kind === 'none') throw new CliError('AUTH_REQUIRED', selection.reason);
    const offline = options.offline === true;
    const out: Record<string, unknown> = {};
    let record: SecretRecord | null = null;
    if (selection.kind === 'environment') {
      Object.assign(out, {
        profile: null,
        baseUrl: readBaseUrl(selection.baseUrl, 'KN_BASE_URL').value,
        issuer: null,
        clientId: null,
        method: 'pat',
        store: null,
        authenticated: true,
      });
    } else {
      const profile = profileOrFail(config, selection.name);
      record = await storeOf(rt, profile.store).read(profile.id);
      Object.assign(out, {
        profile: selection.name,
        baseUrl: profile.baseUrl,
        issuer: profile.issuer,
        clientId: profile.clientId,
        method: profile.method,
        store: profile.store,
        authenticated: record !== null,
      });
    }
    if (!offline && out.authenticated === true) {
      try {
        const connection = resolveConnection(rt, ctx.verbose, ctx.profile);
        const me = await getJson<Me>(rt, connection, ctx.verbose, '/api/me');
        const email = me.data?.attributes?.email;
        out.email = typeof email === 'string' ? email : null;
        if (connection.store !== null && connection.profile !== null)
          record = await connection.store.read(connection.profile.id);
      } catch (error) {
        const ended =
          (error instanceof ApiFailure && error.status === 401) ||
          (error instanceof CliError && (error.code === 'SESSION_ENDED' || error.code === 'AUTH_REQUIRED'));
        if (!ended) throw error;
        out.authenticated = false;
        out.email = null;
      }
    }
    if (record?.kind === 'oauth') {
      out.accessExpiresAt = record.accessExpiresAt;
      out.refreshable = record.refreshToken !== undefined;
    }
    const lines = [
      `profile:       ${out.profile ?? '(environment)'}`,
      `base URL:      ${out.baseUrl}`,
      `issuer:        ${out.issuer ?? '-'}`,
      `client:        ${out.clientId ?? '-'}`,
      `method:        ${out.method}`,
      `store:         ${out.store ?? '-'}`,
      `authenticated: ${out.authenticated ? 'yes' : 'no'}`,
    ];
    if (out.email !== undefined) lines.push(`user:          ${out.email ?? '-'}`);
    if (out.accessExpiresAt !== undefined) {
      lines.push(
        out.refreshable
          ? `access token:  until ${out.accessExpiresAt}, refreshed as needed`
          : `session ends:  ${out.accessExpiresAt} (no refresh token)`,
      );
    }
    return { data: out, text: lines.join('\n') };
  },
};
