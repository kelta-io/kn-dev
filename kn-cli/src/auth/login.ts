/**
 * `auth login`: the browser sign-in (spec p5/19 R1, R2, C1–C4, C7, C11, C13). Security path.
 *
 * Code flow with PKCE S256, scope `openid`, the profile's issuer and client, a loopback redirect
 * on `127.0.0.1`. `--select-account` adds `prompt=select_account`, so kn-identity's picker chooses
 * the assignment (kn-dev spec p9/13 R22). The CLI keeps the OAuth tokens (it mints no PAT) and prints the sign-in URL and
 * the issuer's origin on stderr; without `--no-browser` it also opens the system browser.
 */
import type { BaseUrl } from '../config/baseUrl.ts';
import { type Config, newProfileId, type Profile, saveConfig } from '../config/store.ts';
import type { SecretRecord } from '../credentials/record.ts';
import type { SecretStore } from '../credentials/stores.ts';
import { storeOf } from '../credentials/stores.ts';
import { CliError } from '../errors.ts';
import type { Verbose } from '../http/verbose.ts';
import type { Binding } from '../profiles/binding.ts';
import type { Runtime } from '../runtime.ts';
import { openBrowser } from './browser.ts';
import { chooseIssuer, discover, type Endpoints } from './issuer.ts';
import { startLoopback } from './loopback.ts';
import { exchangeCode, revoke } from './oauth.ts';
import { newPkce, newState } from './pkce.ts';

export interface LoginInput {
  base: BaseUrl;
  binding: Binding;
  issuer?: string | undefined;
  clientId?: string | undefined;
  noBrowser: boolean;
  /** `--select-account`: the authorization request sends `prompt=select_account` (kn-dev spec p9/13 R22). */
  selectAccount?: boolean;
  timeoutSeconds: number;
  port: number;
  choose(): Promise<SecretStore>;
}

export interface LoginOutcome {
  profile: string;
  baseUrl: string;
  issuer: string;
  store: string;
  /** null when the issuer sent no refresh token: the session ends with the access token. */
  refreshable: boolean;
  accessExpiresAt: string;
}

export function authorizeUrl(
  endpoints: Endpoints,
  input: { clientId: string; redirectUri: string; state: string; challenge: string; selectAccount?: boolean },
): string {
  const url = new URL(endpoints.authorization);
  url.searchParams.set('response_type', 'code');
  url.searchParams.set('client_id', input.clientId);
  url.searchParams.set('redirect_uri', input.redirectUri);
  url.searchParams.set('scope', 'openid');
  url.searchParams.set('state', input.state);
  url.searchParams.set('code_challenge', input.challenge);
  url.searchParams.set('code_challenge_method', 'S256');
  // kn-identity's picker chooses the assignment the grant is bound to (kn-dev spec p9/02 R11 (a)).
  if (input.selectAccount === true) url.searchParams.set('prompt', 'select_account');
  return url.toString();
}

/**
 * Writes the new record and the profile; a record the profile kept in another store is removed.
 * The replaced record is not revoked: a grant revocation could end the new session too, when both
 * came through one browser session (spec p1/09b C9). Shared with `--with-token`.
 */
export async function keepSession(
  rt: Pick<Runtime, 'env' | 'process' | 'keychain' | 'random'>,
  input: {
    config: Config;
    binding: Binding;
    store: SecretStore;
    record: SecretRecord;
    profile: Omit<Profile, 'id' | 'store'>;
    revokeNew: () => Promise<unknown>;
  },
): Promise<Profile> {
  const { config, binding, store, record } = input;
  const id = binding.existing?.id ?? newProfileId(rt);
  const previousStore = binding.existing === null ? null : storeOf(rt, binding.existing.store);
  try {
    await store.write(id, record);
  } catch (error) {
    await input.revokeNew();
    const why = error instanceof Error ? error.message : String(error);
    throw new CliError('CREDENTIAL_STORE_WRITE_FAILED', `the session could not be stored (${why}); nothing was kept`);
  }
  if (previousStore !== null && previousStore.kind !== store.kind) await previousStore.delete(id).catch(() => false);
  const profile: Profile = { ...input.profile, id, store: store.kind };
  config.profiles[binding.name] = profile;
  if (binding.makeDefault) config.defaultProfile = binding.name;
  saveConfig(rt, config);
  return profile;
}

export async function browserLogin(
  rt: Runtime,
  log: Verbose,
  config: Config,
  input: LoginInput,
): Promise<LoginOutcome> {
  const { base, binding } = input;
  const choice = await chooseIssuer(rt, base, { issuer: input.issuer, clientId: input.clientId });
  if (binding.existing?.issuer && binding.existing.issuer !== choice.issuer) {
    throw new CliError(
      'ISSUER_MISMATCH',
      `the profile ${binding.name} signed in through ${binding.existing.issuer}, not ${choice.issuer}; a moved issuer is a new profile (--profile <name>)`,
    );
  }
  const endpoints = await discover(rt, choice.issuer);
  const store = await input.choose();
  const pkce = newPkce(rt);
  const state = newState(rt);
  const loopback = await startLoopback({
    slug: base.slug,
    state,
    port: input.port,
    timeoutMs: input.timeoutSeconds * 1000,
  });
  let code: string;
  try {
    const url = authorizeUrl(endpoints, {
      clientId: choice.clientId,
      redirectUri: loopback.redirectUri,
      state,
      challenge: pkce.challenge,
      selectAccount: input.selectAccount === true,
    });
    rt.io.err(`Sign in with ${new URL(choice.issuer).origin} for ${base.value}.\n`);
    if (!input.noBrowser && openBrowser(rt, url)) rt.io.err('Opening your browser. If it does not open, visit:\n');
    else rt.io.err('Open this URL in a browser to sign in:\n');
    rt.io.err(`${url}\n`);
    code = await loopback.code;
  } finally {
    loopback.close();
  }
  const record = await exchangeCode(rt, log, {
    tokenEndpoint: endpoints.token,
    clientId: choice.clientId,
    code,
    verifier: pkce.verifier,
    redirectUri: loopback.redirectUri,
  });
  await keepSession(rt, {
    config,
    binding,
    store,
    record,
    profile: { baseUrl: base.value, issuer: choice.issuer, clientId: choice.clientId, method: 'oauth' },
    revokeNew: async () => {
      if (endpoints.revocation === null) return;
      const token = record.refreshToken ?? record.accessToken;
      const hint = record.refreshToken === undefined ? 'access_token' : 'refresh_token';
      await revoke(rt, log, { revocationEndpoint: endpoints.revocation, clientId: choice.clientId, token, hint });
    },
  });
  return {
    profile: binding.name,
    baseUrl: base.value,
    issuer: choice.issuer,
    store: store.kind,
    refreshable: record.refreshToken !== undefined,
    accessExpiresAt: record.accessExpiresAt,
  };
}
