/**
 * The standalone `RecordForm` with conditional fields (kn-dev spec p8/13 R17–R19): each field's
 * `applicableWhen` follows the form's values; a field that does not apply is not drawn, is left out
 * of a create, and on an edit is cleared with a notice. The engine is a stand-in that knows
 * `<field> = '<text>'`: the language itself is `@kn/formula`'s, tested there and in kn-ui-core.
 */
import type { CollectionSchema } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { RecordForm } from './RecordForm.tsx';
import { createFakeServer } from './testing/fakeServer.ts';
import { FIELD_TYPES, field, resource } from './testing/fixtures.ts';
import { ROUTES } from './testing/harness.tsx';
import { renderBlock } from './testing/render.tsx';

vi.mock('@kn/formula', () => ({
  initializeFormula: async () => ({
    compile(expression: string) {
      const match = /^(\w+) = '([^']*)'$/.exec(expression);
      if (match === null) {
        throw new Error('does not compile');
      }
      return { inferredType: 'BOOLEAN', fieldRefs: [match[1]], expression, dispose: () => {} };
    },
    evaluate(compiled: { expression: string }, values: Record<string, unknown>) {
      const [, name = '', text] = /^(\w+) = '([^']*)'$/.exec(compiled.expression) ?? [];
      const value = values[name];
      return value === null || value === undefined || value === '' ? null : value === text;
    },
  }),
}));

const PEOPLE: CollectionSchema = {
  name: 'staff',
  displayName: 'Staff',
  systemCollection: false,
  kind: 'data',
  tenancy: 'tenant',
  readOnly: false,
  displayField: 'name',
  formulaTimeZone: 'UTC',
  fields: [
    field('name', 'STRING'),
    field('country', 'STRING'),
    field('ssn', 'STRING', { displayName: 'SSN', required: true, applicableWhen: "country = 'US'" }),
    field('nhsNumber', 'STRING', { displayName: 'NHS number', applicableWhen: "country = 'GB'" }),
  ],
};

const STORED = resource('staff', 's1', { name: 'Ada', country: 'US', ssn: '123-45-6789', nhsNumber: null });

function server() {
  return createFakeServer({ collections: [{ schema: PEOPLE, records: [STORED] }], fieldTypes: FIELD_TYPES });
}

function writes(rendered: ReturnType<typeof renderBlock>, method: string) {
  return rendered.server.requests.filter((request) => request.method === method);
}

describe('RecordForm conditional fields', () => {
  it('a field follows its controller and is left out of a create', async () => {
    const user = userEvent.setup();
    const rendered = renderBlock(<RecordForm collection="staff" routes={ROUTES} />, { server: server() });
    await screen.findByTestId('form-fields');
    expect(screen.queryByTestId('field-ssn')).toBeNull();
    expect(screen.queryByTestId('field-nhsNumber')).toBeNull();

    await user.type(screen.getByTestId('field-name'), 'Grace');
    await user.type(screen.getByTestId('field-country'), 'US');
    await user.type(await screen.findByTestId('field-ssn'), '123-45-6789');
    expect(screen.queryByTestId('field-nhsNumber')).toBeNull();

    await user.clear(screen.getByTestId('field-country'));
    await user.type(screen.getByTestId('field-country'), 'GB');
    expect(screen.queryByTestId('field-ssn')).toBeNull();
    await user.type(await screen.findByTestId('field-nhsNumber'), '9434765919');
    // A create holds nothing stored: no notice.
    expect(screen.queryByTestId('form-notices')).toBeNull();

    // The required ssn does not apply, so it is not checked and not sent.
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(writes(rendered, 'POST')).toHaveLength(1));
    expect(writes(rendered, 'POST')[0]?.body).toEqual({
      data: { type: 'staff', attributes: { name: 'Grace', country: 'GB', nhsNumber: '9434765919' } },
    });
  });

  it('a field that stops applying is cleared on save, with a notice', async () => {
    const user = userEvent.setup();
    const rendered = renderBlock(<RecordForm collection="staff" id="s1" routes={ROUTES} />, { server: server() });
    expect(await screen.findByTestId('field-ssn')).toHaveValue('123-45-6789');
    expect(screen.queryByTestId('form-notices')).toBeNull();

    await user.clear(screen.getByTestId('field-country'));
    await user.type(screen.getByTestId('field-country'), 'GB');
    expect(screen.queryByTestId('field-ssn')).toBeNull();
    expect(
      within(screen.getByTestId('form-fields')).getByText('SSN no longer applies and will be cleared'),
    ).toBeInTheDocument();

    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(writes(rendered, 'PATCH')).toHaveLength(1));
    expect(writes(rendered, 'PATCH')[0]?.body).toEqual({
      data: { type: 'staff', id: 's1', attributes: { country: 'GB', ssn: null } },
    });
  });

  it('a condition that does not compile applies', async () => {
    const broken: CollectionSchema = {
      ...PEOPLE,
      fields: PEOPLE.fields.map((each) => (each.name === 'ssn' ? { ...each, applicableWhen: 'NOPE(' } : each)),
    };
    renderBlock(<RecordForm collection="staff" routes={ROUTES} />, {
      server: createFakeServer({ collections: [{ schema: broken }], fieldTypes: FIELD_TYPES }),
    });
    await screen.findByTestId('form-fields');
    expect(screen.getByTestId('field-ssn')).toBeInTheDocument();
    expect(screen.queryByTestId('field-nhsNumber')).toBeNull();
  });
});
