import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createTranslate, type PluralMessage, THEME_MODES } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { LOGIN_ERROR_CODES, loginErrorMessageKey } from '../auth/login.ts';
import type { BootErrorReason } from '../boot/machine.ts';
import { MESSAGES, shellMessages } from './messages.ts';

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
  'core.wizard.template.': ['custom'],
};

describe('i18n/messages', () => {
  it('every key used has an English message', () => {
    const used = keysUsed();
    expect(used.size).toBeGreaterThan(100);
    for (const [prefix, values] of Object.entries(TEMPLATE_KEYS)) {
      for (const value of values) {
        used.add(`${prefix}${value}`);
      }
    }
    for (const code of LOGIN_ERROR_CODES) {
      used.add(loginErrorMessageKey(code));
    }
    const missing = [...used].filter((key) => !Object.hasOwn(MESSAGES, key)).sort();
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
    const t = createTranslate(MESSAGES, 'en');
    expect(t('core.resources.count', { count: 0 })).toBe('0 collections');
    expect(t('core.resources.count', { count: 1 })).toBe('1 collection');
    expect(t('core.resources.count', { count: 2 })).toBe('2 collections');
    expect(t('core.resources.count', { count: 1200 })).toBe('1,200 collections');
    // Every plural message names only categories the locale's rules produce, and has `other`.
    const categories = new Intl.PluralRules('en').resolvedOptions().pluralCategories;
    for (const message of Object.values(shellMessages)) {
      if (typeof message !== 'string') {
        const plural: PluralMessage = message;
        expect(plural.other).toBeTypeOf('string');
        for (const rule of Object.keys(plural)) {
          expect(categories).toContain(rule);
        }
      }
    }
  });

  it('a later source wins on a shared key', () => {
    expect(MESSAGES['auth.signIn']).toBe('Sign in');
    expect(MESSAGES['shell.denied.title']).toBe('Access Denied');
  });
});
