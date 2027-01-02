// The editor of a Run JavaScript step's script (kn-dev spec p8/42 R26-R29): a fixed-width field
// with line numbers, checked by the server when it loses focus, and "Edit and try", which runs the
// text as it stands on a sample input. Nothing here parses or runs the script: the server does,
// with the engine a run uses, and Save decides (R20).
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, Field, Textarea, useT } from '@kn/ui';
import { type ReactNode, type RefObject, useRef, useState } from 'react';
import { FLOW_SCRIPT_EVALUATIONS } from '../../api.ts';
import type { JsonObject } from './document.ts';
import type { ParameterEditorProps } from './editors.ts';
import { detailOf, duration, pretty, type Row } from './model.ts';
import { DYNAMIC } from './parameters.ts';

const FIRST_SCRIPT = `export default function (state) {
  return state.input;
}
`;

/** A new step (R26): a script that works, the whole run state as its input, and a result path. */
export function scriptStep(name: string): JsonObject {
  const key = name.replace(/[^A-Za-z0-9_]/g, '_').replace(/^(?=\d)/, '_');
  return {
    parameters: { source: FIRST_SCRIPT, [`input${DYNAMIC}`]: '$' },
    resultPath: `$.${key.charAt(0).toLowerCase()}${key.slice(1)}`,
  };
}

/** What a trial answers (`flow-script-evaluation.v1`). */
interface Evaluation {
  readonly status: 'VALID' | 'SUCCEEDED' | 'FAILED';
  readonly output?: unknown;
  readonly error?: {
    readonly name: string;
    readonly cause: string;
    readonly line?: number;
    readonly column?: number;
  };
  readonly logs?: readonly { readonly level: string; readonly message: string }[];
  readonly usage?: { readonly durationMs: number };
}

/** The sample a trial starts with (R28): an empty run state, or the value the step writes. */
export function sampleOf(parameters: JsonObject): string {
  const path = parameters[`input${DYNAMIC}`];
  if (path === '$') {
    return pretty({ input: {}, trigger: {}, run: {} });
  }
  return pretty(path === undefined && parameters.input !== undefined ? parameters.input : {});
}

/** Selects the place `line`:`column` (from 1) in `area`, scrolled into view. */
function goTo(area: HTMLTextAreaElement | null, line: number, column: number): void {
  if (area === null) return;
  const lines = area.value.split('\n');
  const row = Math.min(Math.max(line, 1), lines.length) - 1;
  const before = lines.slice(0, row).reduce((sum, text) => sum + text.length + 1, 0);
  const at = before + Math.min(Math.max(column, 1) - 1, lines[row]?.length ?? 0);
  area.focus();
  area.setSelectionRange(at, at);
  area.scrollTop = (area.scrollHeight / lines.length) * Math.max(row - 2, 0);
}

function Source({
  id,
  label,
  description,
  error,
  value,
  rows,
  area,
  onChange,
  onBlur,
}: {
  readonly id: string;
  readonly label: string;
  readonly description?: string;
  readonly error?: string | undefined;
  readonly value: string;
  readonly rows: number;
  readonly area?: RefObject<HTMLTextAreaElement | null>;
  readonly onChange: (value: string) => void;
  readonly onBlur?: () => void;
}): ReactNode {
  const numbers = useRef<HTMLPreElement>(null);
  const count = value.split('\n').length;
  return (
    <Field id={id} label={label} description={description} error={error}>
      {(aria) => (
        <div className="flex items-stretch gap-1 font-mono text-xs leading-5">
          <pre
            ref={numbers}
            aria-hidden="true"
            className="w-8 shrink-0 select-none overflow-hidden py-1.5 text-right text-muted-fg"
            style={{ height: `calc(${rows} * 1.25rem + 0.75rem)` }}
          >
            {Array.from({ length: count }, (_, index) => index + 1).join('\n')}
          </pre>
          <Textarea
            {...aria}
            ref={area}
            testId="flow-script-source"
            className="min-h-0 resize-none whitespace-pre py-1.5 font-mono text-xs leading-5"
            style={{ height: `calc(${rows} * 1.25rem + 0.75rem)` }}
            wrap="off"
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            value={value}
            onChange={(event) => onChange(event.target.value)}
            onBlur={onBlur}
            onScroll={(event) => {
              if (numbers.current !== null) numbers.current.scrollTop = event.currentTarget.scrollTop;
            }}
          />
        </div>
      )}
    </Field>
  );
}

/** What each limit of `Script.LimitExceeded` means, by its `cause` (kn-dev spec p8/42 R16). */
const LIMITS: Readonly<Record<string, string>> = {
  fuel: 'core.flows.scriptLimitFuel',
  memory: 'core.flows.scriptLimitMemory',
  stack: 'core.flows.scriptLimitStack',
  input: 'core.flows.scriptLimitInput',
  output: 'core.flows.scriptLimitOutput',
};

