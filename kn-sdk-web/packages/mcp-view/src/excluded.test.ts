import { describe, expect, it } from 'vitest';
import catalog from '../../../../kn-protocol/ui/mcp-view/catalog.json' with { type: 'json' };
import { EXCLUDED } from './excluded.ts';

describe('the excluded blocks', () => {
  // Kn-dev spec p8/25 R24: the read-only view app never draws the composer.
  it('kn.record-composer', () => {
    expect(Object.keys(EXCLUDED)).toContain('kn.record-composer');
    expect(JSON.stringify(catalog)).not.toContain('"kn.record-composer"');
  });

  // Kn-dev spec p11/03 R6: `show_report` draws them.
  it('a report is drawn', () => {
    for (const key of ['kn.report-page', 'kn.pivot']) expect(Object.keys(EXCLUDED)).not.toContain(key);
  });
});
