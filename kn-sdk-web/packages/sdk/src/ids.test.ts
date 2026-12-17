import { describe, expect, it } from 'vitest';
import { decodeWireId, encodeWireId, isWireId, wireIdPrefix } from './ids.ts';
import vectors from './schemas/ids.vectors.json' with { type: 'json' };

describe('wire ids', () => {
  it('the same vectors as kn-wire-id', () => {
    for (const { prefix, uuid, wire } of vectors.encode) {
      expect(encodeWireId(prefix, uuid)).toBe(wire);
      expect(decodeWireId(wire)).toEqual({ prefix, uuid });
    }
  });

  it('refuses the malformed and the bare', () => {
    for (const bad of vectors.malformed) {
      expect(() => decodeWireId(bad)).toThrowError(expect.objectContaining({ reason: 'malformed' }));
    }
    for (const bad of vectors.bareUuid) {
      expect(() => decodeWireId(bad)).toThrowError(expect.objectContaining({ reason: 'bareUuid' }));
    }
  });

  it('reads the prefix and the shape', () => {
    expect(wireIdPrefix('usr_0000000000000000000000')).toBe('usr');
    expect(isWireId('Acme')).toBe(false);
  });
});
