/**
 * The gate run's secret inventory for this suite (kn-dev spec p3/16 C2). Not a test file.
 *
 * Every secret a case mints or reads back is registered here before it is sent or kept: the relay
 * logins' passwords (support/relay.ts), the bearer tokens the clients send (support/api.ts `call`),
 * the sign-in password and the tokens a browser context receives (support/browser.ts), every token
 * the CLI stores (support/cli.ts `registerStoredSecrets`) and every PAT a CLI case mints. The gate's
 * scan (acceptance/gate/scan-secrets.sh) then finds any of them in the run's retained output, as
 * for acceptance/automation.
 *
 * Outside a gate run (`KN_GATE_SECRETS` unset) registration does nothing. A registration that
 * fails throws and marks the inventory incomplete, so the run cannot pass unscanned.
 *
 * Framework-free: the gate's tooling tests import this file without this suite's node_modules.
 */
import { registerGeneratedSecret } from '../../support/credential-results';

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
