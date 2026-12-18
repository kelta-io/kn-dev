import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { DefinedValuesNode } from './DefinedValues.tsx';

const item = (key: string, itemType: string, extra: Record<string, unknown> = {}) => ({
  type: 'field-definitions',
  id: key,
  attributes: { key, label: key === 'taxId' ? 'Tax id' : key, itemType, ...extra },
});

const DEFINITION = {
  data: { type: 'field-definition-sets', id: 'set-de' },
  included: [
    item('taxId', 'STRING', { order: 1, required: true, group: 'Tax' }),
    item('married', 'BOOLEAN', { order: 1 }),
    item('spouse', 'STRING', {
      order: 2,
      visibleWhen: { key: 'married', op: 'eq', value: true },
    }),
  ],
};

const MESSAGES = { 'kn.defined-values.required': 'This value is required.' };

describe('kn.defined-values through the core (kn-dev spec p10/11 R36)', () => {
  it('draws the items in group and order, follows visibleWhen and writes the whole values object', async () => {
    const user = userEvent.setup();
    const registry = createViewRegistry();
    const harness = await renderCoreView({
      registry,
      manifest: { messages: MESSAGES },
      definition: {
        state: {
          // A state object names its members and refuses the rest (kn-dev spec p2/05): the view's
          // author lists the keys of the set the field uses.
          details: {
            schema: {
              type: 'object',
              additionalProperties: false,
              properties: {
                married: { type: 'boolean' },
                spouse: { type: 'string', maxLength: 100 },
                taxId: { type: 'string', maxLength: 100 },
              },
            },
            default: {},
          },
        },
        nodes: [
          component('form', 'kn.defined-values', {
            state: 'details',
            definition: DEFINITION,
            label: 'Details',
            showErrors: true,
          }),
        ],
      },
    });
    expect(registry.get('kn.defined-values')?.Component).toBe(DefinedValuesNode);
    const keys = () => screen.getAllByTestId('kn-defined-values-item').map((el) => el.getAttribute('data-key'));
    // Ungrouped first, then the Tax group; `spouse` is hidden until `married` is true.
    expect(keys()).toEqual(['married', 'taxId']);
    expect(screen.getByRole('alert')).toHaveTextContent('This value is required.');
    await user.click(screen.getByRole('switch', { name: 'married' }));
    await harness.settle();
    expect(keys()).toEqual(['married', 'spouse', 'taxId']);
    // The control reads the values object back from the state entry the core wrote.
    await user.type(screen.getByLabelText(/Tax id/), 'DE1');
    await waitFor(() => expect(screen.getByLabelText(/Tax id/)).toHaveValue('DE1'));
    await user.type(screen.getByLabelText('spouse'), 'Ana');
    await waitFor(() => expect(screen.getByLabelText('spouse')).toHaveValue('Ana'));
    // Turning `married` off drops the hidden key's value with it.
    await user.click(screen.getByRole('switch', { name: 'married' }));
    await harness.settle();
    expect(keys()).toEqual(['married', 'taxId']);
    await user.click(screen.getByRole('switch', { name: 'married' }));
    await harness.settle();
    expect(screen.getByLabelText('spouse')).toHaveValue('');
    expect(screen.getByLabelText(/Tax id/)).toHaveValue('DE1');
    await user.click(screen.getByRole('switch', { name: 'married' }));
    await harness.settle();
    expect(keys()).toEqual(['married', 'taxId']);
  });

  it('renders read-only labels and option names as text without editable controls', async () => {
    await renderCoreView({
      registry: createViewRegistry(),
      definition: {
        state: {
          details: {
            schema: {
              type: 'object',
              additionalProperties: false,
              properties: {
                taxId: { type: 'string', maxLength: 100 },
                category: { type: 'string', maxLength: 100 },
              },
            },
            default: { taxId: 'DE1', category: 'reduced' },
          },
        },
        nodes: [
          component('form', 'kn.defined-values', {
            state: 'details',
            label: 'Details',
            readOnly: true,
            definition: {
              data: DEFINITION.data,
              included: [
                item('taxId', 'STRING'),
                item('category', 'PICKLIST', {
                  options: [{ value: 'reduced', label: 'Reduced rate' }],
                }),
              ],
            },
          }),
        ],
      },
    });
    expect(screen.getByText('Tax id')).toBeVisible();
    expect(screen.getByText('DE1')).toBeVisible();
    expect(screen.getByText('Reduced rate')).toBeVisible();
    expect(screen.queryByTestId('kn-defined-values-control')).not.toBeInTheDocument();
  });

  it('says so when no set applies', async () => {
    await renderCoreView({
      registry: createViewRegistry(),
      definition: {
        state: {
          details: { schema: { type: 'object', additionalProperties: false, properties: {} }, default: {} },
        },
        nodes: [component('form', 'kn.defined-values', { state: 'details', definition: null })],
      },
    });
    expect(screen.getByTestId('kn-defined-values')).toHaveAttribute('data-state', 'no-set');
  });
});
