// The editors' profiles are the contract's (kn-dev spec p8/45 R25, R26 → Test map).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { newBlock, newInline } from './model.ts';
import { DOCUMENT_PROFILE, EMAIL_PROFILE, FORM_PROFILE, mayStand } from './profiles.ts';

interface Contract {
  readonly blocks: readonly string[];
  readonly inlines: readonly string[];
  readonly drop: Readonly<Record<string, readonly string[]>>;
  readonly narrow?: { readonly headingBlock?: { readonly level?: { readonly maximum?: number } } };
  readonly ownBlocks: Readonly<Record<string, unknown>>;
  readonly ownInlines: Readonly<Record<string, unknown>>;
}

const DIRECTORY = resolve(import.meta.dirname, '../../../../../../kn-protocol/schemas/documents');
const read = (name: string) => JSON.parse(readFileSync(resolve(DIRECTORY, name), 'utf8'));
const contract: Readonly<Record<string, Contract>> = read('profiles.json').profiles;
const typeOf = (definition: string) => definition.replace(/Block$/, '');
const sorted = (names: readonly string[]) => [...names].sort();

describe('the profiles of the block canvas', () => {
  it.each([FORM_PROFILE, EMAIL_PROFILE])('$name takes what its contract takes', (profile) => {
    const of = contract[profile.name];
    if (of === undefined) throw new Error('no such profile');
    expect(sorted(profile.blocks)).toEqual(sorted([...of.blocks.map(typeOf), ...Object.keys(of.ownBlocks)]));
    expect(sorted(profile.inlines)).toEqual(sorted([...of.inlines, ...Object.keys(of.ownInlines)]));
    expect(profile.drop).toEqual(Object.fromEntries(Object.entries(of.drop).map(([name, of]) => [typeOf(name), of])));
    expect(Math.max(...profile.headingLevels)).toBe(of.narrow?.headingBlock?.level?.maximum ?? 3);
  });

  it('a document takes every block and inline there is', () => {
    const { $defs } = read('document-template.v1.schema.json');
    const names = (union: { readonly oneOf: readonly { readonly $ref: string }[] }) =>
      union.oneOf.map((entry) => typeOf(entry.$ref.replace('#/$defs/', '')));
    expect(sorted(DOCUMENT_PROFILE.blocks)).toEqual(sorted(names($defs.block)));
    expect(sorted(DOCUMENT_PROFILE.inlines)).toEqual(sorted(names($defs.inline)));
  });

  it('starts each of its own in its own shape', () => {
    expect(newBlock('image', EMAIL_PROFILE)).toEqual({ type: 'image', src: '', alt: '' });
    expect(newBlock('image', FORM_PROFILE)).toEqual({ type: 'image', asset: '' });
    expect(newBlock('answer', FORM_PROFILE)).toMatchObject({ type: 'answer', field: '' });
    expect(newInline('statement', FORM_PROFILE)).toEqual({ type: 'statement' });
  });

  it('keeps answer boxes out of a header and a footer', () => {
    expect(mayStand(FORM_PROFILE, 'answer', ['layout', 'header'])).toBe(false);
    expect(mayStand(FORM_PROFILE, 'paragraph', ['layout', 'header'])).toBe(true);
    expect(mayStand(FORM_PROFILE, 'answer', ['layout', 'body', 1, 'rows', 0, 'cells', 0, 'blocks'])).toBe(true);
  });
});
