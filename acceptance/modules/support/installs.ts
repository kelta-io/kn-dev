/**
 * Installs of the module fixture, for the cases that need a module the stack calls (spec p4/02 §6,
 * the cases marked †). Not a test file.
 *
 * Slice p4/03 owns the install API (`tenant-modules`, the install plan and consent, enable, disable,
 * uninstall), so its implementer fills in `installFixtureModule`, `setInstallEnabled` and
 * `uninstallModule` from slice 03's spec. Until then they throw, and every case that calls them
 * skips until p4/03 is built (`test.skip(!sliceBuilt('p4/03'), …)`). They never skip on their own.
 *
 * `verifyingModule` is p4/02's: a module that checks every call with the reference verifier
 * (./module-call.ts) and answers `401` on any failed check (M1–M12), or `200 {}` otherwise. The
 * fixture records every request, the refused ones included. `baseUrlOf` is the `aud` a module
 * served from a space expects.
 */
import type { APIRequestContext } from '@playwright/test';

import type { Client } from './api';
import type { FixtureHandler, FixtureResponse, FixtureSpace, ModuleFixture } from './module-fixture.mjs';
import { assertionOf, jwksUrl, moduleIssuer, verifyCall, type JsonWebKey } from './module-call';

/** What a principal's service profile is granted on one collection (slice 03's consent maps it). */
export interface ObjectGrant {
  readonly collection: string;
  readonly actions: readonly ('read' | 'create' | 'edit' | 'delete')[];
}

export interface InstallOptions {
  /** The fixture space the module is served from; its URL is the module's base URL. */
  readonly space: FixtureSpace;
  /** The object grants the admin consents to. `API_ACCESS` is always granted (spec p4/02 C15). */
  readonly grants: readonly ObjectGrant[];
  /** Answers every call the stack makes to the module (default: `200 {}`). */
  readonly onCall?: FixtureHandler;
}

export interface FixtureInstall {
  readonly installId: string;
  /** The install's `SERVICE` user (spec p4/02 C14). */
  readonly principalId: string;
  /** The fixture space the module is served from. */
  readonly space: FixtureSpace;
}

/** The module's base URL as the platform stores it, normalized (C9): the assertion's `aud`. */
export function baseUrlOf(space: FixtureSpace): string {
  return space.url('').replace(/\/+$/, '');
}

const NEEDS_P4_03 = 'slice p4/03 defines the install API: fill this helper from its spec';

/** Installs a module served from a new fixture space, by URL, with consent to `options.grants`. */
export async function installFixtureModule(
  _request: APIRequestContext,
  _client: Client,
  _fixture: ModuleFixture,
  _options: InstallOptions,
): Promise<FixtureInstall> {
  throw new Error(`installFixtureModule: ${NEEDS_P4_03}`);
}

/** Enables or disables an install, and waits until the API reports it. */
export async function setInstallEnabled(
  _request: APIRequestContext,
  _client: Client,
  _install: FixtureInstall,
  _enabled: boolean,
): Promise<void> {
  throw new Error(`setInstallEnabled: ${NEEDS_P4_03}`);
}

/** Uninstalls; any outcome is accepted (cleanup). */
export async function uninstallModule(
  _request: APIRequestContext,
  _client: Client,
  install: FixtureInstall | null,
): Promise<void> {
  if (install === null) return;
  throw new Error(`uninstallModule: ${NEEDS_P4_03}`);
}

/**
 * A module that runs M1–M12 on every call to `space`: `401` on a failed check, `200 {}` otherwise.
 * One instance per install: it keeps the `jti`s it admitted (M12) and refetches the JWKS on an
 * unknown `kid` (M3).
 */
export function verifyingModule(fixture: ModuleFixture, space: FixtureSpace): FixtureHandler {
  const seen = new Set<string>();
  let keys: JsonWebKey[] = [];
  async function refresh(): Promise<void> {
    const response = await fetch(jwksUrl());
    if (response.ok) {
      const body = (await response.json()) as { keys?: JsonWebKey[] };
      keys = Array.isArray(body.keys) ? body.keys : [];
    }
  }
  return async (call): Promise<FixtureResponse> => {
    if (assertionOf(call) === null) return { status: 401 };
    const context = () => ({ issuer: moduleIssuer(), audience: baseUrlOf(space), origin: fixture.origin, keys, seen });
    let verdict = verifyCall(call, context());
    if (!verdict.ok && verdict.check === 'M3') {
      await refresh();
      verdict = verifyCall(call, context());
    }
    return verdict.ok ? { status: 200, body: '{}', contentType: 'application/json' } : { status: 401 };
  };
}
