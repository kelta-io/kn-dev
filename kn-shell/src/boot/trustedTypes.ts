/**
 * The Trusted Types `default` policy (spec p1/11 → Security headers; the `shell` CSP carries
 * `require-trusted-types-for 'script'; trusted-types default`). `createHTML` passes exactly the
 * static style strings the chosen libraries assign through an HTML sink and throws on anything
 * else; `createScript` and `createScriptURL` always throw. kn-sdk-web's story harness runs the
 * same list (`harness/trustedTypes.ts`): change both in the same release.
 */
export const KNOWN_STYLE_HTML: readonly string[] = [
  // radix-ui Select (SelectViewport)
  '[data-radix-select-viewport]{scrollbar-width:none;-ms-overflow-style:none;-webkit-overflow-scrolling:touch;}[data-radix-select-viewport]::-webkit-scrollbar{display:none}',
  // radix-ui ScrollArea (ScrollAreaViewport)
  '[data-radix-scroll-area-viewport]{scrollbar-width:none;-ms-overflow-style:none;-webkit-overflow-scrolling:touch;}[data-radix-scroll-area-viewport]::-webkit-scrollbar{display:none}',
];

export interface DefaultPolicyRules {
  createHTML: (input: string) => string;
  createScript: (input: string) => string;
  createScriptURL: (input: string) => string;
}

interface TrustedTypePolicyFactoryLike {
  createPolicy(name: string, rules: DefaultPolicyRules): unknown;
}

export const DEFAULT_POLICY_RULES: DefaultPolicyRules = {
  createHTML: (input) => {
    if (KNOWN_STYLE_HTML.includes(input)) {
      return input;
    }
    throw new TypeError('Trusted Types: this HTML is not on the list of known static styles');
  },
  createScript: () => {
    throw new TypeError('Trusted Types: scripts are never created from strings');
  },
  createScriptURL: () => {
    throw new TypeError('Trusted Types: script URLs are never created from strings');
  },
};

/** Registers the `default` policy; a browser without Trusted Types needs none. */
export function registerDefaultPolicy(
  factory: TrustedTypePolicyFactoryLike | undefined = (globalThis as { trustedTypes?: TrustedTypePolicyFactoryLike })
    .trustedTypes,
): void {
  factory?.createPolicy('default', DEFAULT_POLICY_RULES);
}
