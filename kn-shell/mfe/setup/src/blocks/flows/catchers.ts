// A catcher's error names (kn-dev spec p3/02 C16, p3/03 C6), read and written in one place: the
// member is the flow language's `errorEquals`. The names offered are the ones kn-core can raise on
// the state (`kn-core/crates/core-flows/src/errors.rs`), beside those its tool lists.
import type { JsonObject } from './document.ts';
import type { Tool } from './parameters.ts';

/** Takes every error a catcher can take. */
export const ANY_ERROR = 'States.ALL';

/** What the engine raises on any state that catches. */
const ENGINE_ERRORS = [
  ANY_ERROR,
  'States.Timeout',
  'States.ParametersInvalid',
  'States.PathNotFound',
  'States.ResultTooLarge',
] as const;

/** What it raises on one type of state only. */
const TYPE_ERRORS: Readonly<Record<string, readonly string[]>> = {
  task: ['States.TaskFailed'],
  parallel: ['States.BranchFailed'],
  map: ['States.ItemFailed'],
};

/** What it raises for a kind of tool, listed in the tool's entry or not. */
const KIND_ERRORS: Readonly<Record<string, readonly string[]>> = {
  flow: ['Flow.Failed', 'Flow.DepthExceeded'],
  module: ['Module.Unavailable', 'Module.Forbidden'],
};

/**
 * The names a retrier or a catcher of a `type` state may match, its tool's first. Left out: the
 * run-level names, which nothing catches, and those of a choice or a wait.
 */
export function errorNamesFor(type: string, tool: Tool | undefined): readonly string[] {
  return [
    ...new Set([
      ...(tool?.errors ?? []),
      ...(KIND_ERRORS[tool?.kind ?? ''] ?? []),
      ...ENGINE_ERRORS,
      ...(TYPE_ERRORS[type] ?? []),
    ]),
  ];
}

/** The error names of a catcher as the definition holds them. */
export const errorsOf = (catcher: JsonObject | undefined): readonly string[] =>
  Array.isArray(catcher?.errorEquals) ? (catcher.errorEquals as readonly string[]) : [];

/** The names typed in a field, separated by commas; a repeated name counts once. */
export const parseErrors = (text: string): readonly string[] => [
  ...new Set(
    text
      .split(',')
      .map((name) => name.trim())
      .filter((name) => name !== ''),
  ),
];

export const showErrors = (names: readonly string[]): string => names.join(', ');
