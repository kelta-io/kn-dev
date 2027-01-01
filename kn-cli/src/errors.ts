/**
 * Errors and exit codes (spec p5/19 R12, C20).
 *
 * Exit codes: `0` ok, `1` API or other failure, `2` usage, `3` authentication, `4` not found,
 * `5` conflict or rate limit. A failure is printed on stderr as one JSON:API error document
 * (`{"errors":[…]}`) with `--output json` or when stderr is not a terminal, else as
 * `error: <code>: <detail>`. An API failure carries the server's error objects; a CLI failure is
 * one object with `code`, `title`, `detail` and `meta.exitCode`.
 */

export type ExitCode = 0 | 1 | 2 | 3 | 4 | 5;

export const EXIT = {
  ok: 0,
  failure: 1,
  usage: 2,
  auth: 3,
  notFound: 4,
  conflict: 5,
} as const satisfies Record<string, ExitCode>;

/** Every code the CLI itself raises, with its title and exit code. */
export const CLI_ERRORS = {
  INVALID_ARGUMENTS: { title: 'Invalid arguments', exit: EXIT.usage },
  CONFIRMATION_REQUIRED: { title: 'Confirmation required', exit: EXIT.usage },
  PROFILE_TENANT_MISMATCH: { title: 'The profile is bound to another tenant', exit: EXIT.usage },
  NOT_A_RELEASE_BINARY: { title: 'Not a release binary', exit: EXIT.usage },
  UNKNOWN_CONFIG_TYPE: { title: 'The tenant has no such config type', exit: EXIT.usage },
  CONFIG_TYPE_READ_ONLY: { title: 'The config type is read-only', exit: EXIT.usage },
  KEY_MISMATCH: { title: 'The plan writes another key', exit: EXIT.usage },
  UNKNOWN_FIELD: { title: 'No such field', exit: EXIT.usage },
  INVALID_VALUE: { title: "The value does not fit the field's type", exit: EXIT.usage },
  FIELD_NOT_WRITABLE: { title: 'The field is maintained by the platform', exit: EXIT.usage },
  SECRET_ON_COMMAND_LINE: { title: 'A secret value was given on the command line', exit: EXIT.usage },
  NOT_A_QUOTA: { title: 'The setting is not a quota', exit: EXIT.usage },
  PROFILE_REQUIRED: { title: 'A profile is required', exit: EXIT.usage },
  CLIENT_NOT_ON_THIS_OS: { title: 'The client has no configuration on this OS', exit: EXIT.usage },
  ASSIGNMENT_NOT_LIVE: { title: 'Not one of your live assignments', exit: EXIT.usage },
  STEP_UP_REQUIRED: { title: 'The assignment needs a new sign-in', exit: EXIT.usage },
  AUTH_REQUIRED: { title: 'Authentication required', exit: EXIT.auth },
  AUTHORIZATION_DENIED: { title: 'The sign-in was denied', exit: EXIT.auth },
  INVALID_CALLBACK: { title: 'The sign-in callback carried no code', exit: EXIT.auth },
  LOGIN_TIMEOUT: { title: 'The sign-in timed out', exit: EXIT.auth },
  ISSUER_MISMATCH: { title: 'The issuer does not match', exit: EXIT.auth },
  SESSION_ENDED: { title: 'The session ended', exit: EXIT.auth },
  SESSION_UNCERTAIN: { title: 'The refresh answer was lost', exit: EXIT.auth },
  SESSION_REQUIRED: { title: 'A signed-in session is required', exit: EXIT.auth },
  TOKEN_INVALID: { title: 'The token was refused', exit: EXIT.auth },
  CREDENTIAL_STORE_UNAVAILABLE: { title: 'The keychain is unavailable', exit: EXIT.auth },
  CREDENTIAL_STORE_UNSAFE: { title: 'The credential store is unsafe', exit: EXIT.auth },
  PROFILE_NOT_FOUND: { title: 'No such profile', exit: EXIT.notFound },
  CONFIG_ITEM_NOT_FOUND: { title: 'No such config item', exit: EXIT.notFound },
  FLOW_NOT_FOUND: { title: 'No such flow', exit: EXIT.notFound },
  USER_NOT_FOUND: { title: 'No such user', exit: EXIT.notFound },
  TENANT_NOT_FOUND: { title: 'No such tenant', exit: EXIT.notFound },
  SANDBOX_NOT_FOUND: { title: 'No such sandbox', exit: EXIT.notFound },
  REPORT_NOT_FOUND: { title: 'No such report', exit: EXIT.notFound },
  REPORT_FOLDER_NOT_FOUND: { title: 'No such report folder', exit: EXIT.notFound },
  MCP_NOT_INSTALLED: { title: 'kn-mcp is not installed on the tenant', exit: EXIT.notFound },
  PROFILE_EXISTS: { title: 'The profile exists', exit: EXIT.conflict },
  ITEM_CHANGED: { title: 'The item changed since it was read', exit: EXIT.conflict },
  DESTRUCTIVE_NOT_ALLOWED: { title: 'The plan is destructive', exit: EXIT.conflict },
  PLAN_BLOCKED: { title: 'The plan is blocked', exit: EXIT.conflict },
  PLAN_CHANGED: { title: 'The plan changed since it was planned', exit: EXIT.conflict },
  FILE_EXISTS: { title: 'The file exists', exit: EXIT.conflict },
  PLAN_UNKNOWN_OPERATION: { title: 'This kelta does not know the operation the plan names', exit: EXIT.conflict },
  PLAN_NOT_PENDING: { title: 'The operation plan is not pending', exit: EXIT.conflict },
  PLAN_NEEDS_SESSION: { title: 'An operation plan is approved on a signed-in session profile', exit: EXIT.failure },
  NOT_CONFIRMED: { title: 'The confirmation did not match', exit: EXIT.failure },
  PROFILE_BUSY: { title: 'Another command holds the profile', exit: EXIT.failure },
  CREDENTIAL_STORE_WRITE_FAILED: { title: 'The session could not be stored', exit: EXIT.failure },
  PAT_NOT_IDENTIFIED: { title: 'The stored token has no known id', exit: EXIT.failure },
  REVOCATION_FAILED: { title: 'The revocation failed', exit: EXIT.failure },
  REDIRECT_REFUSED: { title: 'A redirect was refused', exit: EXIT.failure },
  NETWORK_ERROR: { title: 'The request failed', exit: EXIT.failure },
  INVALID_RESPONSE: { title: 'The answer is not valid', exit: EXIT.failure },
  TARGET_NOT_PUBLISHED: { title: 'The release has no binary for this target', exit: EXIT.failure },
  DIGEST_MISMATCH: { title: 'The download does not match the manifest', exit: EXIT.failure },
  UPDATE_NOT_WRITABLE: { title: "The binary's directory is not writable", exit: EXIT.failure },
  NEXT_LINK_REFUSED: { title: "The next page's link leaves the tenant's API", exit: EXIT.failure },
  FLOW_RUN_FAILED: { title: 'The flow run failed', exit: EXIT.failure },
  FLOW_RUN_CANCELLED: { title: 'The flow run was cancelled', exit: EXIT.failure },
  SANDBOX_FAILED: { title: 'The sandbox did not become active', exit: EXIT.failure },
  REFRESH_PLAN_STALE: { title: 'The refresh plan changed since it was shown', exit: EXIT.failure },
  REPORT_FILE_FAILED: { title: "The report's file could not be made", exit: EXIT.failure },
  FILE_NOT_WRITTEN: { title: 'The file could not be written', exit: EXIT.failure },
  WAIT_TIMEOUT: { title: 'The wait timed out', exit: EXIT.failure },
  WAIT_INTERRUPTED: { title: 'The wait was interrupted', exit: EXIT.failure },
  CLIENT_CONFIG_INVALID: { title: "The client's configuration file cannot be edited", exit: EXIT.failure },
  CLIENT_NOT_FOUND: { title: "The client's program was not found", exit: EXIT.failure },
  CLIENT_COMMAND_FAILED: { title: "The client's command failed", exit: EXIT.failure },
  MCP_TIMEOUT: { title: 'The MCP request timed out', exit: EXIT.failure },
  TYPES_STALE: { title: 'The generated types are stale', exit: EXIT.failure },
  TYPES_GENERATION_FAILED: { title: 'The types could not be generated', exit: EXIT.failure },
  INTERNAL_ERROR: { title: 'Internal error', exit: EXIT.failure },
} as const satisfies Record<string, { title: string; exit: ExitCode }>;

