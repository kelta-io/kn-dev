import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createTranslate } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { MESSAGES } from '../../../src/i18n/messages.ts';
import { GRANT_HEADERS } from './blocks/config/AnalyticsGrants.tsx';
import { PUSH_CODES, pushCodeSegment } from './blocks/config/configGit.ts';
import { BORDER_PRESETS, SIDES } from './blocks/documents/grid.ts';
import { FONTS, FORMAT_STYLES, MARKS, OPERATORS } from './blocks/documents/model.ts';
import { NEW_KINDS } from './blocks/documents/NewTemplate.tsx';
import { DOCUMENT_PROFILE, EMAIL_PROFILE, FORM_PROFILE } from './blocks/documents/profiles.ts';
import { STATE_TYPES } from './blocks/flows/document.ts';
import { STEP_LOGGING } from './blocks/flows/model.ts';
import { BORDERS, FIELD_TYPES, MISSING, SET_SOURCES } from './blocks/form-templates/model.ts';
import { VARIABLE_TYPES } from './blocks/mail/mail.ts';
import { SANDBOX_CODES, codeSegment as sandboxCodeSegment } from './blocks/sandboxes/sandboxes.ts';
import { PARTS } from './core/connectorTest.tsx';
import { codeSegment, TEST_CODES } from './core/credentials.ts';
import { ACCEPT_AMR, REQUIRED } from './core/mfaRule.tsx';
import { SETUP_MESSAGES } from './i18n.ts';

const SRC = join(process.cwd(), 'mfe', 'setup', 'src');

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      return sourceFiles(path);
    }
    return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) && entry.name !== 'testing.tsx'
      ? [path]
      : [];
  });
}

const PROFILES = [DOCUMENT_PROFILE, FORM_PROFILE, EMAIL_PROFILE];

/** Keys built from a template: every value the code can pass. */
const TEMPLATE_KEYS: Readonly<Record<string, readonly string[]>> = {
  'core.analyticsGrants.': GRANT_HEADERS,
  'core.audit.': [
    'changedAt',
    'type',
    'record',
    'operation',
    'actor',
    'fields',
    'since',
    'until',
    'sinceExample',
    'untilExample',
  ],
  'core.wizard.composer.': ['note', 'task'],
  'core.wizard.template.': ['custom'],
  'core.quotas.': ['quota', 'used', 'limit', 'status', 'source', 'actions'],
  'core.quotas.state.': ['unlimited', 'unknown', 'within', 'at', 'over'],
  'core.connectorTest.part.': PARTS,
  'core.connectorTest.value.': ['passed', 'not-applicable', 'skipped'],
  'core.credentialTest.code.': TEST_CODES.map(codeSegment),
  'core.configGit.code.': PUSH_CODES.map(pushCodeSegment),
  'core.flows.type.': STATE_TYPES,
  'core.flows.name.': ['grammar', 'taken'],
  'core.flows.stepLogging.': STEP_LOGGING,
  'core.mfaRule.': REQUIRED,
  'core.mfaRule.amr.': ACCEPT_AMR,
  'setup.documents.': ['locale', 'timeZone'],
  'setup.documents.align.': ['start', 'center', 'end', 'justify'],
  'setup.documents.block.': PROFILES.flatMap((profile) => profile.blocks),
  'setup.documents.condition.': ['compare', 'all', 'any', 'not'],
  'setup.documents.firstPage.': ['header', 'footer'],
  'setup.documents.fontName.': FONTS,
  'setup.documents.format.': FORMAT_STYLES,
  'setup.documents.grid.border.': BORDER_PRESETS,
  'setup.documents.grid.padding.': SIDES,
  'setup.documents.grid.vertical.': ['top', 'middle', 'bottom'],
  'setup.documents.inline.': PROFILES.flatMap((profile) => profile.inlines),
  'setup.documents.length.': ['short', 'medium', 'long', 'full'],
  'setup.documents.margin.': ['top', 'right', 'bottom', 'left'],
  'setup.documents.mark.': MARKS,
  'setup.documents.newKind.': NEW_KINDS,
  'setup.documents.op.': OPERATORS,
  'setup.documents.source.': ['tenant', 'generator', 'field', 'fixed'],
  'setup.documents.warning.': ['missingGlyphs', 'cellOverflow', 'localeFallback'],
  'setup.forms.': ['min', 'max'],
  'setup.forms.border.': BORDERS,
  'setup.forms.name.': ['grammar', 'taken'],
  'setup.forms.source.': SET_SOURCES,
  'setup.forms.type.': FIELD_TYPES,
  'setup.forms.unfinished.': MISSING,
  'setup.mail.part.': ['html', 'text'],
  'setup.mail.type.': VARIABLE_TYPES,
  'setup.mail.width.': ['phone', 'desktop'],
  'setup.sandboxes.code.': SANDBOX_CODES.map(sandboxCodeSegment),
};

