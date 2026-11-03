import { fireEvent, screen } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { renderWithShell } from '../../../../src/testing/shell.tsx';
import { FormulaSamples } from './FormulaSamples.tsx';

function setup() {
  const onChange = vi.fn();
  renderWithShell(
    <FormulaSamples
      schema={{
        Amount: { type: 'NUMBER' },
        Label: { type: 'TEXT' },
        Details: { type: 'JSON' },
        Total: { type: 'NUMBER' },
      }}
      computed={['Total']}
      onChange={onChange}
    />,
  );
  return { onChange, input: screen.getByRole('textbox', { name: 'Preview sample values (JSON)' }) };
}

const SAMPLE_SCHEMA = { Amount: { type: 'NUMBER' as const } };
const NO_COMPUTED: readonly string[] = [];
const BECAME_COMPUTED = ['Amount'];
function MetadataChange({
  onChange,
}: {
  onChange: (values: Readonly<Record<string, unknown>>, valid: boolean) => void;
}) {
  const [computed, setComputed] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setComputed(true)}>
        Refresh metadata
      </button>
      <FormulaSamples schema={SAMPLE_SCHEMA} computed={computed ? BECAME_COMPUTED : NO_COMPUTED} onChange={onChange} />
    </>
  );
}

describe('formula preview samples', () => {
  it('retains decimal strings exactly in caller-supplied samples', () => {
    const { onChange, input } = setup();
    fireEvent.change(input, { target: { value: '{"Amount":"9007199254740993.123456789","Label":"Budget"}' } });
    expect(onChange).toHaveBeenLastCalledWith({ Amount: '9007199254740993.123456789', Label: 'Budget' }, true);
    expect(input).not.toHaveAttribute('aria-invalid', 'true');
  });

  it.each(['{"Amount":9007199254740993}', '{"Total":"42"}', '{"Missing":true}', '[]', '{bad'])(
    'preserves an invalid draft and blocks using it: %s',
    (value) => {
      const { onChange, input } = setup();
      fireEvent.change(input, { target: { value } });
      expect(input).toHaveValue(value);
      expect(input).toHaveAttribute('aria-invalid', 'true');
      expect(onChange).toHaveBeenLastCalledWith({}, false);
      fireEvent.change(input, { target: { value: '{"Amount":null}' } });
      expect(onChange).toHaveBeenLastCalledWith({ Amount: null }, true);
      expect(input).not.toHaveAttribute('aria-invalid', 'true');
    },
  );
  it('revalidates the existing draft when a source becomes computed', () => {
    const onChange = vi.fn();
    renderWithShell(<MetadataChange onChange={onChange} />);
    const input = screen.getByTestId('formula-samples');
    fireEvent.change(input, { target: { value: '{"Amount":"42"}' } });
    expect(onChange).toHaveBeenLastCalledWith({ Amount: '42' }, true);
    fireEvent.click(screen.getByRole('button', { name: 'Refresh metadata' }));
    expect(onChange).toHaveBeenLastCalledWith({}, false);
    expect(input).toHaveAttribute('aria-invalid', 'true');
    expect(input).toHaveValue('{"Amount":"42"}');
  });
  it.each([
    '{"Details":{"n":9007199254740993}}',
    '{"Details":[0.10000000000000001]}',
    '{"Details":{"n":1e400}}',
    '{"Details":{"n":1e-400}}',
  ])('refuses numeric precision loss in nested JSON: %s', (value) => {
    const { onChange, input } = setup();
    fireEvent.change(input, { target: { value } });
    expect(input).toHaveValue(value);
    expect(input).toHaveAttribute('aria-invalid', 'true');
    expect(onChange).toHaveBeenLastCalledWith({}, false);
  });

  it('accepts wire-exact JSON numbers across decimal/exponent spelling and zero', () => {
    const { onChange, input } = setup();
    fireEvent.change(input, { target: { value: '{"Details":[1.20,1e3,0.1,-0,9007199254740992]}' } });
    expect(onChange).toHaveBeenLastCalledWith({ Details: [1.2, 1000, 0.1, -0, 9007199254740992] }, true);
    expect(input).not.toHaveAttribute('aria-invalid', 'true');
  });
});
