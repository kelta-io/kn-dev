// The shared vectors of rich-text.v1 (kn-dev spec ops/ui-portability R25, R26, R28–R30), which
// kn-core's kn-rich-text runs too: the TS mirror cannot drift from the server.
import { describe, expect, it } from 'vitest';
import vectors from './rich-text-vectors.json' with { type: 'json' };
import {
  canonicalize,
  documentOf,
  hrefIsValid,
  importHtml,
  isRichTextDocument,
  oneLine,
  type RichTextDocument,
  toText,
} from './richText.ts';

interface Case {
  readonly name: string;
  readonly [key: string]: unknown;
}

const section = (name: string): readonly Case[] => (vectors as unknown as Record<string, readonly Case[]>)[name] ?? [];

describe('richText mirror', () => {
  it('accepts every valid document and refuses every invalid one', () => {
    for (const { name, doc } of section('valid')) {
      expect(isRichTextDocument(doc), name).toBe(true);
    }
    for (const { name, doc } of section('invalid')) {
      expect(isRichTextDocument(doc), name).toBe(false);
    }
  });

  it('puts each input in its canonical form', () => {
    for (const { name, input, output } of section('canonical')) {
      const canonical = canonicalize(input as RichTextDocument);
      expect(canonical, name).toEqual(output);
      expect(canonicalize(canonical), `${name} (twice)`).toEqual(canonical);
    }
  });

  it('imports each HTML as its document', () => {
    for (const { name, html, doc } of section('import')) {
      expect(importHtml(html as string), name).toEqual(doc);
    }
  });

  it('gives each document its text', () => {
    for (const { name, doc, text } of section('text')) {
      expect(toText(doc as RichTextDocument), name).toBe(text);
    }
  });

  it('imports each round-trip HTML as its document', () => {
    for (const { name, html, doc } of section('roundTrip')) {
      expect(importHtml(html as string), name).toEqual(doc);
    }
  });

  it('bounds nesting and checks links', () => {
    expect(toText(importHtml(`${'<b>'.repeat(10_000)}x${'</b>'.repeat(10_000)}`))).toBe('x');
    expect(isRichTextDocument(importHtml(`${'<ul><li>'.repeat(2_000)}y`))).toBe(true);
    expect(hrefIsValid('https://example.com/')).toBe(true);
    expect(hrefIsValid('javascript:alert(1)')).toBe(false);
    expect(hrefIsValid('https://u@example.com/')).toBe(false);
  });

  it('reads a served value: a document, a legacy string, anything else', () => {
    const doc = importHtml('<p>a <b>b</b></p><p>c</p>');
    expect(documentOf(doc)).toEqual(doc);
    expect(documentOf('<p>a <b>b</b></p><p>c</p>')).toEqual(doc);
    expect(documentOf(JSON.stringify(doc))).toEqual(doc);
    expect(documentOf(3)).toEqual({ type: 'doc', version: 1, children: [] });
    expect(oneLine(doc)).toBe('a b c');
  });
});
