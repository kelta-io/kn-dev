// kn-dev spec p8/14 R28: Add countries fills a picklist's values from kn-protocol's country list,
// merged by value. The spec's test map names it under `@kn/blocks`; the editor is the setup
// bundle's, so the test sits beside it (the merge itself: `@kn/blocks` `picklist/countries.test.tsx`).
import type { PicklistOptions } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { renderWithShell } from '../../../../src/testing/shell.tsx';
import { PicklistEditor } from './PicklistEditor.tsx';

function Harness({
  initial,
  onValue,
}: {
  readonly initial: PicklistOptions;
  readonly onValue: (value: PicklistOptions) => void;
}): ReactNode {
  const [value, setValue] = useState(initial);
  return (
    <PicklistEditor
      value={value}
      onChange={(next) => {
        setValue(next);
        onValue(next);
      }}
    />
  );
}

describe('PicklistEditor', () => {
  it('add countries merges by value', async () => {
    const onValue = vi.fn();
    const { user } = renderWithShell(
      <Harness
        initial={{
          values: [
            { value: 'DE', label: 'Deutschland', icon: 'house' },
            { value: 'elsewhere', label: 'Elsewhere' },
          ],
          restricted: true,
        }}
        onValue={onValue}
      />,
    );
    await user.click(screen.getByTestId('picklist-add-countries'));
    await waitFor(() => expect(onValue).toHaveBeenCalledOnce());
    const next = onValue.mock.calls[0]?.[0] as PicklistOptions;
    expect(next.restricted).toBe(true);
    const values = next.values ?? [];
    // The values already there keep their place, label and icon; each country comes once.
    expect(values.slice(0, 2)).toEqual([
      { value: 'DE', label: 'Deutschland', icon: 'house' },
      { value: 'elsewhere', label: 'Elsewhere' },
    ]);
    expect(values.filter((option) => option.value === 'DE')).toHaveLength(1);
    expect(values.find((option) => option.value === 'JP')).toEqual({ value: 'JP', label: 'Japan', icon: 'flag:jp' });
    expect(values.length).toBeGreaterThan(240);

    // A second click adds nothing new.
    await user.click(screen.getByTestId('picklist-add-countries'));
    await waitFor(() => expect(onValue).toHaveBeenCalledTimes(2));
    expect((onValue.mock.lastCall?.[0] as PicklistOptions | undefined)?.values).toHaveLength(values.length);
  });
});
