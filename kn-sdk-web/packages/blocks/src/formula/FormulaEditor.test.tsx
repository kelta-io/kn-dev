import { FormulaError } from '@kn/formula';
import type { FormulaDefinition, FormulaEnvironmentFieldSchema } from '@kn/sdk';
import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createFakeServer, errorResponse, type FakeRequest, jsonResponse } from '../testing/fakeServer.ts';
import { ALL_ALLOWED } from '../testing/fixtures.ts';
import { sampleServer } from '../testing/harness.tsx';
import { renderBlock } from '../testing/render.tsx';
import { FormulaEditor, type FormulaEditorProps } from './FormulaEditor.tsx';
import { FORMULA_FUNCTIONS } from './functions.ts';

const runtime = vi.hoisted(() => ({
  initialize: vi.fn(),
  compile: vi.fn(),
  evaluate: vi.fn(),
  dispose: vi.fn(),
  programDispose: vi.fn(),
}));
vi.mock('@kn/formula', () => ({
  initializeFormula: runtime.initialize,
  FormulaError: class extends Error {
    constructor(readonly diagnostic: { code: string; message: string; position?: number }) {
      super(diagnostic.message);
    }
    toJSON() {
      return this.diagnostic;
    }
  },
}));

const SCHEMA: FormulaEnvironmentFieldSchema = { Amount: { type: 'NUMBER', nullable: false } };
const VALUES = { Amount: '9007199254740993' };
const LIMITS = { maxExpressionBytes: 65536, maxNesting: 512, maxEvaluationSteps: 1000000, maxOutputBytes: 1048576 };
const ENV = { now: '2026-11-03T00:30:00.123Z', tz: 'America/New_York' };
const ATTRS = {
  valid: true,
  inferredType: 'NUMBER',
  nullable: false,
  fieldRefs: ['Amount'],
  diagnostics: [],
  environment: ENV,
  limits: LIMITS,
  engineVersion: '1.0.0',
  tzdbVersion: '2026e',
  preview: { value: '9007199254740994' },
};

function answer(attributes: object = ATTRS) {
  return jsonResponse(
    201,
    { data: { type: 'formula-checks', id: 'check-1', attributes } },
    { 'Cache-Control': 'no-store' },
  );
}
/** The checks a server got: the editor also reads names once it is used. */
const checks = (server: { readonly requests: readonly FakeRequest[] }) =>
  server.requests.filter((request) => request.path === '/api/formula-checks');
function Host({ fieldId, computedFields }: { fieldId?: string; computedFields?: readonly string[] }) {
  const [value, setValue] = useState<FormulaDefinition>({ expression: 'Amount + 1', returnType: 'NUMBER' });
  return (
    <FormulaEditor
      collectionId="collection-1"
      {...(fieldId === undefined ? {} : { fieldId })}
      {...(computedFields === undefined ? {} : { computedFields })}
      value={value}
      onChange={setValue}
      fieldSchema={SCHEMA}
      sampleValues={VALUES}
    />
  );
}

function Toggle() {
  const [disabled, setDisabled] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setDisabled(true)}>
        Disable editor
      </button>
      <FormulaEditor
        collectionId="collection-1"
        value={{ expression: 'Amount + 1', returnType: 'NUMBER' }}
        onChange={() => {}}
        fieldSchema={SCHEMA}
        disabled={disabled}
      />
    </>
  );
}

beforeEach(() => {
  for (const method of Object.values(runtime)) method.mockReset();
  runtime.compile.mockReturnValue({ dispose: runtime.programDispose });
  runtime.evaluate.mockReturnValue('9007199254740994');
  runtime.initialize.mockResolvedValue({
    metadata: { engineVersion: '1.0.0', tzdbVersion: '2026e' },
    compile: runtime.compile,
    evaluate: runtime.evaluate,
    dispose: runtime.dispose,
  });
});

