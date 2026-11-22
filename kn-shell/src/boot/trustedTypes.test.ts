import { describe, expect, it, vi } from 'vitest';
import {
  DEFAULT_POLICY_RULES,
  type DefaultPolicyRules,
  isPassivePolicy,
  KNOWN_STYLE_HTML,
  registerDefaultPolicy,
  SRCDOC_SINK,
} from './trustedTypes.ts';

// The same cases as kn-sdk-web's `harness/trustedTypes.test.ts`: keep both lists equal.

/** kn-support's `kn-support.mail-body` frame CSP while remote images are blocked (spec p6/06 C16). */
const MAIL_CSP_BLOCKED =
  "default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'";
/** The same after Load images. */
const MAIL_CSP_IMAGES =
  "default-src 'none'; img-src data: https:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'";

function srcdoc(csp: string, body = '<p>hello</p><img src="https://tracker.example.test/x.gif">'): string {
  return [
    '<!doctype html><html><head>',
    `<meta http-equiv="Content-Security-Policy" content="${csp}">`,
    '<meta charset="utf-8">',
    '<meta name="referrer" content="no-referrer">',
    '<style>body{margin:0}</style>',
    `</head><body>${body}</body></html>`,
  ].join('');
}

const ACCEPTED_SRCDOC: readonly [string, string][] = [
  ['the mail body, images blocked', srcdoc(MAIL_CSP_BLOCKED)],
  ['the mail body, images loaded', srcdoc(MAIL_CSP_IMAGES)],
  ['default-src alone', srcdoc("default-src 'none'")],
  ['every listed directive', srcdoc("default-src 'none'; media-src data: https:; style-src data: 'unsafe-inline'")],
  ['hostile body after the CSP', srcdoc(MAIL_CSP_BLOCKED, '<script>alert(1)</script><iframe src="https://x.test">')],
];

const REFUSED_SRCDOC: readonly [string, string][] = [
  ['no CSP meta', '<!doctype html><html><head><meta charset="utf-8"></head><body></body></html>'],
  [
    'the CSP meta after another element',
    `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${MAIL_CSP_BLOCKED}"></head></html>`,
  ],
  ['upper-case doctype', srcdoc(MAIL_CSP_BLOCKED).replace('<!doctype html>', '<!DOCTYPE html>')],
  ['a leading space', ` ${srcdoc(MAIL_CSP_BLOCKED)}`],
  ['an attribute after content', srcdoc(MAIL_CSP_BLOCKED).replace(`${MAIL_CSP_BLOCKED}">`, `${MAIL_CSP_BLOCKED}" x>`)],
  [
    'no closing quote',
    `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="${MAIL_CSP_BLOCKED}`,
  ],
  ['script-src', srcdoc(`${MAIL_CSP_BLOCKED}; script-src 'none'`)],
  ['script-src-elem', srcdoc(`${MAIL_CSP_BLOCKED}; script-src-elem data:`)],
  ['frame-src', srcdoc(`${MAIL_CSP_BLOCKED}; frame-src https:`)],
  ['object-src', srcdoc(`${MAIL_CSP_BLOCKED}; object-src 'none'`)],
  ['child-src', srcdoc(`${MAIL_CSP_BLOCKED}; child-src 'none'`)],
  ['worker-src', srcdoc(`${MAIL_CSP_BLOCKED}; worker-src 'none'`)],
  ['connect-src', srcdoc(`${MAIL_CSP_BLOCKED}; connect-src https:`)],
  ['a host source', srcdoc("default-src 'none'; img-src https://images.example.test")],
  ["'unsafe-inline' on img-src", srcdoc("default-src 'none'; img-src 'unsafe-inline'")],
  ["'unsafe-eval'", srcdoc("default-src 'none'; style-src 'unsafe-eval'")],
  ['a nonce', srcdoc("default-src 'none'; style-src 'nonce-abc'")],
  ['a hash', srcdoc("default-src 'none'; style-src 'sha256-AAAA'")],
  ['no default-src', srcdoc("img-src data:; style-src 'unsafe-inline'")],
  ["default-src 'self'", srcdoc("default-src 'self'; img-src data:")],
  ["default-src 'none' data:", srcdoc("default-src 'none' data:")],
  ['a duplicate default-src', srcdoc("default-src 'none'; default-src *")],
  ['a duplicate directive', srcdoc("default-src 'none'; img-src data:; img-src data:")],
  ['an empty directive', srcdoc(`${MAIL_CSP_BLOCKED};`)],
  ['a directive without sources', srcdoc("default-src 'none'; img-src")],
  ['an upper-case directive name', srcdoc("DEFAULT-SRC 'none'")],
  ['a character reference', srcdoc('default-src &#39;none&#39;')],
  ['a no-break space before default-src', srcdoc(" default-src 'none'")],
];

describe('the Trusted Types default policy', () => {
  it('the default policy passes the listed styles and throws on anything else', () => {
    for (const style of KNOWN_STYLE_HTML) {
      expect(DEFAULT_POLICY_RULES.createHTML(style)).toBe(style);
    }
    expect(() => DEFAULT_POLICY_RULES.createHTML('<img src=x onerror=alert(1)>')).toThrow(TypeError);
    expect(() => DEFAULT_POLICY_RULES.createHTML(`${KNOWN_STYLE_HTML[0]} `)).toThrow(TypeError);
    expect(() => DEFAULT_POLICY_RULES.createScript('1')).toThrow(TypeError);
    expect(() => DEFAULT_POLICY_RULES.createScriptURL('/x.js')).toThrow(TypeError);
  });

  it.each(ACCEPTED_SRCDOC)('passes a no-script srcdoc document: %s', (_case, html) => {
    expect(DEFAULT_POLICY_RULES.createHTML(html, 'TrustedHTML', SRCDOC_SINK)).toBe(html);
  });

  it.each(REFUSED_SRCDOC)('refuses a srcdoc document with %s', (_case, html) => {
    expect(() => DEFAULT_POLICY_RULES.createHTML(html, 'TrustedHTML', SRCDOC_SINK)).toThrow(TypeError);
  });

  it('passes a no-script document only for an iframe srcdoc', () => {
    const html = srcdoc(MAIL_CSP_BLOCKED);
    for (const sink of ['Element innerHTML', 'Element outerHTML', 'Document write', 'DOMParser parseFromString']) {
      expect(() => DEFAULT_POLICY_RULES.createHTML(html, 'TrustedHTML', sink)).toThrow(TypeError);
    }
    expect(() => DEFAULT_POLICY_RULES.createHTML(html)).toThrow(TypeError);
  });

  it("reads kn-support's two frame policies as passive", () => {
    expect(isPassivePolicy(MAIL_CSP_BLOCKED)).toBe(true);
    expect(isPassivePolicy(MAIL_CSP_IMAGES)).toBe(true);
  });

  it('registers exactly one policy, named default', () => {
    const createPolicy = vi.fn((_name: string, _rules: DefaultPolicyRules) => ({}));
    registerDefaultPolicy({ createPolicy });
    expect(createPolicy).toHaveBeenCalledOnce();
    expect(createPolicy).toHaveBeenCalledWith('default', DEFAULT_POLICY_RULES);
  });

  it('does nothing in a browser without Trusted Types', () => {
    expect(() => registerDefaultPolicy(undefined)).not.toThrow();
  });
});
