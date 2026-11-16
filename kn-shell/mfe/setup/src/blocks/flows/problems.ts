// Errors where they belong (kn-dev spec p3/13 C11). The server is the only validator (D3): a `400`
// at an attribute shows at its field; a `422 FLOW_*` at a pointer in `definition` marks its state
// (the longest prefix that is a state pointer) and the member's field; an error without a pointer
// is a banner.
import { type Json, type MachinePath, stateOfPointer, statePointer } from './document.ts';

export interface ServerError {
  readonly status?: string | number | undefined;
  readonly code?: string | undefined;
  readonly title?: string | undefined;
  readonly detail?: string | undefined;
  readonly source?: { readonly pointer?: string | undefined } | undefined;
  readonly meta?: Readonly<Record<string, unknown>> | undefined;
}

export interface Problem {
  readonly code: string;
  readonly message: string;
  /** The attribute it is about (`displayName`, `definition`, …), or null for a banner. */
  readonly attribute: string | null;
  /** In `definition`: the state it marks, with its machine. */
  readonly state: { readonly path: MachinePath; readonly name: string; readonly pointer: string } | null;
  /** The member below the state (`/resultPath`, `/parameters/flow`), or below the attribute. */
  readonly member: string;
}

const ATTRIBUTE = /^\/data\/attributes\/([^/]+)(.*)$/;

const unescapeSegment = (segment: string): string => segment.replaceAll('~1', '/').replaceAll('~0', '~');

/** Each error as a problem, sorted: definition problems by pointer, then the rest. */
export function problemsOf(errors: readonly ServerError[], definition: Json): readonly Problem[] {
  return errors.map((error) => {
    const code = error.code ?? (typeof error.meta?.constraint === 'string' ? error.meta.constraint : '') ?? '';
    const constraint = typeof error.meta?.constraint === 'string' ? error.meta.constraint : '';
    const message = error.detail ?? error.title ?? code;
    const match = ATTRIBUTE.exec(error.source?.pointer ?? '');
    if (match === null) {
      return { code: constraint === '' ? code : constraint, message, attribute: null, state: null, member: '' };
    }
    const attribute = unescapeSegment(match[1] as string);
    const rest = match[2] ?? '';
    if (attribute === 'definition') {
      const found = stateOfPointer(definition, rest);
      if (found !== null) {
        return {
          code: code === '' ? constraint : code,
          message,
          attribute,
          state: { path: found.path, name: found.name, pointer: statePointer(found.path, found.name) },
          member: found.member,
        };
      }
    }
    return { code: constraint === '' ? code : constraint, message, attribute, state: null, member: rest };
  });
}

/** The state pointers that carry a problem (`data-problem` on the canvas and the outline). */
export function problemStates(problems: readonly Problem[]): ReadonlySet<string> {
  return new Set(problems.flatMap((problem) => (problem.state === null ? [] : [problem.state.pointer])));
}

/** The message at an attribute's field (the first one), or undefined. */
export function attributeMessage(problems: readonly Problem[], attribute: string): string | undefined {
  return problems.find((problem) => problem.attribute === attribute && problem.state === null)?.message;
}

/** The problems without a field: a banner each. */
export const banners = (problems: readonly Problem[]): readonly Problem[] =>
  problems.filter((problem) => problem.attribute === null);
