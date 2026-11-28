/**
 * The Trusted Types `default` policy the stories run under: the same rules as kn-shell's
 * `src/boot/trustedTypes.ts` (spec p1/11 → Security headers). `createHTML` passes exactly the
 * static style strings Radix assigns through `dangerouslySetInnerHTML`, and an iframe `srcdoc`
 * document that can run nothing ({@link isNoScriptSrcdoc}, kn-dev spec p6/06 C16); it throws on
 * anything else. `createScript` and `createScriptURL` always throw. A library upgrade that adds
 * an HTML sink fails the story check. Keep this file equal to kn-shell's below this comment
 * (`trustedTypes.test.ts` beside each runs the same cases).
 */
export const KNOWN_STYLE_HTML: readonly string[] = [
  // radix-ui Select (SelectViewport)
  '[data-radix-select-viewport]{scrollbar-width:none;-ms-overflow-style:none;-webkit-overflow-scrolling:touch;}[data-radix-select-viewport]::-webkit-scrollbar{display:none}',
  // radix-ui ScrollArea (ScrollAreaViewport)
  '[data-radix-scroll-area-viewport]{scrollbar-width:none;-ms-overflow-style:none;-webkit-overflow-scrolling:touch;}[data-radix-scroll-area-viewport]::-webkit-scrollbar{display:none}',
];

/**
 * The one sink a whole document may reach: an iframe's `srcdoc`, the way a block shows untrusted
 * HTML (an inbound mail, say). A `blob:` or `data:` frame is no option: the shell's `frame-src`
 * is `'none'` (kn-dev spec p4/16 C13), and a `srcdoc` frame is the page's own document.
 */
export const SRCDOC_SINK = 'HTMLIFrameElement srcdoc';

/** What a `srcdoc` document begins with, exactly: its CSP meta is the first element of its head. */
export const SRCDOC_PREFIX = '<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="';

const PASSIVE_SOURCES: readonly string[] = ["'none'", 'data:', 'https:'];

/** The directives a `srcdoc` document's CSP may carry beside `default-src 'none'`, each with its sources. */
const SRCDOC_DIRECTIVES: ReadonlyMap<string, readonly string[]> = new Map([
  ['img-src', PASSIVE_SOURCES],
  ['style-src', [...PASSIVE_SOURCES, "'unsafe-inline'"]],
  ['font-src', PASSIVE_SOURCES],
  ['media-src', PASSIVE_SOURCES],
  ['form-action', PASSIVE_SOURCES],
  ['base-uri', PASSIVE_SOURCES],
]);

/** CSP's whitespace is ASCII only: `String.prototype.trim` would also drop a U+00A0 the browser keeps. */
const ASCII_WHITESPACE = /[\t\n\f\r ]+/;
const ASCII_WHITESPACE_EDGES = /^[\t\n\f\r ]+|[\t\n\f\r ]+$/g;

/**
 * Whether `policy` (a meta CSP's `content`) can neither run nor embed anything: `;`-separated
 * directives, none empty or repeated; `default-src` present and exactly `'none'`, so every
 * `script-*`, `object-src`, `frame-src`, `child-src`, `worker-src` and `connect-src` falls back to
 * it; every other directive one of `img-src`, `style-src`, `font-src`, `media-src`, `form-action`
 * and `base-uri`, with at least one source, each `'none'`, `data:` or `https:` (and
 * `'unsafe-inline'` for `style-src` only). Names and sources match exactly, in lower case, so a
 * host, a nonce, a hash, `'unsafe-eval'` or a character reference refuses.
 */
export function isPassivePolicy(policy: string): boolean {
  const seen = new Set<string>();
  for (const directive of policy.split(';')) {
    const [name, ...sources] = directive.replace(ASCII_WHITESPACE_EDGES, '').split(ASCII_WHITESPACE);
    if (name === undefined || name === '' || seen.has(name)) {
      return false;
    }
    seen.add(name);
    if (name === 'default-src') {
      if (sources.length !== 1 || sources[0] !== "'none'") {
        return false;
      }
      continue;
    }
    const allowed = SRCDOC_DIRECTIVES.get(name);
    if (allowed === undefined || sources.length === 0 || !sources.every((source) => allowed.includes(source))) {
      return false;
    }
  }
  return seen.has('default-src');
}

/**
 * Whether `input`, bound for `sink`, is an iframe `srcdoc` document that runs no script and embeds
 * no frame: it begins with {@link SRCDOC_PREFIX}, and its CSP (the `content` value up to the first
 * `"`, which `">` follows) is {@link isPassivePolicy passive}. Such a document runs no script even
 * without a sandbox: its own CSP forbids it, and a `srcdoc` frame inherits the shell's CSP too.
 * The sandbox the caller sets on the frame is a second layer. The rule names no module (rule 0),
 * so any module or first-party block can show untrusted HTML this way.
 */
export function isNoScriptSrcdoc(input: string, sink: string | undefined): boolean {
  if (sink !== SRCDOC_SINK || !input.startsWith(SRCDOC_PREFIX)) {
    return false;
  }
  const end = input.indexOf('"', SRCDOC_PREFIX.length);
  if (end < 0 || input.slice(end, end + 2) !== '">') {
    return false;
  }
  return isPassivePolicy(input.slice(SRCDOC_PREFIX.length, end));
}

/** The browser calls a `default` policy's `createHTML` with the value, `'TrustedHTML'` and the sink's name. */
export interface DefaultPolicyRules {
  createHTML: (input: string, type?: string, sink?: string) => string;
  createScript: (input: string) => string;
  createScriptURL: (input: string) => string;
}

interface TrustedTypePolicyFactoryLike {
  createPolicy(name: string, rules: DefaultPolicyRules): unknown;
}

export const DEFAULT_POLICY_RULES: DefaultPolicyRules = {
  createHTML: (input, _type, sink) => {
    if (KNOWN_STYLE_HTML.includes(input) || isNoScriptSrcdoc(input, sink)) {
      return input;
    }
    throw new TypeError('Trusted Types: this HTML is neither a known static style nor a no-script srcdoc document');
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
