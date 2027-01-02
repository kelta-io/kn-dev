import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { edited, FilterEditor, type FilterField, type FilterTestIds, type FilterTree } from './filter/index.ts';
import { type Condition, FilterBuilder } from './index.ts';
import { dealsServer, FakeBlocks } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/FilterBuilder',
  meta: { components: ['kn.filter-builder'] },
} satisfies StoryDefault;

export const Empty: Story = () => {
  const [server] = useState(() => dealsServer());
  const [value, setValue] = useState<Condition[]>([]);
  return (
    <FakeBlocks server={server}>
      <div className="flex flex-col gap-2 p-4 text-fg">
        <FilterBuilder collection="deals" value={value} onChange={setValue} />
        <output>{JSON.stringify(value)}</output>
      </div>
    </FakeBlocks>
  );
};

export const WithConditions: Story = () => {
  const [server] = useState(() => dealsServer());
  return (
    <FakeBlocks server={server}>
      <div className="p-4">
        <FilterBuilder
          collection="deals"
          value={[
            { field: 'stage', op: 'in', value: ['open', 'won'] },
            { field: 'amount', op: 'gte', value: 15 },
          ]}
        />
      </div>
    </FakeBlocks>
  );
};

/** What the builder cannot write is shown as it is stored: a field that is gone, a month from today. */
export const StoredConditions: Story = () => {
  const [server] = useState(() => dealsServer());
  return (
    <FakeBlocks server={server}>
      <div className="p-4">
        <FilterBuilder
          collection="deals"
          value={[
            { field: 'removed', op: 'eq', value: 'x' },
            { field: 'dueAt', op: 'gte', value: { $today: 'P1M' } },
          ]}
        />
      </div>
    </FakeBlocks>
  );
};

const FIELDS: readonly FilterField[] = [
  { path: 'name', label: 'Name', type: 'text', operators: ['icontains', 'eq', 'in'] },
  { path: 'size', label: 'Size', type: 'number', operators: ['gt', 'in', 'isnull'] },
  {
    path: 'tags',
    label: 'Tags',
    type: 'picklist',
    operators: ['eq', 'containsAny'],
    many: true,
    options: [
      { value: 'new', label: 'New' },
      { value: 'old', label: 'Old' },
    ],
  },
  { path: 'due', label: 'Due', type: 'date', operators: ['gte', 'within'] },
  { path: 'paid', label: 'Paid', type: 'boolean', operators: ['eq'] },
];
const IDS: FilterTestIds = { root: 'story-filter', add: 'story-filter-add', row: (place) => `story-filter-${place}` };
const START: FilterTree = {
  all: [
    { field: 'due', op: 'within', value: { from: '2026-01-01', to: '2026-02-01' } },
    { field: 'due', op: 'gte', value: { $today: '-P30D' } },
    {
      any: [
        { field: 'tags', op: 'containsAny', value: ['new'] },
        { field: 'size', op: 'in', value: [1, 20] },
      ],
    },
    { field: 'paid', op: 'eq', value: true },
  ],
};

/** The same editor with groups, as a report has it (kn-dev spec p8/45 R10). */
export const Groups: Story = () => {
  const [server] = useState(() => dealsServer());
  const [filter, setFilter] = useState<FilterTree | undefined>(START);
  return (
    <FakeBlocks server={server}>
      <div className="w-80 p-4 text-fg">
        <FilterEditor
          label="Filters"
          groups
          fields={FIELDS}
          filter={filter}
          onEdit={(edit) => setFilter((now) => edited(now, edit))}
          operatorLabel={(op) => op}
          asks={{ askedOf: () => undefined, mayAsk: ({ op }) => op === 'within' }}
          testIds={IDS}
        />
      </div>
    </FakeBlocks>
  );
};