describe('setup messages', () => {
  it("every key the bundle uses has a message, its own or the shell's", () => {
    const used = new Set<string>();
    const patterns = [
      /\bt\(\s*'([^']+)'/g,
      /\bt\([^()]*?\?\s*'([^']+)'\s*:\s*'([^']+)'/g,
      /labelKey:\s*'([^']+)'/g,
      /'((?:core|shell)\.[A-Za-z]+\.error\.[A-Za-z]+)'/g,
    ];
    const prefixes = new Set<string>();
    for (const file of sourceFiles(SRC)) {
      const text = readFileSync(file, 'utf8');
      for (const pattern of patterns) {
        for (const match of text.matchAll(pattern)) {
          for (const key of match.slice(1)) {
            if (key !== undefined) {
              used.add(key);
            }
          }
        }
      }
      for (const match of text.matchAll(/\bt\(`([^`$]*)\$\{/g)) {
        if (match[1] !== undefined) {
          prefixes.add(match[1]);
        }
      }
    }
    expect([...prefixes].sort()).toEqual(Object.keys(TEMPLATE_KEYS).sort());
    for (const [prefix, values] of Object.entries(TEMPLATE_KEYS)) {
      for (const value of values) {
        used.add(`${prefix}${value}`);
      }
    }
    for (const list of PROFILES.flatMap((profile) => profile.lists)) used.add(list.label);
    expect(used.size).toBeGreaterThan(50);
    const missing = [...used].filter((key) => !Object.hasOwn(SETUP_MESSAGES, key) && !Object.hasOwn(MESSAGES, key));
    expect(missing).toEqual([]);
  });

  it("the bundle's keys are its own: none is also a shell message", () => {
    expect(Object.keys(SETUP_MESSAGES).filter((key) => Object.hasOwn(MESSAGES, key))).toEqual([]);
  });

  it('en.json is the canonical file: a flat map, sorted keys, two-space indent, a final newline', () => {
    const file = join(process.cwd(), 'mfe', 'setup', 'messages', 'en.json');
    const text = readFileSync(file, 'utf8');
    const parsed = JSON.parse(text) as Record<string, unknown>;
    const sorted = Object.fromEntries(
      Object.keys(parsed)
        .sort()
        .map((key) => [key, parsed[key]]),
    );
    expect(text).toBe(`${JSON.stringify(sorted, null, 2)}\n`);
    for (const [key, value] of Object.entries(parsed)) {
      if (typeof value !== 'string') {
        // A plural message: `one` and `other`, nothing else.
        expect([key, Object.keys(value as object).sort()]).toEqual([key, ['one', 'other']]);
      }
    }
    expect(SETUP_MESSAGES).toEqual(parsed);
  });

  it("the modules copy fits kn-core's ui-messages key (kn-dev spec p4/09 C1)", () => {
    // kn-core seeds these as `ui-messages` rows, whose key has no underscore: a server code such as
    // `TOO_LARGE` is mapped to a key in the block, never spliced into one.
    const keys = Object.keys(SETUP_MESSAGES).filter((key) => key.startsWith('setup.modules.'));
    expect(keys.length).toBeGreaterThan(100);
    expect(keys.filter((key) => !/^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9-]+)+$/.test(key))).toEqual([]);
    // Every modules key the code names, in a `t()` call or in a map of keys, has its message.
    const named = new Set<string>();
    for (const file of sourceFiles(SRC)) {
      for (const match of readFileSync(file, 'utf8').matchAll(/'(setup\.modules\.[A-Za-z0-9.-]+)'/g)) {
        named.add(match[1] as string);
      }
    }
    expect([...named].filter((key) => !Object.hasOwn(SETUP_MESSAGES, key))).toEqual([]);
  });

  it('plural forms use Intl.PluralRules', () => {
    const t = createTranslate(SETUP_MESSAGES, 'en');
    expect(t('core.resources.count', { count: 0 })).toBe('0 collections');
    expect(t('core.resources.count', { count: 1 })).toBe('1 collection');
    expect(t('core.resources.count', { count: 1200 })).toBe('1,200 collections');
  });
});
