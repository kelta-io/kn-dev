// The gate's first Playwright reporter (kn-dev spec p1/12 R24): it removes credentials from every
// error before the `json` and `line` reporters read it. gate.sh lists it first
// (`--reporter=<this file>,json,line`); Playwright hands each reporter the same result objects in
// that order, so the rewrite is what they report.
//
// A failed `apiRequestContext.fetch` (a timeout, ECONNRESET) carries its call log, and the call log
// lists every request header: `  authorization: Bearer <token>`. The secret scan then finds the
// run's token in results.json and run.log and drops both files. This reporter keeps the header name
// and replaces its value, and replaces any `Bearer <value>` left elsewhere in a message.

// A call-log line: indentation, colour codes and `- `, then `<name>: <value>`, the value ending at
// the line's end or its closing colour code.
const HEADER =
  /^((?:\u001b\[[0-9;]*m|[\t ])*(?:-[\t ]+)?)(authorization|proxy-authorization|cookie|set-cookie|kn-assertion|x-[a-z0-9-]*(?:token|secret|key)[a-z0-9-]*)([\t ]*:[\t ]*)[^\u001b\r\n]*/gim;
const BEARER = /\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]+/g;
export const REDACTED = '[redacted by the gate]';

/** `text` without credential header values or bearer values. */
export function redact(text) {
  if (typeof text !== 'string') return text;
  return text.replace(HEADER, `$1$2$3${REDACTED}`).replace(BEARER, `$1 ${REDACTED}`);
}

function redactError(error) {
  if (!error || typeof error !== 'object') return;
  for (const key of ['message', 'stack', 'value', 'snippet']) {
    if (typeof error[key] === 'string') error[key] = redact(error[key]);
  }
  if (error.cause) redactError(error.cause);
}

function redactSteps(steps) {
  for (const step of steps ?? []) {
    redactError(step.error);
    redactSteps(step.steps);
  }
}

/** Rewrites a test result's errors and steps in place. */
export function redactResult(result) {
  redactError(result.error);
  for (const error of result.errors ?? []) redactError(error);
  redactSteps(result.steps);
}

export default class RedactReporter {
  onStepEnd(_test, _result, step) {
    redactError(step.error);
  }

  onTestEnd(_test, result) {
    redactResult(result);
  }

  onError(error) {
    redactError(error);
  }

  printsToStdio() {
    return false;
  }
}