describe('FormulaEditor', () => {
  it('uses the real transport, keeps WASM lazy and evaluates with the checked environment and budgets', async () => {
    const server = createFakeServer({
      collections: [],
      fieldTypes: [],
      intercept: (request) => (request.path === '/api/formula-checks' ? answer() : undefined),
    });
    const user = userEvent.setup();
    renderBlock(<Host />, { server });
    expect(server.requests).toHaveLength(0);
    expect(runtime.initialize).not.toHaveBeenCalled();
    await user.type(screen.getByRole('textbox', { name: /expression/i }), ' ');
    await user.keyboard('{Backspace}');
    await screen.findByText('Formula is valid');
    expect(checks(server)).toHaveLength(1);
    expect(checks(server)[0]?.body).toEqual({
      data: {
        type: 'formula-checks',
        attributes: {
          expression: 'Amount + 1',
          returnType: 'NUMBER',
          values: VALUES,
        },
        relationships: { collectionId: { data: { type: 'collections', id: 'collection-1' } } },
      },
    });
    expect(runtime.initialize).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await screen.findByText('9007199254740994');
    expect(runtime.initialize).toHaveBeenCalledWith({ limits: LIMITS });
    expect(runtime.compile).toHaveBeenCalledWith('Amount + 1', SCHEMA);
    expect(runtime.evaluate).toHaveBeenCalledWith(expect.anything(), VALUES, ENV);
    expect(runtime.programDispose).toHaveBeenCalledOnce();
    expect(runtime.dispose).toHaveBeenCalledOnce();
  });

  it('locks an existing return type and focuses the exact UTF-16 diagnostic offset', async () => {
    const server = createFakeServer({
      collections: [],
      fieldTypes: [],
      intercept: () =>
        answer({ ...ATTRS, valid: false, diagnostics: [{ code: 'SYNTAX', message: 'Expected operand', position: 3 }] }),
    });
    const user = userEvent.setup();
    renderBlock(<Host fieldId="field-1" />, { server });
    expect(screen.getByLabelText(/result type/i)).toBeDisabled();
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await user.click(await screen.findByRole('button', { name: /Expected operand/ }));
    const input = screen.getByRole('textbox', { name: /expression/i }) as HTMLTextAreaElement;
    expect(input).toHaveFocus();
    expect(input.selectionStart).toBe(3);
    expect(screen.getByRole('button', { name: 'Preview' })).toBeDisabled();
    expect(runtime.initialize).not.toHaveBeenCalled();
    expect(checks(server)[0]?.body).toMatchObject({
      data: { relationships: { fieldId: { data: { type: 'fields', id: 'field-1' } } } },
    });
  });

  it('discards a delayed check after the user changes the expression', async () => {
    let complete: (value: Response) => void = () => {
      throw new Error('request not started');
    };
    const pending = new Promise<Response>((resolve) => {
      complete = resolve;
    });
    const server = createFakeServer({ collections: [], fieldTypes: [], intercept: () => pending });
    const user = userEvent.setup();
    renderBlock(<Host />, { server });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    const input = screen.getByRole('textbox', { name: /expression/i });
    await user.clear(input);
    await user.type(input, 'Amount + 2');
    await act(async () => {
      complete(answer());
      await pending;
    });
    await waitFor(() => expect(screen.queryByText('Formula is valid')).not.toBeInTheDocument());
    expect(input).toHaveValue('Amount + 2');
    expect(runtime.initialize).not.toHaveBeenCalled();
  });

  it('uses authoritative computed-dependency preview instead of trusting caller-supplied output', async () => {
    const computed = ['Amount'];
    const server = createFakeServer({
      collections: [],
      fieldTypes: [],
      intercept: () => answer({ ...ATTRS, preview: { value: 42 } }),
    });
    const user = userEvent.setup();
    renderBlock(<Host computedFields={computed} />, { server });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await screen.findByText('Formula is valid');
    await screen.findByText('42');
    expect(runtime.initialize).not.toHaveBeenCalled();
    expect(runtime.evaluate).not.toHaveBeenCalled();
  });

  it('disposes a late engine initialization after unmount without evaluating stale input', async () => {
    let finish: (value: object) => void = () => {
      throw new Error('initialization not started');
    };
    const pending = new Promise<object>((resolve) => {
      finish = resolve;
    });
    runtime.initialize.mockReturnValue(pending);
    const server = createFakeServer({ collections: [], fieldTypes: [], intercept: () => answer() });
    const user = userEvent.setup();
    const view = renderBlock(<Host />, { server });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await screen.findByText('Formula is valid');
    await waitFor(() => expect(runtime.initialize).toHaveBeenCalledOnce());
    view.unmount();
    await act(async () => {
      finish({ metadata: { engineVersion: '1.0.0', tzdbVersion: '2026e' }, dispose: runtime.dispose });
      await pending;
    });
    expect(runtime.dispose).toHaveBeenCalledOnce();
    expect(runtime.compile).not.toHaveBeenCalled();
    expect(runtime.evaluate).not.toHaveBeenCalled();
  });

  it('retains edits after an unavailable check and refuses an engine-version mismatch', async () => {
    let unavailable = true;
    const server = createFakeServer({
      collections: [],
      fieldTypes: [],
      intercept: () =>
        unavailable
          ? errorResponse(503, 'UNAVAILABLE', 'Unavailable')
          : answer({ ...ATTRS, engineVersion: 'next-engine' }),
    });
    const user = userEvent.setup();
    renderBlock(<Host />, { server });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await screen.findByRole('alert');
    expect(screen.getByRole('textbox', { name: /expression/i })).toHaveValue('Amount + 1');
    unavailable = false;
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await screen.findByText('Formula is valid');
    await screen.findByText('Preview is unavailable');
    expect(runtime.evaluate).not.toHaveBeenCalled();
    expect(runtime.dispose).toHaveBeenCalledOnce();
  });

  it.each(['stale classification', 'missing server preview'])(
    'refuses an unauthoritative local result: %s',
    async (kind) => {
      const attrs = { ...ATTRS, preview: kind === 'stale classification' ? { value: 42 } : undefined };
      const server = createFakeServer({ collections: [], fieldTypes: [], intercept: () => answer(attrs) });
      const user = userEvent.setup();
      renderBlock(<Host />, { server });
      await user.click(screen.getByRole('button', { name: 'Preview' }));
      await screen.findByText('Preview is unavailable');
      expect(screen.queryByTestId('formula-preview')).not.toBeInTheDocument();
      expect(runtime.programDispose).toHaveBeenCalledOnce();
      expect(runtime.dispose).toHaveBeenCalledOnce();
    },
  );

  it('preserves typed null and its matching runtime diagnostic without displaying an error sentinel', async () => {
    const diagnostic = { code: 'DIVISION_BY_ZERO' as const, message: 'Division by zero', position: 7 };
    runtime.evaluate.mockImplementation(() => {
      throw new FormulaError(diagnostic);
    });
    const server = createFakeServer({
      collections: [],
      fieldTypes: [],
      intercept: () => answer({ ...ATTRS, preview: { value: null, error: diagnostic } }),
    });
    const user = userEvent.setup();
    renderBlock(<Host />, { server });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await screen.findByText('Formula is valid');
    const preview = await screen.findByTestId('formula-preview');
    expect(preview.querySelector('output')).toHaveTextContent('null');
    expect(preview).toHaveTextContent('Division by zero');
    expect(preview).not.toHaveTextContent('#ERROR');
    expect(runtime.programDispose).toHaveBeenCalledOnce();
    expect(runtime.dispose).toHaveBeenCalledOnce();
  });

  it('disables an error retry when the editor is subsequently disabled', async () => {
    const server = createFakeServer({
      collections: [],
      fieldTypes: [],
      intercept: () => errorResponse(503, 'UNAVAILABLE', 'Unavailable'),
    });
    const user = userEvent.setup();
    renderBlock(<Toggle />, { server });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    const retry = await screen.findByRole('button', { name: /retry|try again/i });
    await user.click(screen.getByRole('button', { name: 'Disable editor' }));
    expect(retry).toBeDisabled();
    await user.click(retry);
    expect(server.requests).toHaveLength(1);
  });
  it.each([
    { ...ATTRS, valid: 'true' },
    { ...ATTRS, diagnostics: null },
    { ...ATTRS, environment: null },
    { ...ATTRS, preview: { value: { secret: 'not scalar' } } },
  ])('keeps malformed check responses out of the render and preview paths', async (attrs) => {
    const server = createFakeServer({ collections: [], fieldTypes: [], intercept: () => answer(attrs) });
    const user = userEvent.setup();
    renderBlock(<Host />, { server });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    await screen.findByRole('alert');
    expect(screen.queryByTestId('formula-check-result')).not.toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: /expression/i })).toHaveValue('Amount + 1');
    expect(runtime.initialize).not.toHaveBeenCalled();
  });
});

