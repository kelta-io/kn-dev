import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createTranslate, type PluralMessage, THEME_MODES } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { API_TOKEN_MESSAGES } from '../account/ApiTokens.tsx';
import { APP_CONSENT_MESSAGES } from '../account/AppConsents.tsx';
import { DEVICE_SESSION_MESSAGES } from '../account/DeviceSessions.tsx';
import { MCP_ADDRESSES } from '../account/useWith.ts';
import { APPROVAL_COPY_KEYS } from '../approvals/kinds.ts';
import { LOGIN_ERROR_CODES, loginErrorMessageKey } from '../auth/login.ts';
import type { BootErrorReason } from '../boot/machine.ts';
import { BULK_JOB_COPY_KEYS } from '../bulkJobs/actions.ts';
import { DENSITIES } from '../theme/apply.ts';
import { createMessageCatalog, MESSAGES, messageResolver, shellMessages } from './messages.ts';

// Vitest runs from the package root.
const SRC = join(process.cwd(), 'src');

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      return entry.name === 'testing' ? [] : sourceFiles(path);
    }
    return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
  });
}

/** Message keys spelled in app code: `t('…')`, both arms of `t(c ? '…' : '…')`, `labelKey`, and error keys. */
function keysUsed(): Set<string> {
  const keys = new Set<string>();
  const patterns = [
    /\bt\(\s*'([^']+)'/g,
    /\bt\([^()]*?\?\s*'([^']+)'\s*:\s*'([^']+)'/g,
    /labelKey:\s*'([^']+)'/g,
    /'((?:core|shell)\.[A-Za-z]+\.error\.[A-Za-z]+)'/g,
  ];
  for (const file of sourceFiles(SRC)) {
    const text = readFileSync(file, 'utf8');
    for (const pattern of patterns) {
      for (const match of text.matchAll(pattern)) {
        for (const key of match.slice(1)) {
          if (key !== undefined) {
            keys.add(key);
          }
        }
      }
    }
  }
  return keys;
}

/** Keys built from a template: every value the code can pass. */
const TEMPLATE_KEYS: Readonly<Record<string, readonly string[]>> = {
  'shell.palette.source.': ['pages', 'menu', 'favorites'],
  'boot.error.': [
    'config',
    'insecure',
    'network',
    'busy',
    'csp',
    'unauthorized-before-session',
    'unexpected',
  ] satisfies BootErrorReason[],
  'shell.notFound.': ['page', 'record', 'collection'],
  'shell.password.': ['currentPassword', 'newPassword', 'confirmPassword'],
  'shell.theme.': THEME_MODES,
  'shell.density.': DENSITIES,
  'shell.apiTokens.useWithAddress.': MCP_ADDRESSES.map((address) => address.id),
};

describe('i18n/messages', () => {
  it('every key used has an English message', () => {
    const used = keysUsed();
    expect(used.size).toBeGreaterThan(60);
    for (const [prefix, values] of Object.entries(TEMPLATE_KEYS)) {
      for (const value of values) {
        used.add(`${prefix}${value}`);
      }
    }
    for (const code of LOGIN_ERROR_CODES) {
      used.add(loginErrorMessageKey(code));
    }
    // The lazy pages' own catalogs join the app's when the page renders. The approval actions' copy
    // is data only: kn-core seeds it as `ui-messages` of area `app` (kn-dev spec p3/12 C12).
    const known = {
      ...MESSAGES,
      ...API_TOKEN_MESSAGES,
      ...APP_CONSENT_MESSAGES,
      ...DEVICE_SESSION_MESSAGES,
      ...Object.fromEntries(APPROVAL_COPY_KEYS.map((key) => [key, key])),
      ...Object.fromEntries(BULK_JOB_COPY_KEYS.map((key) => [key, key])),
    };
    const missing = [...used].filter((key) => !Object.hasOwn(known, key)).sort();
    expect(missing).toEqual([]);
  });

  it('every template prefix the code builds is listed here', () => {
    const prefixes = new Set<string>();
    for (const file of sourceFiles(SRC)) {
      for (const match of readFileSync(file, 'utf8').matchAll(/\bt\(`([^`$]*)\$\{/g)) {
        if (match[1] !== undefined) {
          prefixes.add(match[1]);
        }
      }
    }
    expect([...prefixes].sort()).toEqual(Object.keys(TEMPLATE_KEYS).sort());
  });

  it('plural forms use Intl.PluralRules', () => {
    const t = createTranslate({ ...MESSAGES, 'test.count': { one: '{count} thing', other: '{count} things' } }, 'en');
    expect(t('test.count', { count: 0 })).toBe('0 things');
    expect(t('test.count', { count: 1 })).toBe('1 thing');
    expect(t('test.count', { count: 1200 })).toBe('1,200 things');
    // Every plural message names only categories the locale's rules produce, and has `other`.
    const categories = new Intl.PluralRules('en').resolvedOptions().pluralCategories;
    for (const message of [...Object.values(shellMessages), ...Object.values(API_TOKEN_MESSAGES)]) {
      if (typeof message !== 'string') {
        const plural: PluralMessage = message;
        expect(plural.other).toBeTypeOf('string');
        for (const rule of Object.keys(plural)) {
          expect(categories).toContain(rule);
        }
      }
    }
  });

  it("a bundle's messages join the catalog; a key already there keeps its message", () => {
    const catalog = createMessageCatalog({ 'a.one': 'One' });
    const t = createTranslate(catalog.messages, 'en');
    expect(t('a.one')).toBe('One');
    catalog.add({ 'a.one': 'Changed', 'b.two': 'Two' });
    // Read at each call: a key added after the translate was made is found.
    expect(t('b.two')).toBe('Two');
    expect(t('a.one')).toBe('One');
  });

  it('replace overwrites, so a data catalog wins over bundle defaults (kn-dev spec p2/41)', () => {
    const catalog = createMessageCatalog({ 'a.one': 'One' });
    const t = createTranslate(catalog.messages, 'en');
    catalog.replace({ 'a.one': 'Data', 'b.two': { one: '{count} item', other: '{count} items' } });
    catalog.add({ 'a.one': 'Bundle default' });
    expect(t('a.one')).toBe('Data');
    expect(t('b.two', { count: 2 })).toBe('2 items');
  });

  it('a view resolves $message from the catalog; a missing key is undefined, never HTML', () => {
    const catalog = createMessageCatalog({ 'a.hello': 'Hello {name}, {missing}' });
    const resolve = messageResolver(catalog.messages);
    expect(resolve('a.hello', { name: '<b>Ada</b>' })).toBe('Hello <b>Ada</b>, {missing}');
    expect(resolve('a.absent', {})).toBeUndefined();
    catalog.replace({ 'a.absent': 'Now here' });
    expect(resolve('a.absent', {})).toBe('Now here');
  });

  it('a later source wins on a shared key', () => {
    expect(MESSAGES['auth.signIn']).toBe('Sign in');
    expect(MESSAGES['shell.denied.title']).toBe('Access Denied');
  });
});
