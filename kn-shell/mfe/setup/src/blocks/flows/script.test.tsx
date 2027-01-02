import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import { jsonApi } from '../../../../../src/testing/shell.tsx';
import { renderPart } from '../../testing.tsx';
import { addState, type JsonObject, machineAt } from './document.ts';
import { editorOf } from './editors.ts';
import { Inspector } from './Inspector.tsx';
import type { Tool } from './parameters.ts';
import { sampleOf, scriptStep } from './script.tsx';

const TOOL: Tool = {
  key: 'script.run',
  displayName: 'Run JavaScript',
  kind: 'core',
  configEditor: 'core.flows.script',
  inputSchema: {
    type: 'object',
    required: ['source', 'input'],
    properties: { source: { type: 'string', title: 'Script', 'x-kn-literal': true }, input: { title: 'Input' } },
  },
};

const step = (source: string): JsonObject => ({
  startAt: 'Sum',
  states: { Sum: { type: 'task', tool: 'script.run', parameters: { source, 'input.$': '$' }, end: true } },
});

type Body = { readonly data: { readonly attributes: JsonObject } };

/** The inspector of `Sum`; `answer` answers each evaluation, whose attributes `asked` keeps. */
function render(source: string, answer: (asked: JsonObject) => JsonObject, tool = TOOL, errors = {}) {
  let current = step(source);
  const asked: JsonObject[] = [];
  function Host() {
    const [definition, setDefinition] = useState(current);
    current = definition;
    return (
      <Inspector
        definition={definition}
        path={[]}
        machine={machineAt(definition, [])}
        name="Sum"
        tools={[tool]}
        flows={[]}
        suggestions={[]}
        errors={errors}
        onDefinition={setDefinition}
        onRename={() => undefined}
        onSetStart={() => undefined}
        onDelete={() => undefined}
        onOpen={() => undefined}
      />
    );
  }
  renderPart(<Host />, {
    api: {
      'POST /api/flow-script-evaluations': ({ body }) => {
        const { attributes } = (body as Body).data;
        asked.push(attributes);
        return jsonApi(201, { data: { type: 'flow-script-evaluations', id: 'fse_1', attributes: answer(attributes) } });
      },
    },
  });
  const parameters = () => machineAt(current, []).states.Sum?.parameters as JsonObject;
  return { asked, parameters };
}

const GOOD = 'export default (state) => state.input';
const BAD = {
  status: 'FAILED',
  error: { name: 'Script.Invalid', cause: 'SyntaxError: unexpected token (line 2, column 11)', line: 2, column: 11 },
};

describe('the editor table', () => {
  it('an unknown configEditor gets the generated form', async () => {
    expect(editorOf({ ...TOOL, configEditor: 'acme.editor' })).toBeUndefined();
    expect(editorOf({ ...TOOL, configEditor: 'toString' })).toBeUndefined();
    render(GOOD, () => ({ status: 'VALID' }), { ...TOOL, configEditor: 'acme.editor' });
    expect(await screen.findByLabelText(/^Script/)).toHaveValue(GOOD);
    expect(screen.queryByTestId('flow-script-try')).toBeNull();
    // R3 holds whatever draws the field.
    expect(screen.queryByTestId('flow-param-mode-/source')).toBeNull();
    expect(screen.getByTestId('flow-param-mode-/input')).toBeInTheDocument();
  });
});

describe('a new script step', () => {
  it('starts with a script, the whole state and a result path, in one edit', () => {
    const definition = { startAt: 'Done', states: { Done: { type: 'succeed' } } };
    const added = addState(definition, [], 'task', { tool: TOOL.key, start: editorOf(TOOL)?.start });
    expect(added.name).toBe('Task1');
    const state = machineAt(added.definition, []).states.Task1 as JsonObject;
    expect(state).toMatchObject({ tool: 'script.run', resultPath: '$.task1', parameters: { 'input.$': '$' } });
    expect((state.parameters as JsonObject).source).toContain('export default');
  });

  it('a name that is no path member still gives a path', () => {
    expect(scriptStep('2nd try').resultPath).toBe('$._2nd_try');
  });
});