function Draft() {
  const [value, setValue] = useState<FormulaDefinition>({ expression: '', returnType: 'NUMBER' });
  return <FormulaEditor value={value} onChange={setValue} fieldSchema={SCHEMA} />;
}

it('edits a collection draft without dispatching checks or loading preview before collection save', async () => {
  const source = createFakeServer({ collections: [], fieldTypes: [], intercept: () => answer() });
  const user = userEvent.setup();
  renderBlock(<Draft />, { server: source });
  await user.type(screen.getByRole('textbox', { name: /expression/i }), 'Amount + 2');
  expect(screen.getByRole('textbox', { name: /expression/i })).toHaveValue('Amount + 2');
  expect(screen.getByRole('combobox', { name: /result type/i })).not.toBeDisabled();
  expect(screen.queryByRole('button', { name: 'Check formula' })).not.toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Preview' })).toBeDisabled();
  expect(screen.getByText('Save the collection before checking or previewing this expression.')).toBeInTheDocument();
  expect(checks(source)).toHaveLength(0);
  expect(runtime.initialize).not.toHaveBeenCalled();
});

const COLLECTION = { type: 'collections', id: 'collection-1', attributes: { name: 'tasks' } };
/** The sample workspace whose one collection record is `tasks`, with checks answered by `respond`. */
const workspace = (respond: (request: FakeRequest) => Response | Promise<Response> = () => answer()) =>
  sampleServer({
    intercept: (request) => {
      if (request.path === '/api/formula-checks') return respond(request);
      if (request.path === '/api/collections/collection-1') return jsonResponse(200, { data: COLLECTION });
      if (request.path === '/api/collections') return jsonResponse(200, { data: [COLLECTION] });
      return undefined;
    },
  });
