import { createTranslate } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { cronOf, cronWords, manyADay, START, whenOf } from './cron.ts';
import { reportScheduleMessages } from './ReportSchedule.messages.ts';

const t = createTranslate(reportScheduleMessages, 'en');
const words = (cron: string): string => cronWords(cron, t, 'en').replaceAll('\u202f', ' ');

describe('when a schedule runs', () => {
  it('begins weekly, on Monday at 8:00', () => {
    expect(cronOf(START)).toBe('0 8 * * 1');
  });

  it('keeps each choice as a cron and reads it back', () => {
    for (const cron of ['30 * * * *', '0 8 * * *', '0 8 * * 1-5', '15 7 * * 1,4', '0 8 5 * *', '0 8 L * *']) {
      const when = whenOf(cron);
      expect(when.every).not.toBe('other');
      expect(cronOf(when)).toBe(cron);
    }
    const quarter = whenOf('0 8 1 1,4,7,10 *');
    expect(quarter.every).toBe('quarter');
    expect(cronOf(quarter)).toBe('0 8 1 1,4,7,10 *');
  });

  it('keeps a cron it has no choice for as it is', () => {
    for (const cron of ['*/20 9-17 * * 1-5', '0 8 * * 1#2', '0 8,16 * * *']) {
      const when = whenOf(cron);
      expect(when).toEqual({ every: 'other', cron });
      expect(cronOf(when)).toBe(cron);
    }
  });

  it('says any of them in words', () => {
    expect(words('0 8 * * 1')).toBe('Every Monday at 8:00 AM');
    expect(words('0 8 * * 1-5')).toBe('Every weekday at 8:00 AM');
    expect(words('0 8 * * *')).toBe('Every day at 8:00 AM');
    expect(words('0 8 1 * *')).toBe('Every month on day 1 at 8:00 AM');
    expect(words('0 8 L * *')).toBe('Every month on its last day at 8:00 AM');
    expect(words('0 8 * * 1#2')).toBe('Every second Monday of the month at 8:00 AM');
    expect(words('0 8 1 1,4,7,10 *')).toContain('Every quarter on day 1');
    expect(words('30 * * * *')).toContain('every hour at :30');
  });

  it('knows which run more than once a day', () => {
    expect(manyADay('0 * * * *')).toBe(true);
    expect(manyADay('0 8,16 * * *')).toBe(true);
    expect(manyADay('0 8 * * 1')).toBe(false);
  });
});