function Result({
  answer,
  onPlace,
}: {
  readonly answer: Evaluation;
  readonly onPlace: (line: number, column: number) => void;
}): ReactNode {
  const t = useT();
  const { error, logs, usage } = answer;
  const limit = error?.name === 'Script.LimitExceeded' ? LIMITS[error.cause] : undefined;
  return (
    <div className="grid gap-2">
      {error === undefined ? null : (
        <div role="alert" data-testid="flow-script-error" className="grid gap-1 rounded-md border border-danger p-2">
          <p className="break-words text-danger text-sm">{limit === undefined ? error.cause : t(limit)}</p>
          <p className="font-mono text-muted-fg text-xs">{error.name}</p>
          {error.line === undefined ? null : (
            <div>
              <Button
                type="button"
                size="sm"
                variant="secondary"
                onClick={() => onPlace(error.line as number, error.column ?? 1)}
              >
                {t('core.flows.scriptGoTo', { line: error.line })}
              </Button>
            </div>
          )}
        </div>
      )}
      {answer.status === 'SUCCEEDED' ? (
        <div className="grid gap-1">
          <p className="font-medium text-sm">{t('core.flows.scriptOutput')}</p>
          <pre
            data-testid="flow-script-output"
            className="max-h-64 overflow-auto rounded-md border border-border bg-muted p-2 text-xs"
          >
            {pretty(answer.output)}
          </pre>
        </div>
      ) : null}
      {logs === undefined || logs.length === 0 ? null : (
        <div className="grid gap-1">
          <p className="font-medium text-sm">{t('core.flows.scriptLogs')}</p>
          <ul
            data-testid="flow-script-logs"
            className="grid max-h-40 gap-0.5 overflow-auto rounded-md border border-border bg-muted p-2 font-mono text-xs"
          >
            {logs.map((line, index) => (
              <li key={index} className="whitespace-pre-wrap break-words">
                {line.level === 'info' ? line.message : `${line.level}: ${line.message}`}
              </li>
            ))}
          </ul>
        </div>
      )}
      {usage === undefined ? null : (
        <p className="text-muted-fg text-xs">{t('core.flows.scriptTook', { time: duration(usage.durationMs) })}</p>
      )}
    </div>
  );
}

/** The `source` of a Run JavaScript step, its check and its trial. */
export function ScriptField({ label, value, parameters, error, onChange }: ParameterEditorProps): ReactNode {
  const t = useT();
  const api = useApi();
  const source = typeof value === 'string' ? value : '';
  const [open, setOpen] = useState(false);
  // What the last check found in `found.source`; an edited text has no finding until its own.
  const [found, setFound] = useState<{ readonly source: string; readonly problem: string | null } | null>(null);
  const [sample, setSample] = useState<string | null>(null);
  const [badSample, setBadSample] = useState(false);
  const [answer, setAnswer] = useState<Evaluation | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState({ error, source });
  // A save's problem is the saved text's: it goes once the text changes.
  if (refused.error !== error) setRefused({ error, source });
  const area = useRef<HTMLTextAreaElement>(null);

  const evaluate = async (attributes: JsonObject): Promise<Evaluation> => {
    const reply = await api.post<{ readonly data: Row<Evaluation> }>(`/api/${FLOW_SCRIPT_EVALUATIONS}`, {
      data: { type: FLOW_SCRIPT_EVALUATIONS, attributes },
    });
    return reply.data.data.attributes;
  };
  const check = async () => {
    if (source.trim() === '' || found?.source === source) return;
    try {
      const checked = await evaluate({ source });
      setFound({ source, problem: checked.error?.cause ?? null });
    } catch {
      // No answer is no finding: Save checks the script again (R29).
    }
  };
  const run = async () => {
    let input: unknown;
    try {
      input = JSON.parse(sample ?? sampleOf(parameters));
      setBadSample(false);
    } catch {
      setBadSample(true);
      return;
    }
    setBusy(true);
    setRefusal(null);
    setAnswer(null);
    try {
      setAnswer(await evaluate({ source, input } as JsonObject));
    } catch (problem) {
      setRefusal(detailOf(problem));
    } finally {
      setBusy(false);
    }
  };
  const problem =
    (found?.source === source ? (found.problem ?? undefined) : undefined) ??
    (refused.source === source ? refused.error : undefined);

  return (
    <div className="grid gap-2">
      <Source
        id="flow-script"
        label={label}
        description={t('core.flows.scriptHint')}
        error={problem}
        value={source}
        rows={Math.min(Math.max(source.split('\n').length + 1, 6), 16)}
        onChange={onChange}
        onBlur={() => void check()}
      />
      <div>
        <Button type="button" size="sm" variant="secondary" testId="flow-script-try" onClick={() => setOpen(true)}>
          {t('core.flows.scriptTry')}
        </Button>
      </div>
      <Dialog
        open={open}
        onOpenChange={(next) => {
          setOpen(next);
          if (!next) void check();
        }}
        title={t('core.flows.scriptTitle')}
        description={t('core.flows.scriptTryHint')}
        testId="flow-script-dialog"
        className="max-h-[90dvh] w-[min(64rem,calc(100vw-2rem))] max-w-none overflow-auto"
        footer={
          <Button
            type="button"
            disabled={busy || source.trim() === ''}
            testId="flow-script-run"
            onClick={() => void run()}
          >
            {t(busy ? 'core.flows.scriptRunning' : 'core.flows.scriptRun')}
          </Button>
        }
      >
        <div className="grid gap-4 md:grid-cols-[3fr_2fr]">
          <Source
            id="flow-script-dialog-source"
            label={label}
            value={source}
            rows={18}
            area={area}
            onChange={onChange}
          />
          <div className="grid min-w-0 content-start gap-3">
            <Field
              id="flow-script-sample"
              label={t('core.flows.scriptSample')}
              error={badSample ? t('core.flows.invalidJson') : undefined}
            >
              {(aria) => (
                <Textarea
                  {...aria}
                  testId="flow-script-sample"
                  rows={8}
                  spellCheck={false}
                  className="font-mono text-xs"
                  value={sample ?? sampleOf(parameters)}
                  onChange={(event) => setSample(event.target.value)}
                />
              )}
            </Field>
            {refusal === null ? null : (
              <p role="alert" className="text-danger text-sm">
                {refusal}
              </p>
            )}
            {answer === null ? null : (
              <Result answer={answer} onPlace={(line, column) => goTo(area.current, line, column)} />
            )}
          </div>
        </div>
      </Dialog>
    </div>
  );
}
