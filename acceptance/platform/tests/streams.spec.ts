/**
 * P1.05 — the JetStream streams `kn-core migrate` provisions
 * (spec: kn-dev/specs/p1/05-outbox-events.md, R13, R14, C15, C21).
 *
 * Status: passes on Kelta Next from slice 05 (first run 2026-11-01). Kelta Next only (spec
 * Q32).
 *
 * Read-only: the cases read stream configuration and need only NATS_URL (no HTTP), so they run
 * as soon as `kn-core migrate` has run its `provision-streams` step. The expected max age and
 * duplicate window are the seeded defaults of the settings `events.stream.<slug>.*` (spec Q33):
 * run on a stack where no operator changed them. Environment: see support/events.ts.
 */
import { expect, test } from '@playwright/test';
import {
  CONFIG_STREAM,
  HOUR_NS,
  INVAL_STREAM,
  KN_PHASE,
  MINUTE_NS,
  RECORDS_STREAM,
  TWO_MINUTES_NS,
  builtBy,
  streamInfo,
  streamNames,
  streamSetting,
  withNats,
} from '../support/events';

interface DeclaredStream {
  readonly name: string;
  readonly subjects: readonly string[];
  readonly maxAgeNs: number;
  /** The kn phase that provisions it (spec §1 Streams contract). */
  readonly phase: number;
}

/**
 * Streams kept from today with their names, subjects and max ages (spec R13, R14).
 * P10/01 R20 adds `kelta.record.transitioned.>` to the existing record stream.
 * `KELTA_TRIGGERS` is not kept: event triggers read `KELTA_EVENTS` (spec p3/09 C4).
 */
const KEPT_STREAMS: readonly DeclaredStream[] = [
  { name: RECORDS_STREAM, subjects: ['kelta.record.changed.>', 'kelta.record.erased.>', 'kelta.record.purged.>', 'kelta.record.transitioned.>'], maxAgeNs: 24 * HOUR_NS, phase: 1 },
  { name: 'KELTA_EVENTS', subjects: ['kelta.event.>'], maxAgeNs: 24 * HOUR_NS, phase: 3 },
  { name: 'KELTA_AVAILABILITY', subjects: ['kelta.availability.>'], maxAgeNs: 1 * HOUR_NS, phase: 6 },
  { name: 'KELTA_VIDEO_SESSION', subjects: ['kelta.video.session.>'], maxAgeNs: 24 * HOUR_NS, phase: 6 },
];

/** Streams new in Kelta Next (spec C15, C16, C21; Q9). */
const NEW_STREAMS: readonly DeclaredStream[] = [
  { name: CONFIG_STREAM, subjects: ['kn.config.>'], maxAgeNs: 24 * HOUR_NS, phase: 1 },
  { name: INVAL_STREAM, subjects: ['kn.inval.>'], maxAgeNs: 5 * MINUTE_NS, phase: 1 },
];

/** Streams of today that Kelta Next does not provision (spec §4, Appendix A rows 29 and 31). */
const DROPPED_STREAMS = ['KELTA_CONFIG', 'KELTA_PRESENCE'];

/** 2 minutes, or the max age when that is shorter (spec R13, C2). */
function expectedDuplicateWindow(maxAgeNs: number): number {
  return Math.min(TWO_MINUTES_NS, maxAgeNs);
}

async function expectDeclared(stream: DeclaredStream): Promise<void> {
  const info = await withNats((nc) => streamInfo(nc, stream.name));
  expect(info, `${stream.name} exists (kn-core migrate provisions it)`).not.toBeNull();
  expect([...info!.config.subjects].sort(), `${stream.name} subjects`).toEqual([...stream.subjects].sort());
  expect(info!.config.max_age, `${stream.name} max age (seeded ${streamSetting(stream.name, 'max-age-ms')})`).toBe(
    stream.maxAgeNs,
  );
  expect(
    info!.config.duplicate_window,
    `${stream.name} duplicate window (seeded ${streamSetting(stream.name, 'duplicate-window-ms')})`,
  ).toBe(expectedDuplicateWindow(stream.maxAgeNs));
}

test('KELTA_RECORDS keeps its subjects, retention and duplicate window', async () => {
  await expectDeclared(KEPT_STREAMS[0]);
});

// The title is the spec's §6 test name. Since the review (spec Q32) these streams are internal,
// except KELTA_AVAILABILITY's ingest subject.
test('the other kept streams keep their names, subjects and retention', async () => {
  const due = KEPT_STREAMS.filter((stream) => stream.name !== RECORDS_STREAM && builtBy(stream.phase));
  test.skip(due.length === 0, `no other kept stream is built by phase ${KN_PHASE} (KN_PHASE)`);
  for (const stream of due) {
    await expectDeclared(stream);
  }
});

test('KN_CONFIG and KN_INVAL replace KELTA_CONFIG', async () => {
  const names = await withNats((nc) => streamNames(nc));
  for (const dropped of DROPPED_STREAMS) {
    expect(names, `${dropped} is not provisioned`).not.toContain(dropped);
  }
  for (const stream of NEW_STREAMS) {
    await expectDeclared(stream);
  }
});
