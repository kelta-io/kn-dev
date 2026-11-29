/**
 * The documents that cross the core's boundary (kn-protocol `ui/core-input.v1`,
 * `ui/core-effect.v1`, `ui/render-patch.v1`), as the driver reads them. They cross as JSON text
 * (kn-dev spec p2/46 R20); the driver only routes them, so these types name what it routes on.
 */

/** A `core-input.v1` document. */
export type CoreInput = { readonly kind: string } & Readonly<Record<string, unknown>>;

/** A `render-patch.v1` document. */
export type RenderPatch = { readonly session: string } & Readonly<Record<string, unknown>>;

/** An `http` effect: a workspace-relative path the host sends with its own origin and credentials. */
export interface HttpEffect {
  readonly kind: 'http';
  readonly id: string;
  readonly method: string;
  readonly path: string;
  readonly query: readonly (readonly [string, string])[];
  readonly headers: Readonly<Record<string, string>>;
  readonly body?: unknown;
  readonly timeoutMs: number;
}

/** A `core-effect.v1` document. */
export type CoreEffect =
  | HttpEffect
  | { readonly kind: 'cancel'; readonly id: string }
  | { readonly kind: 'timer'; readonly id: string; readonly afterMs: number }
  | { readonly kind: 'confirm'; readonly id: string; readonly prompt: unknown }
  | {
      readonly kind: 'navigate';
      readonly route: string;
      readonly params: Readonly<Record<string, string>>;
      readonly replace: boolean;
    }
  | { readonly kind: 'openExternal'; readonly url: string; readonly newTab: boolean; readonly replace: boolean }
  | { readonly kind: 'toast'; readonly severity: string; readonly text: string }
  | { readonly kind: 'realtime.send'; readonly frame: unknown }
  | { readonly kind: 'signedOut' }
  | ({ readonly kind: string } & Readonly<Record<string, unknown>>);

/** What one `handle` answers. */
export interface CoreOutput {
  readonly patches: readonly RenderPatch[];
  readonly effects: readonly CoreEffect[];
}

/** An answer's `result` (`core-input.v1` `$defs/answer`). */
export type AnswerResult =
  | { readonly status: number; readonly headers: Readonly<Record<string, string>>; readonly body?: unknown }
  | { readonly failure: 'network' | 'timeout' | 'cancelled' }
  | { readonly fired: true }
  | { readonly confirmed: boolean };
