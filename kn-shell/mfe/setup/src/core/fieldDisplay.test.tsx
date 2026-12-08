// kn-dev spec p8/14 R27: `core.fields.display`, a `fields` item's `display` in `kn.config-editor`.
import type { FieldEditorProps } from '@kn/blocks';
import { screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderWithShell } from '../../../../src/testing/shell.tsx';
import { FieldDisplayFieldEditor } from './fieldDisplay.tsx';

const FIELD = { name: 'display', type: 'JSON' } as unknown as FieldEditorProps['field'];

describe('core.fields.display', () => {
  it("edits the form's JSON text for the item's type", async () => {
    const onChange = vi.fn();
    const { user } = renderWithShell(
      <FieldDisplayFieldEditor
        id="display"
        field={FIELD}
        value={JSON.stringify({ format: { kind: 'number' } })}
        onChange={onChange}
        onBlur={vi.fn()}
        disabled={false}
        recordValues={{ fieldType: 'FORMULA', formula: JSON.stringify({ expression: '1', returnType: 'NUMBER' }) }}
      />,
    );
    const kind = await screen.findByTestId('field-display-field-editor-kind');
    expect((kind as HTMLSelectElement).value).toBe('number');
    expect(within(kind).getAllByRole('option')).toHaveLength(8);
    await user.selectOptions(kind, 'percent');
    expect(JSON.parse(onChange.mock.lastCall?.[0] as string)).toEqual({ format: { kind: 'percent' } });
    await user.selectOptions(kind, '');
    expect(onChange).toHaveBeenLastCalledWith('');
  });
});
