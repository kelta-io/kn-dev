import { describe, expect, it } from 'vitest';
import { fileNameOf } from './disposition.ts';

describe('fileNameOf', () => {
  it('prefers filename* over filename', () => {
    expect(fileNameOf(`attachment; filename="Invoice_.pdf"; filename*=UTF-8''Invoice%20%C3%A9.pdf`)).toBe(
      'Invoice é.pdf',
    );
  });

  it('reads a quoted filename with escapes, and a token', () => {
    expect(fileNameOf('attachment; filename="a \\"b\\".pdf"')).toBe('a "b".pdf');
    expect(fileNameOf('attachment; filename=plain.pdf')).toBe('plain.pdf');
  });

  it('falls back to filename when filename* is malformed', () => {
    expect(fileNameOf(`attachment; filename*=UTF-8''%E0%A4; filename="fallback.pdf"`)).toBe('fallback.pdf');
  });

  it('drops path separators and control characters', () => {
    expect(fileNameOf(`attachment; filename*=UTF-8''..%2F..%2Fetc%0Apasswd`)).toBe('....etcpasswd');
    expect(fileNameOf('attachment; filename="/"')).toBeNull();
  });

  it('is null without a header or a name', () => {
    expect(fileNameOf(null)).toBeNull();
    expect(fileNameOf('attachment')).toBeNull();
  });
});
