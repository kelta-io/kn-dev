/** The terminal page of a fresh federated sign-in. */
interface RefusedFederation {
  readonly callback: { readonly status: number; readonly headers: Readonly<Record<string, string>> };
}

/** P2/11's failure floor can answer the unavailable page while the sign-in audit write finishes.
 * To observe a specific terminal refusal notice, begin a new authorization and IdP flow only after
 * that explicit 503 response. Verify the security invariants of every attempt before continuing.
 * The caller retains all final notice and audit assertions; the consumed callback is never replayed.
 */
export async function observeFederatedRefusal<T extends RefusedFederation>(
  freshSignIn: () => Promise<T>,
  verifyRefusal: (run: T) => Promise<void>,
): Promise<T> {
  for (let repeat = 0; ; repeat += 1) {
    const run = await freshSignIn();
    await verifyRefusal(run);
    if (repeat >= 2 || run.callback.status !== 503 || run.callback.headers['retry-after'] !== '1') return run;
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
}
