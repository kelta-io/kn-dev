// The report as it is printed (kn-dev spec p11/05 R1, R28): its paper, its page breaks and what the
// server answers of its pages. Pure, as `run.ts` is.
import type { Pictures } from '../design/pages.ts';
import { canonical } from '../design/session.ts';
import type { Report } from './types.ts';

export type PaperSetting = NonNullable<Report['paper']>;
export const PAPER_SIZES = ['A4', 'LETTER', 'A3', 'LEGAL'] as const;
export const ORIENTATIONS = ['portrait', 'landscape'] as const;

/** Changes how the report is printed; `undefined` takes a member back. */
export function setPaper(report: Report, change: { readonly [K in keyof PaperSetting]?: unknown }): Report {
  const { paper: before, ...rest } = report;
  const paper = Object.fromEntries(
    Object.entries({ ...before, ...change }).filter(
      ([, value]) => value !== undefined && !(Array.isArray(value) && value.length === 0),
    ),
  );
  if (canonical(paper) === canonical(before ?? {})) return report;
  return (Object.keys(paper).length === 0 ? rest : { ...rest, paper }) as Report;
}

export const startsPage = (report: Report | null, block: string): boolean =>
  report?.paper?.breakBefore?.includes(block) === true;

export function breakBefore(report: Report, block: string, on: boolean): Report {
  const others = (report.paper?.breakBefore ?? []).filter((id) => id !== block);
  return setPaper(report, { breakBefore: on ? [...others, block] : others });
}

/** The page breaks of the blocks there are. */
export const breaksAmong = (report: Report, ids: ReadonlySet<string>): Report =>
  report.paper?.breakBefore === undefined
    ? report
    : setPaper(report, { breakBefore: report.paper.breakBefore.filter((id) => ids.has(id)) });

/** The pages one request draws. */
export const PAGES_AT_ONCE = 3;

export interface PaperPages extends Pictures {
  /** A report with more has no PDF. */
  readonly maxPages: number;
}

export interface Printed {
  readonly title: string;
  readonly definition: Report;
}

export interface PaperPort {
  paper(what: Printed, pages: readonly number[], signal: AbortSignal): Promise<PaperPages>;
}