export type CliErrorCode = keyof typeof CLI_ERRORS;

/** One JSON:API error object (spec p1/08 → Error envelope). */
export interface ErrorObject {
  status?: string;
  code?: string;
  title?: string;
  detail?: string;
  source?: Record<string, unknown>;
  meta?: Record<string, unknown>;
  [member: string]: unknown;
}

/** A failure the CLI raises itself. */
export class CliError extends Error {
  override readonly name = 'CliError';
  readonly code: CliErrorCode;
  readonly detail: string;
  readonly exitCode: ExitCode;
  /** Extra members of the error's `meta` (`runId`). */
  readonly meta: Readonly<Record<string, unknown>>;

  constructor(code: CliErrorCode, detail: string, meta: Readonly<Record<string, unknown>> = {}) {
    super(`${code}: ${detail}`);
    this.code = code;
    this.detail = detail;
    this.exitCode = CLI_ERRORS[code].exit;
    this.meta = meta;
  }

  toObject(): ErrorObject {
    return {
      code: this.code,
      title: CLI_ERRORS[this.code].title,
      detail: this.detail,
      meta: { ...this.meta, exitCode: this.exitCode },
    };
  }
}

/** An API answer outside `2xx`: the server's error objects, unchanged. */
export class ApiFailure extends Error {
  override readonly name = 'ApiFailure';
  readonly status: number;
  readonly errors: readonly ErrorObject[];
  readonly exitCode: ExitCode;

