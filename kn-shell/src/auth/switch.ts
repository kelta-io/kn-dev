// The assignment switch (kn-dev spec p9/02 C16, R19–R21): the refresh grant with one extension
// parameter, `org_assignment`, sent under the refresh Web Lock like every refresh. kn-identity
// rebinds this grant to the target and revokes its old access tokens. The shell stores the answer
// (`writeSession`), tells the token change feed (the realtime socket) and the other tabs, then
// boots again, so `/api/me` and the manifest are the new assignment's.

import type { ShellConfig } from '../boot/config.ts';
import { shellPaths } from '../boot/tenant.ts';
import { tenantIssuer } from './issuer.ts';
import { assignmentSwitchKey, writeKey } from './keys.ts';
import { type SignInDeps, selectAssignment } from './login.ts';
import type { IssuerCallError } from './oidc.ts';
import { type RefreshDeps, refreshGrant, refreshLockName, storeTokens } from './refresh.ts';
import { endSessionAndSignIn, type SessionDeps } from './session.ts';
import { canRefresh, readSession } from './storage.ts';
import type { TokenChangeFeed } from './tokenChanges.ts';

/** The extension parameter of the refresh grant that names the target assignment (R19). */
export const ORG_ASSIGNMENT_PARAMETER = 'org_assignment';

export type SwitchOutcome =
  /** The new access token is stored; the page is booting again. */
  | { kind: 'switched' }
  /**
   * The target needs a stronger sign-in (`insufficient_user_authentication`, R20), or the session
   * has no live refresh: the shell re-authorizes with `prompt=select_account`.
   */
  | { kind: 'select' }
  /** `invalid_target`: not a live assignment of the user. Nothing changed (R20). */
  | { kind: 'invalid-target' }
  /** 401, `invalid_grant` or no session: the session is ended and sign-in starts. */
  | { kind: 'ended' }
  /** Anything else: nothing changed; the caller shows an error. */
  | { kind: 'failed'; error: IssuerCallError | null };

/**
 * The switch's token request, under the refresh lock: it re-reads the session inside the lock and
 * stores the answer there, so a concurrent refresh in another tab never interleaves with it.
 */
export function switchGrant(
  config: ShellConfig,
  slug: string,
  assignmentId: string,
  deps: RefreshDeps,
): Promise<SwitchOutcome> {
  return deps.locks.request(refreshLockName(slug), async (): Promise<SwitchOutcome> => {
    const issuer = tenantIssuer(config.issuerBase, slug);
    const session = readSession(deps.localStorage, slug, issuer);
    if (session === null) {
      return { kind: 'ended' };
    }
    if (!canRefresh(session, deps.now())) {
      // A grant without a refresh cannot switch (R19): its client re-authorizes.
      return { kind: 'select' };
    }
    const answer = await refreshGrant(
      config,
      slug,
      new URLSearchParams({ [ORG_ASSIGNMENT_PARAMETER]: assignmentId }),
      deps,
    );
    switch (answer.kind) {
      case 'tokens':
        storeTokens(deps, slug, issuer, answer.tokens, session.idToken);
        return { kind: 'switched' };
      case 'ended':
        return { kind: 'ended' };
      case 'refused':
        if (answer.code === 'insufficient_user_authentication') {
          return { kind: 'select' };
        }
        if (answer.code === 'invalid_target') {
          return { kind: 'invalid-target' };
        }
        return { kind: 'failed', error: answer.error };
      case 'failed':
        return { kind: 'failed', error: answer.error };
    }
  });
}

export interface SwitchDeps extends SessionDeps, SignInDeps {
  /** This tab's access-token change feed (spec p2/02 S4). */
  readonly tokenChanges: Pick<TokenChangeFeed, 'notify'>;
}

/**
 * Switches this sign-in to `assignmentId` (C16). A switch stores the new tokens, notifies the
 * token change feed, tells the other tabs (`assignmentSwitchKey`), and reboots at the app's root:
 * the page the user was on belongs to the old assignment. A step-up re-authorizes with
 * `prompt=select_account`; an ended session goes to sign-in. `invalid-target` and `failed` change
 * nothing: the caller shows an error.
 */
export async function switchAssignment(
  config: ShellConfig,
  slug: string,
  assignmentId: string,
  deps: SwitchDeps,
): Promise<SwitchOutcome> {
  const outcome = await switchGrant(config, slug, assignmentId, deps);
  switch (outcome.kind) {
    case 'switched':
      deps.tokenChanges.notify();
      writeKey(deps.localStorage, assignmentSwitchKey(slug), String(deps.now()));
      deps.navigation.assign(shellPaths.app(slug));
      return outcome;
    case 'select': {
      const started = await selectAssignment(config, slug, deps.currentPath(), deps);
      return started.kind === 'failed'
        ? { kind: 'failed', error: started.error }
        : started.kind === 'refused'
          ? { kind: 'failed', error: null }
          : outcome;
    }
    case 'ended':
      endSessionAndSignIn(slug, deps);
      return outcome;
    default:
      return outcome;
  }
}
