/**
 * The slice a case needs: its tag for the phase gates, and its skip until the stack under test has
 * built the slice (acceptance/gate/README.md → Later-phase cases). Not a test file. This is the one
 * source: each suite's `support/slices.ts` only re-exports it (acceptance/gate's test/slices.test.mjs
 * checks that), so specs keep importing `../support/slices`.
 *
 * `forSlice('p2/05')` is the details of a `test.describe` or a `test`:
 *
 *   test.describe('P2.05 field types', forSlice('p2/05'), () => { … });
 *
 * It tags the cases `@p2-05` and, while the stack has not built slice p2/05, skips them at list
 * time with "runs when p2/05 lands (KN_PHASE=…, KN_SLICES=…)". The tag and the skip come from this
 * one call, so a case cannot be gated one way and tagged another. A phase gate leaves a case
 * tagged for a later phase's slice out by rule (Craig, 2026-11-02): it is recorded, not counted,
 * and needs no entry in the gate list.
 *
 * Built (`sliceBuilt`): a slice of a phase before KN_PHASE; a slice of KN_PHASE when KN_SLICES is
 * unset (a gate run) or lists it; and any slice KN_SLICES lists. Slice ids are `p<phase>/<nn>` or
 * `p<phase>-<nn>`: `p2/05`, `p2-09a`.
 *
 * Environment:
 *   KN_PHASE    optional. The highest phase the stack under test has built (default 1).
 *   KN_SLICES   optional. Comma-separated slices the stack has built. From KN_PHASE 2 it lists
 *               that phase's slices (`p2/01,p2/05`); Phase 1's ids (`07`, `09a`) are read by
 *               each suite's own Phase 1 gate.
 */
/**
 * What `forSlice` returns: assignable to Playwright's `TestDetails`. Declared here because this
 * folder has no `node_modules`, so `@playwright/test` does not resolve from it.
 */
export interface SliceDetails {
  tag: string;
  annotation?: { type: string; description: string };
}

const SLICE_ID = /^p([1-9][0-9]*)[/-]([0-9]{2}[a-z]?)$/;

interface Slice {
  readonly phase: number;
  /** `p2-05`: the tag without '@', and the form KN_SLICES is compared in. */
  readonly id: string;
  /** `p2/05`: the form skip reasons and specs use. */
  readonly name: string;
}

function parse(slice: string): Slice {
  const match = SLICE_ID.exec(slice.trim().toLowerCase());
  if (match === null) {
    throw new Error(`"${slice}" is not a slice id: use p<phase>/<nn>, as p2/05`);
  }
  return { phase: Number(match[1]), id: `p${match[1]}-${match[2]}`, name: `p${match[1]}/${match[2]}` };
}

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function knPhase(): number {
  const value = optional('KN_PHASE') ?? '1';
  const phase = Number(value);
  if (!Number.isInteger(phase) || phase < 1) {
    throw new Error(`KN_PHASE is "${value}": use a phase number, 1 or more`);
  }
  return phase;
}

/** True when the stack under test has built `slice` (`p2/05`); see the header for the rule. */
export function sliceBuilt(slice: string): boolean {
  const { phase, id } = parse(slice);
  const current = knPhase();
  if (phase < current) {
    return true;
  }
  const listed = optional('KN_SLICES');
  if (listed === null) {
    return phase === current;
  }
  return listed.split(',').some((entry) => entry.trim().toLowerCase().replace('/', '-') === id);
}

/** The details of a describe or test whose cases need `slice` (`p2/05`): its tag, and its skip until built. */
export function forSlice(slice: string): SliceDetails {
  const { id, name } = parse(slice);
  const tag = `@${id}`;
  if (sliceBuilt(slice)) {
    return { tag };
  }
  const description = `runs when ${name} lands (KN_PHASE=${knPhase()}, KN_SLICES=${optional('KN_SLICES') ?? ''})`;
  return { tag, annotation: { type: 'skip', description } };
}
