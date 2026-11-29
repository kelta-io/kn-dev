import { describe, expect, it } from 'vitest';
import { formatBytes, formatCell, formatDuration } from './format.ts';

describe('data-table/format', () => {
  it('formats', () => {
    expect(formatBytes(512, 'en')).toBe('512 B');
    expect(formatBytes(1_500_000, 'en')).toBe('1.5 MB');
    expect(formatDuration(42, 'en')).toBe('42 ms');
    expect(formatDuration(1250, 'en')).toBe('1.25 s');
    expect(formatDuration(185_000, 'en')).toBe('3 min 5 s');
    expect(formatDuration(7_440_000, 'en')).toBe('2 h 4 min');
    expect(formatCell(1234.5, 'number', 'en')).toBe('1,234.5');
    expect(formatCell(null, 'number')).toBe('');
    // A value the format cannot read stays visible as text.
    expect(formatCell('soon', 'datetime')).toBe('soon');
    expect(formatCell({ a: 1 }, 'text')).toBe('{"a":1}');
    expect(formatCell('2026-11-20T10:00:00Z', 'datetime', 'en')).toMatch(/2026/);
  });
});
