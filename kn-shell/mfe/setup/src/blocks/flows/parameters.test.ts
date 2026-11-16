import { describe, expect, it } from 'vitest';
import type { JsonObject } from './document.ts';
import {
  formValue,
  isPathField,
  parameterSchema,
  pathOf,
  setFieldMode,
  setPath,
  type Tool,
  usableFrom,
  withPathFields,
} from './parameters.ts';

const invoke: Tool = {
  key: 'flow.invoke',
  displayName: 'Run a flow',
  kind: 'core',
  inputSchema: { type: 'object', properties: { flow: { type: 'string' }, input: { type: 'object' } } },
  outputSchema: { type: 'object', properties: { total: { type: 'number' } } },
  retry: { maxRetries: 3 },
  timeoutSeconds: 30,
};

describe('parameters', () => {
  it('a path field writes a .$ key at its depth and back', () => {
    let parameters: JsonObject = { flow: 'sub', input: { n: 1 } };
    parameters = setFieldMode(parameters, '/input', 'path');
    expect(parameters).toEqual({ flow: 'sub', 'input.$': '' });
    parameters = setPath(parameters, '/input', '$.input');
    expect(isPathField(parameters, '/input')).toBe(true);
    expect(pathOf(parameters, '/input')).toBe('$.input');
    expect(formValue(parameters)).toEqual({ flow: 'sub' });
    expect(withPathFields({ flow: 'other' }, parameters)).toEqual({ flow: 'other', 'input.$': '$.input' });
    const nested = setPath(
      setFieldMode({ attributes: { name: 'x' } }, '/attributes/name', 'path'),
      '/attributes/name',
      '$.input.name',
    );
    expect(nested).toEqual({ attributes: { 'name.$': '$.input.name' } });
    expect(withPathFields({ attributes: { size: 2 } }, nested)).toEqual({
      attributes: { size: 2, 'name.$': '$.input.name' },
    });
    expect(setFieldMode(parameters, '/input', 'value')).toEqual({ flow: 'sub' });
  });

  it("a subflow tool's form is its flow's input schema", () => {
    const subflow: Tool = { key: 'tenant.notify', displayName: 'Notify', kind: 'flow', flow: 'notify' };
    const schema = { type: 'object', properties: { who: { type: 'string' } } };
    expect(parameterSchema(subflow, [{ name: 'notify', inputSchema: schema }])).toBe(schema);
    expect(parameterSchema(subflow, [])).toBeNull();
    expect(parameterSchema(invoke, [])).toBe(invoke.inputSchema);
    expect(usableFrom({ ...invoke, triggerTypes: ['record'] }, 'manual')).toBe(false);
    expect(usableFrom({ ...invoke, triggerTypes: [] }, 'manual')).toBe(true);
  });

  it('placeholders are not written', () => {
    // The tool's retry and timeout are shown as placeholders: nothing in the form value or the
    // parameters carries them.
    const parameters = withPathFields(formValue({ flow: 'sub' }), { flow: 'sub' });
    expect(parameters).toEqual({ flow: 'sub' });
    expect(JSON.stringify(parameters)).not.toContain('maxRetries');
  });
});
