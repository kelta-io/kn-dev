/**
 * P1.05 — the JetStream streams external consumers rely on
 * (spec: kn-dev/specs/p1/05-outbox-events.md, R13, R14, C15, C16, C21).
 *
 * Status: not yet run.
 *
 * Read-only: the cases only read stream configuration. Environment: see support.ts.
 */
import { expect, test } from '@playwright/test';
import {
  HOUR_NS,
  KN_CONFIG_STREAM,
  RECORDS_STREAM,
  RUN_KN_ONLY,
  STACK,
  TWO_MINUTES_NS,
  builtBy,
  streamInfo,
  streamNames,
  withNats,
} from './support';

interface PublicStream {
  readonly name: string;
  readonly subjects: readonly string[];
  readonly maxAgeNs: number;
  /** The kn phase that provisions it (spec §1 Streams contract). */
  readonly phase: number;
}

/** Public streams and their kept configuration (spec R13, R14). */
const PUBLIC_STREAMS: readonly PublicStream[] = [
  { name: 'KELTA_RECORDS', subjects: ['kelta.record.changed.>'], maxAgeNs: 24 * HOUR_NS, phase: 1 },
  { name: 'KELTA_TRIGGERS', subjects: ['kelta.trigger.>'], maxAgeNs: 24 * HOUR_NS, phase: 3 },
  { name: 'KELTA_EVENTS', subjects: ['kelta.event.>'], maxAgeNs: 24 * HOUR_NS, phase: 3 },
  { name: 'KELTA_AVAILABILITY', subjects: ['kelta.availability.>'], maxAgeNs: 1 * HOUR_NS, phase: 6 },
  { name: 'KELTA_VIDEO_SESSION', subjects: ['kelta.video.session.>'], maxAgeNs: 24 * HOUR_NS, phase: 6 },
];

function expectedDuplicateWindow(maxAgeNs: number): number {
  return Math.min(TWO_MINUTES_NS, maxAgeNs);
}

test('KELTA_RECORDS keeps its subjects, retention and duplicate window', async () => {
  const info = await withNats((nc) => streamInfo(nc, RECORDS_STREAM));
  expect(info, `${RECORDS_STREAM} exists`).not.toBeNull();
  expect([...info!.config.subjects].sort()).toEqual(['kelta.record.changed.>']);
  expect(info!.config.max_age).toBe(24 * HOUR_NS);
  expect(info!.config.duplicate_window).toBe(expectedDuplicateWindow(24 * HOUR_NS));
});

test('the other public streams keep their names, subjects and retention', async () => {
  const due = PUBLIC_STREAMS.filter((stream) => stream.name !== RECORDS_STREAM && builtBy(stream.phase));
  test.skip(due.length === 0, `no other public stream is built by kn phase ${process.env.KN_PHASE ?? '1'}`);
  await withNats(async (nc) => {
    for (const stream of due) {
      const info = await streamInfo(nc, stream.name);
      expect(info, `${stream.name} exists`).not.toBeNull();
      expect([...info!.config.subjects].sort(), `${stream.name} subjects`).toEqual([...stream.subjects].sort());
      expect(info!.config.max_age, `${stream.name} max age`).toBe(stream.maxAgeNs);
      expect(info!.config.duplicate_window, `${stream.name} duplicate window`).toBe(expectedDuplicateWindow(stream.maxAgeNs));
    }
  });
});

test('KN_CONFIG and KN_INVAL replace KELTA_CONFIG', async () => {
  test.skip(!RUN_KN_ONLY, 'new-stack only (spec C15, C16, C21); SHOW_TODAY=1 shows today');
  await withNats(async (nc) => {
    const names = await streamNames(nc);
    expect(names, `stack ${STACK}`).not.toContain('KELTA_CONFIG');
    expect(names).not.toContain('KELTA_PRESENCE');

    const config = await streamInfo(nc, KN_CONFIG_STREAM);
    expect(config, `${KN_CONFIG_STREAM} exists`).not.toBeNull();
    expect([...config!.config.subjects].sort()).toEqual(['kn.config.>']);
    expect(config!.config.max_age).toBe(24 * HOUR_NS);
    expect(config!.config.duplicate_window).toBe(TWO_MINUTES_NS);

    const inval = await streamInfo(nc, 'KN_INVAL');
    expect(inval, 'KN_INVAL exists').not.toBeNull();
    expect([...inval!.config.subjects].sort()).toEqual(['kn.inval.>']);
    expect(inval!.config.max_age).toBe(5 * 60_000 * 1_000_000);
    expect(inval!.config.duplicate_window).toBe(TWO_MINUTES_NS);
  });
});