function Typed({ initial = '', ...props }: { readonly initial?: string } & Partial<FormulaEditorProps>) {
  const [value, setValue] = useState<FormulaDefinition>({ expression: initial, returnType: 'NUMBER' });
  return (
    <FormulaEditor collectionId="collection-1" value={value} onChange={setValue} fieldSchema={SCHEMA} {...props} />
  );
}
const expression = () => screen.getByRole<HTMLTextAreaElement>('textbox', { name: /expression/i });

describe('writing a formula (kn-dev spec p8/40 R18–R20)', () => {
  it('inserts, completes, checks after a pause, cancels, unsaved collection', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(<Typed />, { server: workspace() });

    // The function list puts the cursor in the first argument, where a field then goes.
    await user.click(screen.getByTestId('formula-insert-function'));
    await user.click(await screen.findByTestId('formula-function-ROUND'));
    await waitFor(() => expect(expression()).toHaveValue('ROUND()'));
    expect(expression().selectionStart).toBe(6);
    await user.click(screen.getByTestId('formula-insert-field'));
    await user.click(await screen.findByTestId('field-binder-row-budget'));
    await waitFor(() => expect(expression()).toHaveValue('ROUND(budget)'));
    expect(expression()).toHaveFocus();
    expect(expression().selectionStart).toBe(12);

    // Typing completes fields, functions and paths.
    await user.clear(expression());
    await user.type(expression(), 'est');
    await screen.findByRole('option', { name: /Estimate/ });
    await user.keyboard('{Enter}');
    expect(expression()).toHaveValue('estimate');
    await user.keyboard(' + own');
    await screen.findByRole('option', { name: /Owner/ });
    await user.keyboard('er.em');
    await user.click(await screen.findByRole('option', { name: /Owner › Email/ }));
    expect(expression()).toHaveValue('estimate + owner.email');
    await user.keyboard(' + isbl');
    await screen.findByRole('option', { name: /ISBLANK/ });
    await user.keyboard('{Tab}');
    expect(expression()).toHaveValue('estimate + owner.email + ISBLANK()');
    expect(expression().selectionStart).toBe(33);

    await waitFor(() =>
      expect(checks(server).at(-1)?.body).toMatchObject({
        data: { attributes: { expression: 'estimate + owner.email + ISBLANK()' } },
      }),
    );
  });

  it('checks once, half a second after the last keystroke, and cancels an older check', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: false });
    try {
      const signals: (AbortSignal | undefined)[] = [];
      const server = workspace((request) => {
        signals.push(request.signal);
        return signals.length === 1 ? new Promise<Response>(() => {}) : answer();
      });
      renderBlock(<Typed initial="1" />, { server });
      const type = (text: string) => fireEvent.change(expression(), { target: { value: text } });
      type('1 +');
      await act(() => vi.advanceTimersByTimeAsync(300));
      type('1 + 1');
      await act(() => vi.advanceTimersByTimeAsync(499));
      expect(checks(server)).toHaveLength(0);
      await act(() => vi.advanceTimersByTimeAsync(1));
      expect(checks(server)).toHaveLength(1);
      expect(signals[0]?.aborted).toBe(false);
      type('1 + 12');
      await act(() => vi.advanceTimersByTimeAsync(0));
      expect(signals[0]?.aborted).toBe(true);
      await act(() => vi.advanceTimersByTimeAsync(600));
      expect(checks(server)).toHaveLength(2);
      expect(screen.getByText('Formula is valid')).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('underlines a problem where the server places it', async () => {
    const user = userEvent.setup();
    const server = workspace(() =>
      answer({
        ...ATTRS,
        valid: false,
        diagnostics: [{ code: 'UNKNOWN_FIELD', message: 'Unknown field', position: 4 }],
        preview: undefined,
      }),
    );
    renderBlock(<Typed initial="1 + tota" />, { server });
    await user.type(expression(), 'l');
    await screen.findByRole('button', { name: /Unknown field/ });
    expect(screen.getByTestId('formula-problems').querySelector('.underline')).toHaveTextContent('total');
    expect(expression()).toHaveAttribute('aria-invalid', 'true');
    expect(expression()).toHaveAccessibleDescription(/Unknown field/);
  });

  it('an unsaved collection offers its draft’s fields and checks nothing', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(<Draft />, { server: workspace() });
    await user.click(screen.getByTestId('formula-insert-field'));
    await user.click(await screen.findByTestId('field-binder-row-Amount'));
    await waitFor(() => expect(expression()).toHaveValue('Amount'));
    expect(screen.getByText('Save the collection before checking or previewing this expression.')).toBeInTheDocument();
    expect(checks(server)).toHaveLength(0);
  });

  it('paths expand only where the surface reads them', async () => {
    const user = userEvent.setup();
    const refused = renderBlock(<Typed usedBy="applicable-when" />, { server: workspace() });
    await user.click(screen.getByTestId('formula-insert-field'));
    await screen.findByTestId('field-binder-row-owner');
    expect(screen.queryByTestId('field-binder-toggle-owner')).not.toBeInTheDocument();
    expect(screen.getByText('Fields of linked records cannot be used here.')).toBeInTheDocument();
    refused.unmount();

    const { server } = renderBlock(<Typed usedBy="validation-rule" initial="owner.nam" />, { server: workspace() });
    await user.click(screen.getByTestId('formula-insert-field'));
    await screen.findByTestId('field-binder-toggle-owner');
    await user.keyboard('{Escape}');
    await user.type(expression(), 'e');
    // R50: the stored value does not follow the linked record.
    expect(screen.getByTestId('formula-related-note')).toBeInTheDocument();
    await waitFor(() => expect(checks(server)).toHaveLength(1));
    expect(checks(server)[0]?.body).toMatchObject({ data: { attributes: { usedBy: 'validation-rule' } } });
  });

  it('offers only the functions the surface runs', async () => {
    const limited = FORMULA_FUNCTIONS.find((entry) => entry.availableOn?.includes('display-rule') === false);
    if (limited === undefined) throw new Error('the catalog limits no function');
    const user = userEvent.setup();
    renderBlock(<Typed usedBy="display-rule" />, { server: workspace() });
    await user.click(screen.getByTestId('formula-insert-function'));
    await screen.findByTestId('formula-function-IF');
    expect(screen.queryByTestId(`formula-function-${limited.name}`)).not.toBeInTheDocument();
  });

  it('no entry without CUSTOMIZE_APPLICATION', () => {
    renderBlock(<Typed initial="1" />, { permissions: { ...ALL_ALLOWED, systemPermissions: {} } });
    expect(screen.queryByTestId('formula-editor')).not.toBeInTheDocument();
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
  });
});

