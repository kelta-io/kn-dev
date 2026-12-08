// kn-dev spec p8/14 R28: `core.global-picklists.values`, a global picklist's `values` in
// `kn.config-editor` as picklist rows with Add countries, merged by value.
import type { FieldEditorProps } from '@kn/blocks';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderWithShell } from '../../../../src/testing/shell.tsx';
import { GlobalPicklistValuesEditor } from './globalPicklistValues.tsx';

const FIELD = { name: 'values', type: 'JSON' } as unknown as FieldEditorProps['field'];

describe('core.global-picklists.values', () => {
  it("edits the form's JSON text and adds countries merged by value", async () => {
    const onChange = vi.fn();
    const onBlur = vi.fn();
    const { user } = renderWithShell(
      <GlobalPicklistValuesEditor
        id="values"
        field={FIELD}
        value={JSON.stringify([{ value: 'DE', label: 'Deutschland' }])}
        onChange={onChange}
        onBlur={onBlur}
        disabled={false}
        recordValues={{}}
      />,
    );
    expect((document.getElementById('picklist-0-label') as HTMLInputElement | null)?.value).toBe('Deutschland');
    await user.click(screen.getByTestId('picklist-add-countries'));
    await waitFor(() => expect(onChange).toHaveBeenCalledOnce());
    expect(onBlur).toHaveBeenCalledOnce();
    const values = JSON.parse(onChange.mock.calls[0]?.[0] as string) as { value: string }[];
    expect(values[0]).toEqual({ value: 'DE', label: 'Deutschland' });
    expect(values.filter((option) => option.value === 'DE')).toHaveLength(1);
    expect(values.find((option) => option.value === 'FR')).toEqual({ value: 'FR', label: 'France', icon: 'flag:fr' });
  });

  it('reads text that is no array as no rows', () => {
    renderWithShell(
      <GlobalPicklistValuesEditor
        id="values"
        field={FIELD}
        value="{not json"
        onChange={vi.fn()}
        onBlur={vi.fn()}
        disabled={false}
        recordValues={{}}
      />,
    );
    expect(document.getElementById('picklist-0-value')).toBeNull();
    expect(screen.getByTestId('picklist-add-countries')).toBeTruthy();
  });
});
