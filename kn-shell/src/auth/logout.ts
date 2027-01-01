// Sign-out (spec p1/11 → Sign-in, Sign-out; R12; spec p1/09b finding 17).
import type { ShellConfig } from '../boot/config.ts';
import { hostCredentialEndpoints } from '../boot/mount.ts';
import { shellPaths } from '../boot/tenant.ts';
import {
  assignmentSwitchKey,
  CALLBACK_PROCESSED_KEY,
  draftPrefix,
  justLoggedOutKey,
  loginAttemptsKey,
  removeKey,
  removeKeys,
  returnToKey,
  sessionKey,
  themeKey,
  transactionKey,
  writeKey,
} from './keys.ts';
import type { PageNavigation } from './navigation.ts';
import { discover, type OidcDeps } from './oidc.ts';
import { createRandomToken } from './pkce.ts';
import { peekSession } from './storage.ts';

export interface SignOutDeps extends OidcDeps {
  readonly localStorage: Storage;
  readonly sessionStorage: Storage;
  readonly navigation: PageNavigation;
  readonly origin: string;
  readonly document: Document;
}

/** Removes every key of the workspace this tab or browser holds, then sets the signed-out flag. */
export function clearWorkspaceKeys(slug: string, local: Storage, session: Storage): void {
  removeKey(local, sessionKey(slug));
  removeKey(local, themeKey(slug));
  removeKey(local, assignmentSwitchKey(slug));
  removeKey(session, transactionKey(slug));
  removeKey(session, loginAttemptsKey(slug));
  removeKey(session, returnToKey(slug));
  removeKey(session, CALLBACK_PROCESSED_KEY);
  removeKeys(session, draftPrefix(slug));
  writeKey(session, justLoggedOutKey(slug), 'true');
}

/**
 * Builds the end-session form with DOM methods (never an HTML string) and submits it: a `POST`,
 * so the ID token never sits in a URL, a history entry or an access log.
 */
export function submitEndSessionForm(
  document: Document,
  action: string,
  fields: Readonly<Record<string, string>>,
): void {
  const form = document.createElement('form');
  form.method = 'post';
  form.action = action;
  form.hidden = true;
  for (const [name, value] of Object.entries(fields)) {
    const input = document.createElement('input');
    input.type = 'hidden';
    input.name = name;
    input.value = value;
    form.append(input);
  }
  document.body.append(form);
  form.submit();
}

/**
 * On a custom host (kn-dev spec p9/10 R26): revokes the grant through the host's own revocation
 * endpoint, which reads and clears the host's refresh cookie (the issuer's end-session cannot:
 * the cookie is not on its host). Best effort, bounded by the HTTP timeout: end-session follows
 * whatever it answers.
 */
export async function revokeOnHost(config: ShellConfig, deps: OidcDeps): Promise<void> {
  const host = hostCredentialEndpoints();
  if (host === null) {
    return;
  }
  try {
    await deps.fetch(host.revocation, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/json' },
      body: new URLSearchParams({ client_id: config.clientId }).toString(),
      credentials: 'include',
      signal: AbortSignal.timeout(deps.timeoutMs()),
    });
  } catch {
    // End-session still revokes the grant at the issuer.
  }
}

/**
 * Signs out of the workspace: clears its keys, then posts end-session to the issuer (it ends the
 * provider session, revokes the grants and clears the refresh cookie). Without an end-session
 * endpoint (or when discovery fails) the browser goes straight to the signed-out login page. On a
 * custom host it first revokes on the host (`revokeOnHost`), whose cookie end-session cannot clear.
 */
export async function signOut(config: ShellConfig, slug: string, deps: SignOutDeps): Promise<void> {
  const idToken = peekSession(deps.localStorage, slug)?.idToken;
  clearWorkspaceKeys(slug, deps.localStorage, deps.sessionStorage);
  await revokeOnHost(config, deps);
  const postLogout = `${deps.origin}${shellPaths.login(slug, { loggedOut: true })}`;
  let endSession: string | undefined;
  try {
    endSession = (await discover(config, slug, deps)).end_session_endpoint;
  } catch {
    endSession = undefined;
  }
  if (endSession === undefined) {
    deps.navigation.assign(postLogout);
    return;
  }
  submitEndSessionForm(deps.document, endSession, {
    ...(idToken === undefined ? {} : { id_token_hint: idToken }),
    client_id: config.clientId,
    post_logout_redirect_uri: postLogout,
    state: createRandomToken(),
  });
}