  constructor(status: number, errors: readonly ErrorObject[]) {
    super(`HTTP ${status}`);
    this.status = status;
    this.exitCode = exitForStatus(status);
    // An answer with no JSON:API error objects (a proxy's page) still gets one, with its status.
    this.errors = errors.length > 0 ? errors : [{ status: String(status), title: `HTTP ${status}` }];
  }
}

/** R12: `401` → 3; `404` → 4; `409`, `429` → 5; any other `4xx` or `5xx` → 1. */
export function exitForStatus(status: number): ExitCode {
  if (status >= 200 && status < 300) return EXIT.ok;
  if (status === 401) return EXIT.auth;
  if (status === 404) return EXIT.notFound;
  if (status === 409 || status === 429) return EXIT.conflict;
  return EXIT.failure;
}

/** The error objects of a JSON:API error document, or none. */
export function errorObjectsOf(body: unknown): ErrorObject[] {
  if (typeof body !== 'object' || body === null) return [];
  const errors = (body as { errors?: unknown }).errors;
  if (!Array.isArray(errors)) return [];
  return errors.filter(
    (item): item is ErrorObject => typeof item === 'object' && item !== null && !Array.isArray(item),
  );
}

/** Any thrown value as a CLI failure: its error document and its exit code. */
export function describeFailure(error: unknown): { errors: readonly ErrorObject[]; exitCode: ExitCode } {
  if (error instanceof CliError) return { errors: [error.toObject()], exitCode: error.exitCode };
  if (error instanceof ApiFailure) return { errors: error.errors, exitCode: error.exitCode };
  const internal = new CliError('INTERNAL_ERROR', error instanceof Error ? error.message : String(error));
  return { errors: [internal.toObject()], exitCode: internal.exitCode };
}

/** The stderr text of a failure (C20). */
export function renderFailure(errors: readonly ErrorObject[], json: boolean): string {
  if (json) return `${JSON.stringify({ errors })}\n`;
  return errors
    .map((item) => {
      const code = item.code ?? (item.status === undefined ? 'ERROR' : `HTTP_${item.status}`);
      const detail = item.detail ?? item.title ?? '';
      const hint = typeof item.meta?.hint === 'string' ? `hint: ${item.meta.hint}\n` : '';
      return `error: ${code}: ${detail}\n${hint}`;
    })
    .join('');
}