describe('report-value (kn-dev spec p11/04 R15)', () => {
  it('names and check: the values by their words, the problems its caller gives, and no request of its own', async () => {
    const server = sampleServer();
    const onChange = vi.fn();
    renderBlock(
      <FormulaEditor
        usedBy="report-value"
        value={{ expression: 'amount', returnType: 'NUMBER' }}
        onChange={onChange}
        fieldSchema={{ amount: { type: 'NUMBER', nullable: true } }}
        fieldLabels={{ amount: 'Total of Amount' }}
        problems={['A value reads only the ones before it.']}
      />,
      // No CUSTOMIZE_APPLICATION: writing a report does not need it.
      { server, permissions: { ...ALL_ALLOWED, systemPermissions: {} } } as never,
    );
    const input = screen.getByRole('textbox');
    expect(input).toBeInvalid();
    expect(input).toHaveAccessibleDescription(/A value reads only the ones before it\./);
    fireEvent.change(input, { target: { value: 'amount / 2' } });
    expect(onChange).toHaveBeenCalledWith({ expression: 'amount / 2', returnType: 'NUMBER' });
    fireEvent.click(screen.getByTestId('formula-insert-field'));
    expect(await screen.findByText('Total of Amount')).toBeInTheDocument();
    expect(checks(server)).toHaveLength(0);
  });
});
