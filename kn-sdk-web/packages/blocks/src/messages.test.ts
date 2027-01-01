import { uiMessages } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { FORMULA_FUNCTIONS } from './formula/functions.ts';
import { mediaReviewMessages } from './MediaReview.messages.ts';
import { blocksMessages } from './messages.ts';
import { reportBuilderMessages } from './report-builder/ReportBuilder.messages.ts';
import { reportScheduleMessages } from './report-schedule/ReportSchedule.messages.ts';

const sources = import.meta.glob<string>(['./**/*.{ts,tsx}', '!./**/*.test.{ts,tsx}', '!./**/*.stories.tsx'], {
  query: '?raw',
  import: 'default',
  eager: true,
});

describe('blocksMessages', () => {
  it('has a message for every key the blocks use', () => {
    const messages = {
      ...uiMessages,
      ...blocksMessages,
      ...mediaReviewMessages,
      ...reportBuilderMessages,
      ...reportScheduleMessages,
    };
    const used = Object.values(sources).flatMap((source) =>
      [...source.matchAll(/\bt\(\s*'([^']+)'/g)].map((match) => match[1] ?? ''),
    );
    expect(used.length).toBeGreaterThan(20);
    expect(used.filter((key) => !(key in messages))).toEqual([]);
  });

  it('has one line of help for every function of the catalog', () => {
    expect(FORMULA_FUNCTIONS.length).toBeGreaterThan(20);
    expect(FORMULA_FUNCTIONS.map((entry) => entry.messageKey).filter((key) => !(key in blocksMessages))).toEqual([]);
  });

  it('uses only its own prefix', () => {
    expect(
      Object.keys({
        ...blocksMessages,
        ...mediaReviewMessages,
        ...reportBuilderMessages,
        ...reportScheduleMessages,
      }).filter((key) => !key.startsWith('blocks.')),
    ).toEqual([]);
  });

  it('has the plural forms the confirmation flow needs', () => {
    expect(blocksMessages['blocks.delete.cascade']).toMatchObject({
      one: expect.any(String),
      other: expect.any(String),
    });
  });
});
