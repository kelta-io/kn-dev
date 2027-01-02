import { describe, expect, it } from 'vitest';
import { checkedOf, START } from '../testing/reportBuilder.ts';
import { blocksOf, fitted, setLayout } from './layout.ts';
import { breakBefore, setPaper, startsPage } from './paper.ts';

describe('how a report is printed (R1)', () => {
  it('holds only what was chosen', () => {
    const wide = setPaper(START, { orientation: 'landscape' });
    expect(wide.paper).toEqual({ orientation: 'landscape' });
    expect(setPaper(wide, { orientation: undefined })).toEqual(START);
    expect(setPaper(START, { size: undefined })).toBe(START);
  });

  it('starts a page with a block, and forgets it with the block', () => {
    const report = setLayout(START, blocksOf(START, checkedOf(START)));
    const [first] = report.layout?.nodes ?? [];
    const id = first?.id as string;
    const broken = breakBefore(report, id, true);
    expect(startsPage(broken, id)).toBe(true);
    expect(startsPage(fitted(broken), id)).toBe(true);
    expect(breakBefore(broken, id, false).paper).toBeUndefined();
    expect(fitted(setLayout(broken, [])).paper).toBeUndefined();
    expect(fitted(setLayout(broken, null)).paper).toBeUndefined();
  });
});
