import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { AddCountriesButton } from './picklist/countries.tsx';
import { createFakeServer } from './testing/fakeServer.ts';
import { FakeBlocks } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/AddCountriesButton',
  meta: { components: ['kn.add-countries-button'] },
} satisfies StoryDefault;

interface Value {
  readonly value: string;
  readonly label?: string;
  readonly icon?: string;
}

function Holder({ start, disabled = false }: { readonly start: readonly Value[]; readonly disabled?: boolean }) {
  const [values, setValues] = useState<readonly Value[]>(start);
  return (
    <FakeBlocks server={createFakeServer({ fieldTypes: [], collections: [] })}>
      <div className="flex flex-col gap-2 p-4">
        <AddCountriesButton values={values} onChange={setValues} disabled={disabled} />
        <output data-testid="countries-count">{values.length}</output>
      </div>
    </FakeBlocks>
  );
}

export const Default: Story = () => <Holder start={[{ value: 'DE', label: 'Deutschland' }]} />;

export const Empty: Story = () => <Holder start={[]} />;

export const Disabled: Story = () => <Holder start={[]} disabled />;