describe('the script field', () => {
  it('is checked when it loses focus, without running, and shows the problem', async () => {
    const { asked, parameters } = render(GOOD, () => BAD);
    const field = await screen.findByTestId('flow-script-source');
    expect(screen.queryByTestId('flow-param-mode-/source')).toBeNull();
    fireEvent.change(field, { target: { value: 'export default () => {\n  return (;\n}' } });
    fireEvent.blur(field);
    expect(await screen.findByText(/unexpected token \(line 2/)).toBeInTheDocument();
    expect(asked).toEqual([{ source: 'export default () => {\n  return (;\n}' }]);
    expect(parameters().source, 'a problem does not block the draft').toContain('return (;');
    // The finding is that text's: another one has none until its own check.
    fireEvent.change(field, { target: { value: GOOD } });
    expect(screen.queryByText(/unexpected token/)).toBeNull();
  });

  it('Tab leaves the field', async () => {
    render(GOOD, () => ({ status: 'VALID' }));
    const field = await screen.findByTestId('flow-script-source');
    await userEvent.click(field);
    await userEvent.tab();
    expect(field).not.toHaveFocus();
    expect(field).toHaveValue(GOOD);
  });

  it("shows a refused save's problem until the text changes", async () => {
    render(GOOD, () => ({ status: 'VALID' }), TOOL, { '/parameters/source': 'The script has no default export.' });
    expect(await screen.findByText('The script has no default export.')).toBeInTheDocument();
    fireEvent.change(screen.getByTestId('flow-script-source'), { target: { value: `${GOOD};` } });
    expect(screen.queryByText('The script has no default export.')).toBeNull();
  });
});

describe('edit and try', () => {
  const open = async () => {
    await userEvent.click(await screen.findByTestId('flow-script-try'));
    return within(await screen.findByTestId('flow-script-dialog'));
  };

  it('runs the text as it stands on the sample and shows what it gives', async () => {
    const { asked, parameters } = render(GOOD, () => ({
      status: 'SUCCEEDED',
      output: { total: 8 },
      logs: [
        { level: 'info', message: 'two lines' },
        { level: 'warn', message: 'careful' },
      ],
      usage: { fuel: 10, memoryBytes: 10, durationMs: 3 },
    }));
    const dialog = await open();
    expect(JSON.parse((dialog.getByTestId('flow-script-sample') as HTMLTextAreaElement).value)).toEqual({
      input: {},
      trigger: {},
      run: {},
    });
    fireEvent.change(dialog.getByTestId('flow-script-source'), { target: { value: `${GOOD}.n` } });
    fireEvent.change(dialog.getByTestId('flow-script-sample'), { target: { value: '{"input": {"n": 4}}' } });
    await userEvent.click(dialog.getByTestId('flow-script-run'));
    expect(JSON.parse((await dialog.findByTestId('flow-script-output')).textContent ?? '')).toEqual({ total: 8 });
    expect(asked).toEqual([{ source: `${GOOD}.n`, input: { input: { n: 4 } } }]);
    expect(dialog.getByTestId('flow-script-logs')).toHaveTextContent('two lines');
    expect(dialog.getByTestId('flow-script-logs')).toHaveTextContent('warn: careful');
    expect(parameters().source).toBe(`${GOOD}.n`);
  });

  it("goes to an error's line", async () => {
    const source = 'export default () => {\n  return (;\n}';
    render(source, () => BAD);
    const dialog = await open();
    await userEvent.click(dialog.getByTestId('flow-script-run'));
    await userEvent.click(within(await dialog.findByTestId('flow-script-error')).getByRole('button'));
    const field = dialog.getByTestId('flow-script-source') as HTMLTextAreaElement;
    await waitFor(() => expect(field).toHaveFocus());
    expect(field.selectionStart).toBe(source.indexOf(';'));
  });

  it('says in words which limit stopped the script', async () => {
    render(GOOD, () => ({ status: 'FAILED', error: { name: 'Script.LimitExceeded', cause: 'fuel' } }));
    const dialog = await open();
    await userEvent.click(dialog.getByTestId('flow-script-run'));
    const error = await dialog.findByTestId('flow-script-error');
    expect(error).toHaveTextContent('Look for a loop that never ends');
    expect(error).toHaveTextContent('Script.LimitExceeded');
  });

  it('a sample that is no JSON runs nothing', async () => {
    const { asked } = render(GOOD, () => ({ status: 'VALID' }));
    const dialog = await open();
    fireEvent.change(dialog.getByTestId('flow-script-sample'), { target: { value: '{' } });
    await userEvent.click(dialog.getByTestId('flow-script-run'));
    expect(await dialog.findByText(/not valid JSON/)).toBeInTheDocument();
    expect(asked).toEqual([]);
  });

  it('the sample follows what the step hands the script', () => {
    expect(JSON.parse(sampleOf({ input: [1, 2] }))).toEqual([1, 2]);
    expect(JSON.parse(sampleOf({ 'input.$': '$.input' }))).toEqual({});
  });
});
