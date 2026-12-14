/**
 * The gate run's secret inventory for this suite (kn-dev spec p9/14 C8, R8). Not a test file.
 *
 * Every secret a case makes or reads back is registered here before it is sent or kept. Most are
 * registered by the shared credential capture (`acceptance/support/credential-results.ts`), which
 * every call of this suite goes through: access, refresh and ID tokens, claim links and their
 * passwords (`generatedPassword`), sign-in codes, PATs minted at `/api/me/tokens` and
 * `/api/admin/users/{id}/tokens`. This file covers the rest: Keycloak client secrets
 * (support/node-identity.ts), kn-files' signed upload and download links (support/async.ts), the
 * delegated and module tokens the module fixture receives (support/module-node.ts,
 * support/billing-node.ts). The gate's scan (acceptance/gate/scan-secrets.sh) then finds any of
 * them in the run's retained output.
 *
 * Outside a gate run (`KN_GATE_SECRETS` unset) registration does nothing. A registration that
 * fails throws and marks the inventory incomplete, so the run cannot pass unscanned.
 *
 * Framework-free: the gate's tooling tests import this file without this suite's node_modules.
 */
import { registerGeneratedSecret } from '../../support/credential-results.ts';

/** The values this worker registered: each is written once, with its encoded forms. */
const registered = new Set<string>();

/**
 * Registers `secret` and the forms a report may hold it in (URL-, form- and JSON-encoded) with the
 * run's inventory; returns it, so a helper can register a value as it makes it.
 */
export function registerSecret(secret: string): string {
  if (!registered.has(secret)) {
    registerGeneratedSecret(secret);
    registered.add(secret);
  }
  return secret;
}
