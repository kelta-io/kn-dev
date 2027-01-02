// How a value prints on paper (kn-dev spec p8/45 R16-R18).
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it } from 'vitest';
import { jsonApi } from '../../../../../src/testing/shell.tsx';
import { renderPart } from '../../testing.tsx';
import { EditorContext } from './editors.tsx';
import { PAPER_KINDS, PathFormat, paperValue } from './Format.tsx';
import { type Json, type JsonObject, type Path, setAt } from './model.ts';
import { DOCUMENT_PROFILE } from './profiles.ts';

const field = (name: string, type: string, extra: Record<string, unknown> = {}) => ({
  name,
  displayName: name,
  type,
  required: false,
  unique: false,
  immutable: false,
  isRelationship: false,
  description: null,
  systemMaintained: false,
  ...extra,
});
const schema = (name: string, fields: unknown[]) => () =>
  jsonApi(200, {
    data: {
      type: 'collection-definitions',
      id: name,
      attributes: { name, displayName: name, systemCollection: false, readOnly: false, kind: 'data', fields },
    },
  });

let node: JsonObject = {};
function Editor({ start, next }: { readonly start: JsonObject; readonly next: string }): ReactNode {
  const [tree, setTree] = useState<JsonObject>({ inline: start });
  node = tree.inline as JsonObject;
  const update = (path: Path, value: Json | undefined) => setTree((now) => setAt(now, path, value) as JsonObject);
  return (
    <EditorContext.Provider value={{ profile: DOCUMENT_PROFILE, forms: {}, update, problems: [], values: new Map() }}>
      <button type="button" onClick={() => update(['inline', 'path'], next)}>
        pick
      </button>
      <PathFormat node={node} path={['inline']} collection="orders" source={String(node.path)} />
    </EditorContext.Provider>
  );
}
const show = (start: JsonObject, next: string) =>
  renderPart(<Editor start={start} next={next} />, {
    api: {
      'GET /api/collection-definitions/orders': schema('orders', [
        field('total', 'MONEY'),
        field('paid', 'BOOLEAN'),
        field('sentAt', 'DATETIME'),
        field('customer', 'LOOKUP', { isRelationship: true, reference: { target: 'customers' } }),
      ]),
      'GET /api/collection-definitions/customers': schema('customers', [field('vip', 'BOOLEAN')]),
    },
  });

describe('how a value prints', () => {
  it('offers the kinds the renderer takes for the type, and no age', async () => {
    show({ type: 'field', path: 'sentAt', format: { kind: 'datetime', dateForm: 'long' } }, 'total');
    const user = userEvent.setup();
    const kind = await screen.findByTestId('document-editor-format-kind');
    await waitFor(() =>
      expect(
        within(kind)
          .getAllByRole('option')
          .map((option) => (option as HTMLOptionElement).value),
      ).toEqual(['', ...PAPER_KINDS.datetime]),
    );
    expect(screen.queryByTestId('document-editor-format-age')).toBeNull();
    await user.click(screen.getByTestId('document-editor-format-time'));
    expect(node.format).toEqual({ kind: 'datetime', dateForm: 'long', time: true });
  });

  it('drops what another field does not take, and gives a yes-or-no value its words', async () => {
    show({ type: 'field', path: 'sentAt', format: { kind: 'datetime' } }, 'customer.vip');
    const user = userEvent.setup();
    await screen.findByTestId('document-editor-format-kind');
    await user.click(screen.getByRole('button', { name: 'pick' }));
    await screen.findByTestId('document-editor-labels');
    await waitFor(() =>
      expect(node).toEqual({ type: 'field', path: 'customer.vip', labels: { true: 'Yes', false: 'No' } }),
    );
    await user.type(screen.getByLabelText('Text for yes'), '!');
    expect(node.labels).toEqual({ true: 'Yes!', false: 'No' });
  });

  it('changes nothing in a template that is only opened', async () => {
    const stored = { type: 'field', path: 'paid' };
    show(stored, 'total');
    await screen.findByTestId('document-editor-labels');
    expect(node).toEqual(stored);
  });

  it('reads a formula as what it returns', () => {
    expect([paperValue('FORMULA', 'NUMBER'), paperValue('FORMULA', 'BOOLEAN'), paperValue('FORMULA')]).toEqual([
      'number',
      'boolean',
      'text',
    ]);
  });
});
