/**
 * CSP helpers for the specs in ../tests (spec p1/11 Security headers and CSP; spec p2/09a The CSP
 * hash). Not a test file.
 */
import { createHash } from 'node:crypto';
import type { Page } from '@playwright/test';
import { sliceBuilt } from './slices';

/** Collects CSP violations (the event and the console) from the next navigation on. */
export async function watchCsp(page: Page): Promise<() => Promise<string[]>> {
  await page.addInitScript(() => {
    const seen: string[] = [];
    (window as unknown as { accP111Violations: string[] }).accP111Violations = seen;
    document.addEventListener('securitypolicyviolation', (event) => {
      seen.push(`${event.violatedDirective} ${event.blockedURI}`);
    });
  });
  const fromConsole: string[] = [];
  page.on('console', (message) => {
    if (/Content Security Policy|Trusted Type/i.test(message.text())) {
      fromConsole.push(message.text());
    }
  });
  return async () => {
    const fromPage = await page
      .evaluate(() => (window as unknown as { accP111Violations?: string[] }).accP111Violations ?? [])
      .catch(() => [] as string[]);
    return [...fromPage, ...fromConsole];
  };
}

/** The directive `name` of a CSP header, split into its sources. */
export function directive(csp: string, name: string): string[] {
  const found = csp
    .split(';')
    .map((part) => part.trim().split(/\s+/))
    .find((parts) => parts[0] === name);
  return found === undefined ? [] : found.slice(1);
}

/** One `<script>` element of an HTML document without a `src` attribute. */
export interface InlineScript {
  /** The `type` attribute, or null without one. */
  readonly type: string | null;
  /** The element's text, exactly as in the document (what a CSP hash covers). */
  readonly text: string;
  /** Where the element starts in the document. */
  readonly index: number;
}

const SCRIPT = /<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi;

function typeOf(attributes: string): string | null {
  const match = /\btype\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(attributes);
  return match === null ? null : (match[1] ?? match[2] ?? match[3] ?? '').trim().toLowerCase();
}

/** Every inline script of `html`, in document order. */
export function inlineScripts(html: string): InlineScript[] {
  return [...html.matchAll(SCRIPT)]
    .filter((match) => !/\bsrc\s*=/i.test(match[1] ?? ''))
    .map((match) => ({ type: typeOf(match[1] ?? ''), text: match[2] ?? '', index: match.index ?? 0 }));
}

/** Where the first `<script type="module" src=…>` starts, or -1. */
export function firstModuleScript(html: string): number {
  const match = [...html.matchAll(SCRIPT)].find((m) => /\bsrc\s*=/i.test(m[1] ?? '') && typeOf(m[1] ?? '') === 'module');
  return match === undefined ? -1 : (match.index ?? -1);
}

/** The CSP hash source of an inline script's text: `'sha256-<base64>'`. */
export function cspHash(text: string): string {
  return `'sha256-${createHash('sha256').update(text, 'utf8').digest('base64')}'`;
}

/**
 * The sources of a shell page's `script-src`: `'self'`, from p2/16 the narrow
 * `'wasm-unsafe-eval'` the same-origin formula engine needs (kn-edge docs/operations.md), then
 * the hash of each inline script the shell sent.
 */
export function shellScriptSrc(hashes: readonly string[]): string[] {
  return ["'self'", ...(sliceBuilt('p2/16') ? ["'wasm-unsafe-eval'"] : []), ...hashes];
}
