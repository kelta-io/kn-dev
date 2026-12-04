import type { CollectionSchemaField } from '@kn/sdk';
import { createTranslate } from '@kn/ui';
import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { expect, it, vi } from 'vitest';
import { FieldControl } from './FieldControl.tsx';
import { FieldValue } from './FieldValue.tsx';
import { type ControlValue, fromControlValue, toControlValue } from './fields.ts';
import { blocksMessages } from './messages.ts';
import { RecordForm } from './RecordForm.tsx';
import { field, TASK_RECORDS, TASKS } from './testing/fixtures.ts';
import { ROUTES, sampleServer } from './testing/harness.tsx';
import { renderBlock } from './testing/render.tsx';

const options = [
  { value: 'DE', label: 'Germany' },
  { value: 'FR', label: 'France' },
  { value: 'US', label: 'United States' },
  { value: 'old', label: 'Historical', active: false },
];
function Control({
  definition,
  initial,
  changed,
  region,
}: {
  definition: CollectionSchemaField;
  initial: ControlValue;
  changed: (value: ControlValue) => void;
  region?: string;
}) {
  const [value, setValue] = useState(initial);
  return (
    <FieldControl
      id="pick"
      field={definition}
      value={value}
      recordValues={{ region }}
      onChange={(next) => {
        setValue(next);
        changed(next);
      }}
    />
  );
}

it('offers active scalar options in metadata order and retains the historical label', async () => {
  const changed = vi.fn();
  renderBlock(
    <Control
      definition={field('state', 'PICKLIST', { picklist: { values: options } })}
      initial="old"
      changed={changed}
    />,
  );
  const control = await screen.findByRole('combobox');
  expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
    'Select a value',
    'Germany',
    'France',
    'United States',
    'Historical',
  ]);
  expect(screen.getByRole('option', { name: 'Historical' })).toBeDisabled();
  await userEvent.selectOptions(control, 'FR');
  expect(changed).toHaveBeenLastCalledWith('FR');
});

it('filters dependent choices without clearing retained values and preserves array order', async () => {
  const changed = vi.fn();
  const definition = field('tags', 'MULTI_PICKLIST', {
    picklist: { values: options, dependency: { field: 'region', mapping: { EU: ['DE', 'FR'], NA: ['US'] } } },
  });
  renderBlock(<Control definition={definition} initial={['old']} region="EU" changed={changed} />);
  await screen.findByRole('checkbox', { name: 'Germany' });
  expect(screen.queryByRole('checkbox', { name: 'United States' })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole('checkbox', { name: 'Germany' }));
  expect(changed).toHaveBeenLastCalledWith(['old', 'DE']);
  await userEvent.click(screen.getByRole('checkbox', { name: 'Historical' }));
  expect(changed).toHaveBeenLastCalledWith(['DE']);
  expect(screen.queryByRole('checkbox', { name: 'Historical' })).not.toBeInTheDocument();
});

it('unrestricted multi values retain exact commas and Unicode without inserting source options', async () => {
  const changed = vi.fn();
  renderBlock(
    <Control
      definition={field('tags', 'MULTI_PICKLIST', { picklist: { values: [], restricted: false } })}
      initial={[]}
      changed={changed}
    />,
  );
  await userEvent.type(await screen.findByRole('textbox', { name: 'New value' }), 'a,b 自由');
  await userEvent.click(screen.getByRole('button', { name: 'Add' }));
  expect(changed).toHaveBeenLastCalledWith(['a,b 自由']);
  expect(screen.getByRole('checkbox', { name: 'a,b 自由' })).toBeChecked();
});

it('displays inactive labels and unknown unrestricted strings; multi conversion stays native', async () => {
  const definition = field('tags', 'MULTI_PICKLIST', { picklist: { values: options, restricted: false } });
  renderBlock(<FieldValue field={definition} value={['old', 'free']} testId="value" />);
  const shown = await screen.findByTestId('value');
  expect([...shown.querySelectorAll('[data-tone]')].map((badge) => badge.textContent)).toEqual(['Historical', 'free']);
  expect(toControlValue('multi_picklist', ['FR', 'DE'])).toEqual(['FR', 'DE']);
  expect(fromControlValue(definition, 'multi_picklist', ['FR', 'DE'], createTranslate(blocksMessages))).toEqual({
    ok: true,
    value: ['FR', 'DE'],
  });
});

it('dependent forms read controller defaults and stored values even when the controller is not editable', async () => {
  const region = field('region', 'PICKLIST', {
    systemMaintained: true,
    default: 'EU',
    picklist: { values: [{ value: 'EU' }, { value: 'NA' }] },
  });
  const country = field('country', 'PICKLIST', {
    picklist: { values: options, dependency: { field: 'region', mapping: { EU: ['DE', 'FR'], NA: ['US'] } } },
  });
  const server = sampleServer({
    collections: [
      {
        schema: { ...TASKS, fields: [...TASKS.fields, region, country] },
        records: TASK_RECORDS.map((record) => ({
          ...record,
          attributes: { ...record.attributes, region: 'NA', country: 'US' },
        })),
      },
    ],
  });
  const created = renderBlock(<RecordForm collection="tasks" routes={ROUTES} />, { server });
  expect(await screen.findByRole('option', { name: 'Germany' })).toBeInTheDocument();
  expect(screen.queryByRole('option', { name: 'United States' })).not.toBeInTheDocument();
  expect(screen.queryByTestId('field-region')).not.toBeInTheDocument();
  created.unmount();
  renderBlock(<RecordForm collection="tasks" id={TASK_RECORDS[0]?.id} routes={ROUTES} />, { server });
  expect(await screen.findByRole('option', { name: 'United States' })).toBeInTheDocument();
  expect(screen.queryByRole('option', { name: 'Germany' })).not.toBeInTheDocument();
});

// Kn-dev spec ops/ui-ledger C5: a value's `tone` draws a tinted badge; its free `color` only the dot.
it('tone draws a tinted badge', async () => {
  const definition = field('stage', 'PICKLIST', {
    picklist: {
      values: [
        { value: 'won', label: 'Won', tone: 'success' },
        { value: 'odd', label: 'Odd' },
      ],
    },
  });
  const { unmount } = renderBlock(<FieldValue field={definition} value="won" testId="won" />);
  const won = (await screen.findByTestId('won')).querySelector('[data-tone]');
  expect(won).toHaveAttribute('data-tone', 'success');
  expect(won?.className).toContain('tone-success');
  expect(won).toHaveTextContent('Won');
  unmount();
  renderBlock(<FieldValue field={definition} value="odd" testId="odd" />);
  expect((await screen.findByTestId('odd')).querySelector('[data-tone]')).toHaveAttribute('data-tone', 'neutral');
});

it('color draws a dot only', async () => {
  const definition = field('stage', 'PICKLIST', {
    picklist: { values: [{ value: 'hot', label: 'Hot', color: '#ff0000' }] },
  });
  renderBlock(<FieldValue field={definition} value="hot" testId="hot" />);
  const shown = await screen.findByTestId('hot');
  const badge = shown.querySelector('[data-tone]');
  // The tint and the text stay the neutral tone's; the color reaches only the dot.
  expect(badge).toHaveAttribute('data-tone', 'neutral');
  expect(badge?.className).toContain('[&>span:first-child]:bg-[var(--kn-dot)]');
  expect(shown.querySelector('[data-color]')).toHaveAttribute('data-color', '#ff0000');
  expect(badge?.getAttribute('style')).toBeNull();
});
